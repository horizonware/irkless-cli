//! Single-line task capture: the scanner behind `n`.
//!
//! One line of text carries the whole task — title, tags, dates, destination
//! and note — and this module pulls that apart. It is a *scanner*, not a
//! resolver: unlike [`crate::core::nl_date`], which is handed a whole field and
//! asked what it means, this is handed a sentence and must find the structure
//! *inside* it without claiming ordinary prose.
//!
//! That difference is the whole design. `nl_date::interpret` happily resolves
//! `3`, `may` and `3 days` when they are the entire field; in a sentence those
//! are an item count, a person's name and a quantity. So the grammar here is
//! deliberately narrower than the one the task form offers — see
//! [`resolve`] for the accepted forms and the doc comments for what each rule
//! refuses and why.
//!
//! Pure domain: text plus `today` plus the user's tag and destination *names*
//! go in, a [`ParsedCapture`] comes out. No Ratatui, no `App`, no store, no
//! clock. Destinations and tags are addressed by index into the slices the
//! caller supplies, so this module never learns what a `SidebarItem` is.
//!
//! # Passes, in order
//!
//! 1. **Parentheses → note.** First, so `(due friday)` inside an aside is
//!    never mistaken for a date.
//! 2. **`#tag` and `@target`.** Sigil-anchored, so unambiguous. `@@` is the
//!    Inbox.
//! 3. **Dates.** Scanned over whatever is left, longest phrase first, at word
//!    boundaries only.
//! 4. **Title.** The residue: every byte no pass claimed.
//!
//! Every match records its byte [`Span`], which is what lets the overlay
//! highlight recognised syntax and lets the title be tested as the exact
//! complement of what was matched.

use chrono::NaiveDate;

mod dates;

use dates::extract_dates;

/// A byte range within the capture line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(crate) struct Span {
    pub start: usize,
    pub end: usize,
}

/// What a matched span turned out to be. Drives the input line's highlighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Piece {
    Note,
    Tag,
    Target,
    Date,
}

/// Whether a destination sets project/area membership or GTD status.
///
/// The two compose: `@Roof @someday` files into the `Roof` project *and* marks
/// it Someday/Maybe, because GTD lists are views over task flags rather than
/// containers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TargetKind {
    /// A project, an area, or the Inbox.
    Location,
    /// A GTD box: Today, Someday/Maybe, Waiting For, Delegated.
    GtdBox,
}

/// One `@`-addressable destination, as supplied by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CaptureTarget {
    /// What the summary shows and what a picker selection splices in.
    pub label: String,
    /// Extra names that resolve to this target, so `@someday` reaches
    /// `Someday/Maybe` and `@waiting` reaches `Waiting For`. The vocabulary
    /// belongs to the caller, which owns the sidebar's naming.
    pub aliases: Vec<String>,
    pub kind: TargetKind,
}

impl CaptureTarget {
    /// A target with no alternative names.
    pub(crate) fn new(label: impl Into<String>, kind: TargetKind) -> Self {
        Self {
            label: label.into(),
            aliases: Vec::new(),
            kind,
        }
    }

    /// A target reachable by `aliases` as well as its label.
    pub(crate) fn aliased(label: impl Into<String>, kind: TargetKind, aliases: &[&str]) -> Self {
        Self {
            label: label.into(),
            aliases: aliases.iter().map(|alias| (*alias).to_string()).collect(),
            kind,
        }
    }

    fn answers_to(&self, wanted: &str) -> bool {
        key(&self.label) == wanted || self.aliases.iter().any(|alias| key(alias) == wanted)
    }
}

/// A tag the line asked for: one the user already has, or one to create.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TagRef {
    /// Index into the tag-name slice passed to [`parse`].
    Existing(usize),
    /// A name with no existing tag behind it. Created only when the capture
    /// commits, so an abandoned line leaves nothing behind.
    New(String),
}

/// Everything one capture line means.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ParsedCapture {
    /// The line with every matched span removed and whitespace collapsed.
    pub title: String,
    pub note: Option<String>,
    pub tags: Vec<TagRef>,
    pub defer: Option<NaiveDate>,
    pub due: Option<NaiveDate>,
    /// Index into the target slice passed to [`parse`].
    pub location: Option<usize>,
    /// Index into the target slice passed to [`parse`].
    pub gtd: Option<usize>,
    /// Earlier `@` entries a later entry of the same kind beat, so the summary
    /// can show that they were superseded rather than silently dropping them.
    pub superseded: Vec<Span>,
    /// Every match, in the order the passes found them.
    pub spans: Vec<(Span, Piece)>,
}

impl ParsedCapture {
    /// Is there anything worth creating? A line of pure control syntax has a
    /// destination but no task.
    pub(crate) fn has_title(&self) -> bool {
        !self.title.trim().is_empty()
    }
}

/// Pull one capture line apart.
///
/// `tags` and `targets` are the user's own names; matches are returned as
/// indices into them. Unrecognised `@` tokens are deliberately *not* consumed —
/// they stay in the title as the literal text they are, which is honest and
/// needs no error state.
pub(crate) fn parse(
    line: &str,
    today: NaiveDate,
    tags: &[String],
    targets: &[CaptureTarget],
) -> ParsedCapture {
    let mut scan = Scan::new(line.len());
    let note = extract_notes(line, &mut scan);
    let tags = extract_tags(line, tags, &mut scan);
    let (location, gtd, superseded) = extract_targets(line, targets, &mut scan);
    let (defer, due) = extract_dates(line, today, &mut scan);
    let title = residue(line, &scan);
    ParsedCapture {
        title,
        note,
        tags,
        defer,
        due,
        location,
        gtd,
        superseded,
        spans: scan.spans,
    }
}

/// Which sigil the cursor is currently inside, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActiveSigil {
    Tag,
    Target,
}

/// The half-typed sigil token under the cursor — what the sub-picker filters on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ActiveToken {
    pub sigil: ActiveSigil,
    /// The whole token, sigil included, so acceptance can replace it wholesale.
    pub span: Span,
    /// The text typed after the sigil, up to the cursor.
    pub query: String,
}

/// The `#`/`@` token the cursor sits in, if it is in one.
///
/// `@@` returns `None`: the Inbox shorthand is already complete, so there is
/// nothing to pick. So does a token inside parentheses — that is note text.
pub(crate) fn active_token(line: &str, cursor: usize) -> Option<ActiveToken> {
    let cursor = cursor.min(line.len());
    let head = line.get(..cursor)?;
    let start = head
        .char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace())
        .map_or(0, |(i, ch)| i + ch.len_utf8());
    let typed = line.get(start..cursor)?;
    let mut chars = typed.chars();
    let sigil = match chars.next()? {
        '#' => ActiveSigil::Tag,
        '@' => ActiveSigil::Target,
        _ => return None,
    };
    let query = typed.get(1..)?;
    if query.starts_with('@') || query.contains(['(', ')']) || paren_depth(line, start) > 0 {
        return None;
    }
    let end = line
        .get(start..)?
        .find(char::is_whitespace)
        .map_or(line.len(), |offset| start + offset);
    Some(ActiveToken {
        sigil,
        span: Span { start, end },
        query: query.to_string(),
    })
}

/// The text a picker selection should splice in for `label`.
///
/// Spaces become hyphens so the whole name stays inside one whitespace-
/// delimited token; [`key`] strips them again when matching, so
/// `@Home-Improvements` and the project `Home Improvements` are the same thing.
pub(crate) fn token_text(sigil: ActiveSigil, label: &str) -> String {
    let sigil = match sigil {
        ActiveSigil::Tag => '#',
        ActiveSigil::Target => '@',
    };
    format!("{sigil}{}", label.replace(' ', "-"))
}

// ---------------------------------------------------------------------------
// Pass bookkeeping
// ---------------------------------------------------------------------------

/// Tracks which bytes a pass has claimed, so later passes skip them and the
/// title can be built from what is left.
pub(super) struct Scan {
    consumed: Vec<bool>,
    spans: Vec<(Span, Piece)>,
}

impl Scan {
    fn new(len: usize) -> Self {
        Self {
            consumed: vec![false; len],
            spans: Vec::new(),
        }
    }

    pub(super) fn take(&mut self, span: Span, piece: Piece) {
        if let Some(range) = self.consumed.get_mut(span.start..span.end) {
            for byte in range {
                *byte = true;
            }
        }
        self.spans.push((span, piece));
    }

    /// Is this byte still unclaimed? Out-of-range reads as claimed.
    pub(super) fn free(&self, at: usize) -> bool {
        !self.consumed.get(at).copied().unwrap_or(true)
    }
}

// ---------------------------------------------------------------------------
// Pass 1 — parenthesised notes
// ---------------------------------------------------------------------------

/// Every top-level `(...)` group becomes note text, blank-line separated.
/// Nested parentheses are kept literally; an unterminated `(` runs to the end
/// of the line. A stray `)` is just text.
fn extract_notes(line: &str, scan: &mut Scan) -> Option<String> {
    let mut groups: Vec<String> = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, ch) in line.char_indices() {
        match ch {
            '(' => {
                if depth == 0 {
                    start = i;
                }
                depth += 1;
            }
            ')' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    push_group(line.get(start + 1..i), &mut groups);
                    scan.take(Span { start, end: i + 1 }, Piece::Note);
                }
            }
            _ => {}
        }
    }
    if depth > 0 {
        push_group(line.get(start + 1..), &mut groups);
        scan.take(
            Span {
                start,
                end: line.len(),
            },
            Piece::Note,
        );
    }
    if groups.is_empty() {
        None
    } else {
        Some(groups.join("\n\n"))
    }
}

fn push_group(inner: Option<&str>, groups: &mut Vec<String>) {
    let text = inner.unwrap_or("").trim();
    if !text.is_empty() {
        groups.push(text.to_string());
    }
}

// ---------------------------------------------------------------------------
// Pass 2 — sigil tokens
// ---------------------------------------------------------------------------

/// Word-boundary-anchored tokens starting with `sigil`, over unclaimed text.
/// A token ends at whitespace or a parenthesis.
fn sigil_tokens(line: &str, scan: &Scan, sigil: char) -> Vec<Span> {
    let mut found = Vec::new();
    let mut skip_to = 0usize;
    for (i, ch) in line.char_indices() {
        if i < skip_to || ch != sigil || !scan.free(i) {
            continue;
        }
        let starts_word = line
            .get(..i)
            .and_then(|head| head.chars().next_back())
            .is_none_or(char::is_whitespace);
        if !starts_word {
            continue;
        }
        let end = line
            .get(i..)
            .and_then(|tail| {
                tail.char_indices()
                    .find(|(_, c)| c.is_whitespace() || *c == '(' || *c == ')')
            })
            .map_or(line.len(), |(offset, _)| i + offset);
        if (i..end).all(|byte| scan.free(byte)) {
            found.push(Span { start: i, end });
        }
        skip_to = end;
    }
    found
}

/// `#tag`. An exact (punctuation- and case-insensitive) name match reuses the
/// existing tag; anything else is a new tag, recorded but not created here.
/// Hyphens in a new name become spaces, mirroring [`token_text`].
fn extract_tags(line: &str, tags: &[String], scan: &mut Scan) -> Vec<TagRef> {
    let mut found: Vec<TagRef> = Vec::new();
    for span in sigil_tokens(line, scan, '#') {
        let Some(body) = line.get(span.start + 1..span.end) else {
            continue;
        };
        let wanted = key(body);
        if wanted.is_empty() {
            continue;
        }
        let tag = tags
            .iter()
            .position(|name| key(name) == wanted)
            .map_or_else(|| TagRef::New(body.replace('-', " ")), TagRef::Existing);
        let is_twin = |other: &TagRef| match (other, &tag) {
            (TagRef::New(a), TagRef::New(b)) => key(a) == key(b),
            (other, tag) => other == tag,
        };
        if !found.iter().any(is_twin) {
            found.push(tag);
        }
        scan.take(span, Piece::Tag);
    }
    found
}

/// `@target`, into two typed slots: one location and one GTD box, which apply
/// together. A second entry of the same kind wins; the loser's span is
/// returned so the summary can show it was superseded. `@@` is the Inbox.
/// Unrecognised tokens are left in the title.
fn extract_targets(
    line: &str,
    targets: &[CaptureTarget],
    scan: &mut Scan,
) -> (Option<usize>, Option<usize>, Vec<Span>) {
    let mut location: Option<(usize, Span)> = None;
    let mut gtd: Option<(usize, Span)> = None;
    let mut superseded = Vec::new();
    for span in sigil_tokens(line, scan, '@') {
        let Some(body) = line.get(span.start + 1..span.end) else {
            continue;
        };
        let Some(index) = resolve_target(body, targets) else {
            continue;
        };
        let Some(target) = targets.get(index) else {
            continue;
        };
        let slot = match target.kind {
            TargetKind::Location => &mut location,
            TargetKind::GtdBox => &mut gtd,
        };
        if let Some((_, previous)) = slot.replace((index, span)) {
            superseded.push(previous);
        }
        scan.take(span, Piece::Target);
    }
    (
        location.map(|(index, _)| index),
        gtd.map(|(index, _)| index),
        superseded,
    )
}

fn resolve_target(body: &str, targets: &[CaptureTarget]) -> Option<usize> {
    let wanted = if body == "@" {
        "inbox".to_string()
    } else {
        key(body)
    };
    if wanted.is_empty() {
        return None;
    }
    targets.iter().position(|target| target.answers_to(&wanted))
}

// ---------------------------------------------------------------------------
// Pass 4 — the title, plus shared helpers
// ---------------------------------------------------------------------------

/// Everything no pass claimed, whitespace-collapsed.
fn residue(line: &str, scan: &Scan) -> String {
    let kept: String = line
        .char_indices()
        .filter(|(i, _)| scan.free(*i))
        .map(|(_, ch)| ch)
        .collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Case- and punctuation-insensitive form used for every name comparison, so
/// `@Home-Improvements`, `@home improvements` and `Home Improvements` agree.
fn key(text: &str) -> String {
    text.chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// How many parentheses are still open at `at`.
fn paren_depth(line: &str, at: usize) -> usize {
    let mut depth = 0usize;
    for ch in line.get(..at).unwrap_or("").chars() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    depth
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sunday 2 August 2026 — the anchor for every case below, matching
    /// `nl_date`'s tests so the two grammars can be compared directly.
    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 8, 2).unwrap()
    }

    fn ymd_on(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    fn tags() -> Vec<String> {
        vec![
            "home".to_string(),
            "errand".to_string(),
            "Deep Work".to_string(),
        ]
    }

    fn targets() -> Vec<CaptureTarget> {
        vec![
            CaptureTarget::new("Inbox", TargetKind::Location),
            CaptureTarget::new("Maintenance", TargetKind::Location),
            CaptureTarget::new("Roof", TargetKind::Location),
            CaptureTarget::new("Home Improvements", TargetKind::Location),
            CaptureTarget::new("Today", TargetKind::GtdBox),
            CaptureTarget::aliased("Someday/Maybe", TargetKind::GtdBox, &["someday", "maybe"]),
            CaptureTarget::aliased("Waiting For", TargetKind::GtdBox, &["waiting"]),
        ]
    }

    fn on(line: &str) -> ParsedCapture {
        parse(line, today(), &tags(), &targets())
    }

    // -- title and residue --------------------------------------------------

    #[test]
    fn a_bare_line_is_all_title() {
        let parsed = on("call the plumber");
        assert_eq!(parsed.title, "call the plumber");
        assert_eq!(parsed.note, None);
        assert!(parsed.tags.is_empty());
        assert_eq!(parsed.due, None);
        assert_eq!(parsed.defer, None);
    }

    #[test]
    fn an_empty_line_has_no_title() {
        assert!(!on("").has_title());
        assert!(!on("   ").has_title());
    }

    #[test]
    fn control_syntax_alone_leaves_no_title() {
        let parsed = on("#home @@");
        assert!(!parsed.has_title());
        assert_eq!(parsed.tags, vec![TagRef::Existing(0)]);
    }

    #[test]
    fn title_is_the_exact_complement_of_every_matched_span() {
        let line = "fix boiler #home @Maintenance fri (call plumber first)";
        let parsed = on(line);
        let mut kept: Vec<char> = line.chars().collect();
        for (span, _) in &parsed.spans {
            for (i, _) in line.char_indices() {
                if i >= span.start
                    && i < span.end
                    && let Some(slot) = kept.get_mut(line[..i].chars().count())
                {
                    *slot = ' ';
                }
            }
        }
        let expected: String = kept
            .iter()
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(parsed.title, expected);
    }

    // -- notes --------------------------------------------------------------

    #[test]
    fn a_single_group_becomes_the_note() {
        let parsed = on("buy milk (semi-skimmed)");
        assert_eq!(parsed.title, "buy milk");
        assert_eq!(parsed.note.as_deref(), Some("semi-skimmed"));
    }

    #[test]
    fn multiple_groups_concatenate() {
        let parsed = on("buy milk (semi-skimmed) #home (ask at till)");
        assert_eq!(parsed.title, "buy milk");
        assert_eq!(parsed.note.as_deref(), Some("semi-skimmed\n\nask at till"));
        assert_eq!(parsed.tags, vec![TagRef::Existing(0)]);
    }

    #[test]
    fn nested_parentheses_are_literal_note_text() {
        let parsed = on("call bank (ask (again) about fees)");
        assert_eq!(parsed.title, "call bank");
        assert_eq!(parsed.note.as_deref(), Some("ask (again) about fees"));
    }

    #[test]
    fn an_unterminated_group_runs_to_end_of_line() {
        let parsed = on("call bank (ask about fees");
        assert_eq!(parsed.title, "call bank");
        assert_eq!(parsed.note.as_deref(), Some("ask about fees"));
    }

    #[test]
    fn an_empty_group_is_not_a_note() {
        let parsed = on("call bank ()");
        assert_eq!(parsed.title, "call bank");
        assert_eq!(parsed.note, None);
    }

    /// The note pass runs first precisely so this cannot become a due date.
    #[test]
    fn syntax_inside_a_note_is_not_parsed() {
        let parsed = on("call bank (due friday, ask for #home @Roof)");
        assert_eq!(parsed.title, "call bank");
        assert_eq!(
            parsed.note.as_deref(),
            Some("due friday, ask for #home @Roof")
        );
        assert_eq!(parsed.due, None);
        assert!(parsed.tags.is_empty());
        assert_eq!(parsed.location, None);
    }

    // -- tags ---------------------------------------------------------------

    #[test]
    fn an_existing_tag_is_matched_case_insensitively() {
        assert_eq!(on("fix boiler #home").tags, vec![TagRef::Existing(0)]);
        assert_eq!(on("fix boiler #HOME").tags, vec![TagRef::Existing(0)]);
    }

    #[test]
    fn multiple_tags_on_one_line() {
        let parsed = on("fix boiler #home #errand");
        assert_eq!(parsed.tags, vec![TagRef::Existing(0), TagRef::Existing(1)]);
        assert_eq!(parsed.title, "fix boiler");
    }

    #[test]
    fn a_hyphenated_token_matches_a_spaced_tag_name() {
        assert_eq!(on("plan #Deep-Work").tags, vec![TagRef::Existing(2)]);
    }

    #[test]
    fn an_unmatched_tag_is_new() {
        let parsed = on("fix boiler #roofing");
        assert_eq!(parsed.tags, vec![TagRef::New("roofing".to_string())]);
        assert_eq!(parsed.title, "fix boiler");
    }

    #[test]
    fn a_new_hyphenated_tag_becomes_a_spaced_name() {
        assert_eq!(
            on("plan #deep-focus").tags,
            vec![TagRef::New("deep focus".to_string())]
        );
    }

    #[test]
    fn a_repeated_tag_is_recorded_once() {
        assert_eq!(on("fix #home #home").tags, vec![TagRef::Existing(0)]);
    }

    #[test]
    fn a_bare_hash_is_title_text() {
        let parsed = on("track issue # 12");
        assert!(parsed.tags.is_empty());
        assert_eq!(parsed.title, "track issue # 12");
    }

    #[test]
    fn a_hash_mid_word_is_not_a_tag() {
        let parsed = on("issue C#12");
        assert!(parsed.tags.is_empty());
        assert_eq!(parsed.title, "issue C#12");
    }

    // -- targets ------------------------------------------------------------

    #[test]
    fn a_project_is_matched() {
        let parsed = on("order parts @Maintenance");
        assert_eq!(parsed.location, Some(1));
        assert_eq!(parsed.title, "order parts");
    }

    #[test]
    fn double_at_is_the_inbox() {
        let parsed = on("random thought @@");
        assert_eq!(parsed.location, Some(0));
        assert_eq!(parsed.title, "random thought");
    }

    #[test]
    fn a_location_and_a_gtd_box_compose() {
        let parsed = on("re-tile @Roof @someday");
        assert_eq!(parsed.location, Some(2));
        assert_eq!(parsed.gtd, Some(5));
        assert!(parsed.superseded.is_empty());
        assert_eq!(parsed.title, "re-tile");
    }

    #[test]
    fn a_hyphenated_token_matches_a_spaced_project() {
        assert_eq!(on("plan @Home-Improvements").location, Some(3));
    }

    #[test]
    fn two_locations_clash_and_the_last_wins() {
        let parsed = on("fix it @@ @Roof");
        assert_eq!(parsed.location, Some(2));
        assert_eq!(parsed.superseded.len(), 1);
        assert_eq!(parsed.title, "fix it");
    }

    #[test]
    fn two_gtd_boxes_clash_and_the_last_wins() {
        let parsed = on("fix it @today @someday");
        assert_eq!(parsed.gtd, Some(5));
        assert_eq!(parsed.location, None);
        assert_eq!(parsed.superseded.len(), 1);
    }

    /// Nothing is silently swallowed: an `@` that matches no destination is
    /// exactly the text the user typed, and stays in the title.
    #[test]
    fn an_unresolved_target_stays_in_the_title() {
        let parsed = on("email @dave about it");
        assert_eq!(parsed.location, None);
        assert_eq!(parsed.gtd, None);
        assert_eq!(parsed.title, "email @dave about it");
    }

    #[test]
    fn a_partial_target_is_not_resolved_until_accepted() {
        let parsed = on("order parts @main");
        assert_eq!(parsed.location, None);
        assert_eq!(parsed.title, "order parts @main");
    }

    // -- everything together ------------------------------------------------

    #[test]
    fn a_full_line_parses_every_part() {
        let parsed = on("fix boiler #home @Roof @someday fri (call plumber first)");
        assert_eq!(parsed.title, "fix boiler");
        assert_eq!(parsed.tags, vec![TagRef::Existing(0)]);
        assert_eq!(parsed.location, Some(2));
        assert_eq!(parsed.gtd, Some(5));
        assert_eq!(parsed.due, Some(ymd_on(2026, 8, 7)));
        assert_eq!(parsed.note.as_deref(), Some("call plumber first"));
    }

    #[test]
    fn order_within_the_line_does_not_matter() {
        let first = on("fix boiler #home @Roof fri");
        let second = on("fri @Roof #home fix boiler");
        assert_eq!(first.tags, second.tags);
        assert_eq!(first.location, second.location);
        assert_eq!(first.due, second.due);
        assert_eq!(first.title, second.title);
    }

    // -- active token -------------------------------------------------------

    #[test]
    fn the_active_token_is_the_one_under_the_cursor() {
        let line = "fix boiler #ho";
        let token = active_token(line, line.len()).unwrap();
        assert_eq!(token.sigil, ActiveSigil::Tag);
        assert_eq!(token.query, "ho");
        assert_eq!(token.span, Span { start: 11, end: 14 });
    }

    #[test]
    fn the_active_token_spans_text_beyond_the_cursor() {
        let line = "fix @Roofing now";
        let token = active_token(line, 8).unwrap();
        assert_eq!(token.sigil, ActiveSigil::Target);
        assert_eq!(token.query, "Roo");
        assert_eq!(token.span, Span { start: 4, end: 12 });
    }

    #[test]
    fn there_is_no_active_token_outside_a_sigil() {
        assert!(active_token("fix boiler", 10).is_none());
        assert!(active_token("fix #home now", 13).is_none());
    }

    #[test]
    fn the_inbox_shorthand_opens_no_picker() {
        assert!(active_token("thought @@", 10).is_none());
    }

    #[test]
    fn a_sigil_inside_a_note_opens_no_picker() {
        assert!(active_token("call bank (ask #ho", 18).is_none());
    }

    #[test]
    fn token_text_keeps_a_multi_word_name_in_one_token() {
        assert_eq!(
            token_text(ActiveSigil::Target, "Home Improvements"),
            "@Home-Improvements"
        );
        assert_eq!(token_text(ActiveSigil::Tag, "Deep Work"), "#Deep-Work");
    }
}
