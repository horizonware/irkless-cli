//! Vim-sneak-style "leap": press `;`, type 2 chars, jump to the match.
//! Multi-match disambiguates with a single-char label painted in the margin.
//!
//! Scope: matches are restricted to items currently visible on screen — the
//! full sidebar (including GTD boxes, Areas, Projects, and optionally Tags if
//! the Tags view is active) plus the task rows within the task-pane viewport.
//! Collapsed Areas hiding a matching Project are auto-expanded during the
//! highlight phase and restored on cancel.

use std::collections::HashSet;

use unicode_width::UnicodeWidthStr;

use crate::app::nav::keep_place::RowKey;
use crate::app::{
    App, DisplayItem, InputMode, LeapMatch, LeapState, LeapTarget, SidebarItem, SidebarView,
};
use crate::core::tag_tree::TagTree;
use crate::emoji::normalize_emoji_for_display;

/// Label alphabet for disambiguation. First match gets `a`, second `b`, ...
/// Matches beyond position 36 are not assigned a label (not reachable in MVP).
const LABEL_ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";

/// Internal pre-screen match record before we've decided on a label and on
/// whether the single-match fast path applies.
#[derive(Clone, Debug)]
struct RawMatch {
    target: LeapTarget,
    screen_y: u16,
    screen_x_match: u16,
    label_cell_x: u16,
    /// The char immediately after the 2-char match in the haystack, lowercased,
    /// when it falls within `a-z0-9`. This is the "preferred" label for the
    /// match — the user types the visible next char to jump. `None` when the
    /// match is at end-of-string or the next char isn't in the label pool.
    natural_label: Option<char>,
}

impl App {
    /// Enter leap mode: snapshot state and wait for the first of 2 haystack chars.
    pub(crate) fn enter_leap_mode(&mut self) {
        self.modals.leap = Some(LeapState {
            typed: String::new(),
            matches: Vec::new(),
            prev_collapsed: self.sidebar.collapsed_areas.clone(),
        });
        self.input_mode = InputMode::Leap;
    }

    /// Cancel leap: restore `collapsed_areas` to the pre-leap snapshot and exit.
    pub(crate) fn leap_cancel(&mut self) {
        if let Some(st) = self.modals.leap.take()
            && self.sidebar.collapsed_areas != st.prev_collapsed
        {
            self.sidebar.collapsed_areas = st.prev_collapsed;
            self.rebuild_sidebar();
        }
        self.input_mode = InputMode::Normal;
    }

    /// Handle a printable keystroke while in leap mode.
    ///
    /// * 1st char: stored, still waiting.
    /// * 2nd char: triggers resolve (jump if 0/1 matches, otherwise populate labels).
    /// * 3rd char: interpreted as a label — jump or silently ignore if unknown.
    pub(crate) fn leap_push_char(&mut self, c: char) {
        let len = self
            .modals
            .leap
            .as_ref()
            .map_or(0, |s| s.typed.chars().count());
        match len {
            0 | 1 => {
                if let Some(st) = self.modals.leap.as_mut() {
                    st.typed.push(c.to_ascii_lowercase());
                }
                if len + 1 == 2 {
                    self.leap_resolve();
                }
            }
            2 => {
                // Look up the label.
                let lc = c.to_ascii_lowercase();
                let match_idx = self
                    .modals
                    .leap
                    .as_ref()
                    .and_then(|st| st.matches.iter().position(|m| m.label == Some(lc)));
                if let Some(i) = match_idx {
                    self.leap_jump(i);
                }
                // Unknown label → ignore; user can still press Esc.
            }
            _ => {}
        }
    }

    /// Compute matches after the 2nd char; dispatch based on count.
    fn leap_resolve(&mut self) {
        let needle = self
            .modals
            .leap
            .as_ref()
            .map(|s| s.typed.clone())
            .unwrap_or_default();
        if needle.chars().count() != 2 {
            return;
        }

        // Auto-expand any collapsed Areas whose child Projects match the needle,
        // so the sidebar displays them and a meaningful screen position can be
        // computed. Must happen BEFORE computing coords.
        self.auto_expand_for_leap(&needle);

        let raw = self.compute_leap_matches(&needle);

        match raw.len() {
            0 => {
                self.leap_cancel();
            }
            1 => {
                // Single-match fast path: stash it so leap_jump can read it, then jump.
                let Some(only) = raw.into_iter().next() else {
                    return;
                };
                if let Some(st) = self.modals.leap.as_mut() {
                    st.matches = vec![LeapMatch {
                        target: only.target,
                        label: None,
                        screen_y: only.screen_y,
                        screen_x_match: only.screen_x_match,
                        label_cell_x: only.label_cell_x,
                    }];
                }
                self.leap_jump(0);
            }
            _ => {
                let labelled = assign_labels(raw);
                if let Some(st) = self.modals.leap.as_mut() {
                    st.matches = labelled;
                }
            }
        }
    }

    /// Jump to the match at `idx`: apply the target, exit leap, KEEP any
    /// auto-expansion (user can re-collapse via `za` if they wish).
    fn leap_jump(&mut self, idx: usize) {
        let target = match self.modals.leap.as_ref().and_then(|st| st.matches.get(idx)) {
            Some(m) => m.target.clone(),
            None => {
                return;
            }
        };

        match target {
            LeapTarget::Sidebar(target) => {
                let mut items = self.sidebar.items.iter();
                if let Some(sidebar_idx) = items.position(|item| item.is_same_row(&target)) {
                    self.sidebar.index = sidebar_idx;
                    self.selected_column = 0;
                    self.task_list.state.select(Some(0));
                    self.rebuild_sidebar();
                    self.update_info_items();
                }
            }
            LeapTarget::Task(id) => {
                let key = Some(RowKey::Task(id));
                if let Some(task_idx) = self.row_keys().iter().position(|row| *row == key) {
                    self.task_list.state.select(Some(task_idx));
                    self.selected_column = 1;
                    self.update_info_items();
                }
            }
        }

        self.modals.leap = None;
        self.input_mode = InputMode::Normal;
    }

    /// Expand any collapsed Areas whose child Projects contain the needle, so
    /// their matches are visible in `sidebar_items` for position computation.
    fn auto_expand_for_leap(&mut self, needle: &str) {
        let mut to_expand: HashSet<String> = HashSet::new();
        for p in &self.data.projects {
            if let Some(ref aid) = p.area_id
                && crate::core::project_state::is_listed(p)
                && self.sidebar.collapsed_areas.contains(aid)
                && p.name.to_lowercase().contains(needle)
            {
                to_expand.insert(aid.clone());
            }
        }
        if !to_expand.is_empty() {
            for aid in &to_expand {
                self.sidebar.collapsed_areas.remove(aid);
            }
            self.rebuild_sidebar();
        }
    }

    /// Walk the sidebar items + visible task rows and return coordinate-ready
    /// matches, in the order used for label assignment (sidebar top-to-bottom
    /// first, then task viewport top-to-bottom).
    fn compute_leap_matches(&self, needle: &str) -> Vec<RawMatch> {
        let mut out: Vec<RawMatch> = Vec::new();

        // ── Sidebar matches ────────────────────────────────────────────────
        let sidebar_x0 = self.rects.sidebar.x + 1; // skip left border
        let sidebar_y0 = self.rects.sidebar.y + 1; // skip top border
        let sidebar_visible_h = self.rects.sidebar.height.saturating_sub(2);
        // The sidebar list widget uses an offset-managed scroll; we don't
        // expose an offset here (keeping leap simple). In practice the sidebar
        // rarely scrolls. Clip to visible rows.
        let tree = TagTree::new(&self.data.tags);
        for (i, item) in self.sidebar.items.iter().enumerate() {
            if (i as u16) >= sidebar_visible_h {
                break;
            }
            let Some(haystack) = sidebar_haystack(self, &tree, item) else {
                continue;
            };
            if let Some(raw) = raw_match_for_haystack(
                LeapTarget::Sidebar(item.clone()),
                &haystack,
                needle,
                sidebar_x0,
                sidebar_y0 + i as u16,
                None,
            ) {
                out.push(raw);
            }
        }

        // ── Task viewport matches ──────────────────────────────────────────
        let items = self.get_grouped_tasks();
        let task_offset = self.task_list.state.offset();
        // tasks_rect includes border; header_height excludes border (rendered inside).
        let task_rows_h = self
            .rects
            .tasks
            .height
            .saturating_sub(2 /* top+bottom border */)
            .saturating_sub(self.rects.tasks_header_height);
        let task_x0 = self.rects.tasks.x + 1; // skip border
        let task_y0 = self.rects.tasks.y + 1 + self.rects.tasks_header_height;

        for row in 0..task_rows_h {
            let idx = task_offset + row as usize;
            let Some(DisplayItem::Task(t)) = items.get(idx) else {
                continue;
            };
            // Skip header-tasks (visual dividers) and logged tasks are already
            // filtered out of get_grouped_tasks.
            if t.is_header() {
                continue;
            }
            let prefix_w = task_title_prefix_width(t);
            let inner_right = self.rects.tasks.x + self.rects.tasks.width.saturating_sub(1);
            if let Some(raw) = raw_match_for_haystack(
                LeapTarget::Task(t.id.clone()),
                &t.title,
                needle,
                task_x0 + prefix_w,
                task_y0 + row,
                Some(inner_right),
            ) {
                out.push(raw);
            }
        }

        out
    }
}

fn raw_match_for_haystack(
    target: LeapTarget,
    haystack: &str,
    needle: &str,
    screen_x_origin: u16,
    screen_y: u16,
    inner_right: Option<u16>,
) -> Option<RawMatch> {
    let lowered = haystack.to_lowercase();
    let byte_off = lowered.find(needle)?;
    let column = |lowered_at: usize| {
        let width = UnicodeWidthStr::width(&haystack[..original_offset(haystack, lowered_at)]);
        screen_x_origin.saturating_add(u16::try_from(width).unwrap_or(u16::MAX))
    };
    let screen_x = column(byte_off);
    if inner_right.is_some_and(|right| screen_x.saturating_add(2) >= right) {
        return None;
    }
    Some(RawMatch {
        target,
        screen_y,
        screen_x_match: screen_x,
        label_cell_x: column(byte_off + needle.len()),
        natural_label: natural_next_char(&lowered, byte_off, needle.len()),
    })
}

/// Where in `text` that is what lies at `lowered_at` in its lower-case form,
/// which can be longer or shorter: the start of the character, or for an
/// offset inside what one character became, its end.
fn original_offset(text: &str, lowered_at: usize) -> usize {
    let mut lowered = 0;
    for (at, c) in text.char_indices() {
        if lowered >= lowered_at {
            return at;
        }
        lowered += c.to_lowercase().map(char::len_utf8).sum::<usize>();
    }
    text.len()
}

/// Return the 1st char in `haystack` after the match span (`[byte_off,
/// byte_off+needle_len)`), lowercased, if it's one of `a-z` or `0-9`. This is
/// the preferred label for leap: the user sees the natural continuation of
/// the word on screen and types it to jump. Any char outside the label pool
/// (punctuation, whitespace, non-ASCII) returns None so `assign_labels` falls
/// back to the first unused alphabetical char.
fn natural_next_char(haystack: &str, byte_off: usize, needle_len: usize) -> Option<char> {
    let after = haystack.get(byte_off + needle_len..)?;
    let c = after.chars().next()?.to_ascii_lowercase();
    if c.is_ascii_alphanumeric() {
        Some(c)
    } else {
        None
    }
}

/// Two-pass label assignment:
/// 1. Walk matches in order. If a match's natural label (the char after the
///    2-char match) isn't already used, claim it.
/// 2. Walk matches that didn't get a natural label. Assign the first char
///    from `LABEL_ALPHABET` that isn't already used by another match.
///
/// Matches beyond the 36-label cap end up with `label = None` — unreachable
/// in MVP (silently dropped from the interactive set).
fn assign_labels(raw: Vec<RawMatch>) -> Vec<LeapMatch> {
    let n = raw.len();
    let mut labels: Vec<Option<char>> = vec![None; n];
    let mut used: std::collections::HashSet<char> = std::collections::HashSet::new();

    // Pass 1: natural labels win on first-come basis.
    for (i, m) in raw.iter().enumerate() {
        if let Some(c) = m.natural_label
            && !used.contains(&c)
        {
            labels[i] = Some(c);
            used.insert(c);
        }
    }

    // Pass 2: fill the rest from the alphabetical pool, skipping anything
    // already claimed as a natural label elsewhere.
    let mut next_pool_idx: usize = 0;
    for label in labels.iter_mut().take(n) {
        if label.is_none() {
            // Advance the pool cursor past any already-claimed labels.
            while next_pool_idx < LABEL_ALPHABET.len() {
                let c = LABEL_ALPHABET[next_pool_idx] as char;
                if !used.contains(&c) {
                    *label = Some(c);
                    used.insert(c);
                    next_pool_idx += 1;
                    break;
                }
                next_pool_idx += 1;
            }
            if label.is_none() {
                break; // pool exhausted
            }
        }
    }

    raw.into_iter()
        .zip(labels)
        .map(|(m, label)| LeapMatch {
            target: m.target,
            label,
            screen_y: m.screen_y,
            screen_x_match: m.screen_x_match,
            label_cell_x: m.label_cell_x,
        })
        .collect()
}

/// Return the full rendered content string for a sidebar item — the exact
/// glyph+label text that appears on screen — or `None` for non-selectable
/// rows (dividers, spacers, review headers, logbook filters…). Mirrors the
/// content-building logic in `render_sidebar`; keep in sync.
///
/// Returning the rendered string means `screen_x = sidebar_x0 + width(prefix)`
/// where `prefix` is the byte-range before the match inside this haystack —
/// no per-variant prefix-offset table needed.
fn sidebar_haystack(app: &App, tree: &TagTree<'_>, item: &SidebarItem) -> Option<String> {
    // Leading icon glyphs are 1-cell in unicode-width terms; the renderer
    // pairs each with a trailing space so visual width stays consistent.
    if let Some(label) = item
        .gtd_box()
        .map(crate::app::display::glyphs::gtd_box_label_with_glyph)
    {
        return Some(label);
    }
    match item {
        SidebarItem::Area(id) => app.data.areas.iter().find(|a| &a.id == id).map(|a| {
            // Mirrors render_sidebar: glyph + space + normalized name
            let glyph = if app.sidebar.collapsed_areas.contains(id) {
                "\u{F03D7}"
            } else {
                "\u{F03D6}"
            };
            format!("{} {}", glyph, normalize_emoji_for_display(&a.name))
        }),
        SidebarItem::Project(id) => app.data.projects.iter().find(|p| &p.id == id).map(|p| {
            // Area-owned projects get a 3-space indent; area-less ones don't.
            let circle = '\u{25CB}'; // rough stand-in; visual width matches `completion_to_circle` glyphs.
            if p.area_id.is_some() {
                format!("   {} {}", circle, normalize_emoji_for_display(&p.name))
            } else {
                format!("{} {}", circle, normalize_emoji_for_display(&p.name))
            }
        }),
        SidebarItem::ReviewProject(id) => app.data.projects.iter().find(|p| &p.id == id).map(|p| {
            let circle = '\u{25CB}';
            format!(" {} {}", circle, normalize_emoji_for_display(&p.name))
        }),
        SidebarItem::Tag(id) if app.sidebar.view == SidebarView::Tags => app
            .data
            .tags
            .iter()
            .find(|t| &t.id == id)
            .map(|t| format!("{}\u{F02B} {}", tree.indent(id), t.name)),
        SidebarItem::Collection(id) if app.sidebar.view == SidebarView::Collections => {
            // Mirrors render_sidebar: uniform folder glyph + space + name.
            app.data
                .collections
                .iter()
                .find(|c| &c.id == id)
                .map(|c| format!("\u{F024B} {}", normalize_emoji_for_display(&c.name)))
        }
        _ => None,
    }
}

/// Compute the column offset of a task's `title` from the inner-left edge of
/// the task pane. Mirrors `render_tasks` at rendering.rs — keep in sync with:
///
///   - flag icon or two-space placeholder (2 cells)
///   - status checkbox + trailing space (2 cells)
///   - optional defer-date badge: "󰀗 {formatted} " when `start_date` is future
fn task_title_prefix_width(t: &crate::models::Task) -> u16 {
    let flag_w: u16 = 2;
    let status_w: u16 = 2;
    let defer_w: u16 = if t.is_completed {
        0
    } else if let Some(sd) = &t.start_date {
        let date_part = sd.split('T').next().unwrap_or(sd);
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        if date_part > today.as_str() {
            let formatted = App::format_due_date(sd);
            // "\u{F017} {formatted} " → icon(1) + space(1) + date + trailing space(1)
            (2 + formatted.len() + 1) as u16
        } else {
            0
        }
    } else {
        0
    };
    flag_w + status_w + defer_w
}

#[cfg(test)]
mod tests {
    use super::*;

    // Pure helpers are unit-tested here. App-level matching (sidebar_haystack
    // against live app state, auto-expansion, viewport coord math) is
    // exercised via manual UI runs — constructing a full App in tests would
    // require substantial scaffolding not worth it for MVP.

    /// A logged project is not in the sidebar, so a leap needle matching
    /// only its name must not unfold its area.
    #[test]
    fn auto_expand_ignores_logged_projects() {
        let project = |id: &str, logged: bool| -> crate::models::Project {
            crate::models::Project {
                id: id.to_string(),
                name: id.to_string(),
                area_id: Some("a1".to_string()),
                is_logged: logged,
                ..Default::default()
            }
        };
        let mut app = App::new(
            vec![],
            vec![project("roof", true), project("garden", false)],
            vec![],
            vec![],
            None,
        );
        app.sidebar.collapsed_areas.insert("a1".to_string());
        app.auto_expand_for_leap("roof");
        assert!(app.sidebar.collapsed_areas.contains("a1"));
        app.auto_expand_for_leap("garden");
        assert!(!app.sidebar.collapsed_areas.contains("a1"));
    }

    #[test]
    fn label_alphabet_has_36_chars() {
        assert_eq!(LABEL_ALPHABET.len(), 36);
        assert_eq!(LABEL_ALPHABET[0] as char, 'a');
        assert_eq!(LABEL_ALPHABET[25] as char, 'z');
        assert_eq!(LABEL_ALPHABET[26] as char, '0');
        assert_eq!(LABEL_ALPHABET[35] as char, '9');
    }

    fn mk_raw(natural: Option<char>) -> RawMatch {
        RawMatch {
            target: LeapTarget::Task("0".into()),
            screen_y: 0,
            screen_x_match: 0,
            label_cell_x: 0,
            natural_label: natural,
        }
    }

    #[test]
    fn natural_next_char_returns_3rd_char() {
        // "Holidays", match "ho" at byte 0 → next char is 'l'
        assert_eq!(natural_next_char("holidays", 0, 2), Some('l'));
    }

    #[test]
    fn natural_next_char_skips_non_alnum() {
        // "ho lidays" — char after "ho" is space, no natural label
        assert_eq!(natural_next_char("ho lidays", 0, 2), None);
    }

    #[test]
    fn natural_next_char_end_of_string() {
        // "ho" — no char after the match
        assert_eq!(natural_next_char("ho", 0, 2), None);
    }

    #[test]
    fn raw_match_for_haystack_builds_coordinates_and_label() {
        let raw =
            raw_match_for_haystack(LeapTarget::Task("3".into()), "Holidays", "li", 10, 4, None)
                .expect("expected match");

        assert_eq!(raw.screen_y, 4);
        assert_eq!(raw.screen_x_match, 12);
        assert_eq!(raw.label_cell_x, 14);
        assert_eq!(raw.natural_label, Some('d'));
    }

    #[test]
    fn raw_match_for_haystack_skips_overflowing_match() {
        let raw = raw_match_for_haystack(
            LeapTarget::Task("3".into()),
            "Holidays",
            "li",
            10,
            4,
            Some(14),
        );

        assert!(raw.is_none());
    }

    #[test]
    fn a_match_after_letters_that_grow_in_lower_case_is_where_it_shows() {
        // The first letter grows by a byte in lower case, the Kelvin sign
        // shrinks by two; the wide ones don't change.
        for (title, column) in [
            ("\u{130}\u{130}\u{130} abc", 4),
            ("\u{212a}\u{212a} abc", 3),
            ("\u{8cb7}\u{130} abc", 4),
        ] {
            let raw =
                raw_match_for_haystack(LeapTarget::Task("3".into()), title, "ab", 10, 4, None)
                    .expect("expected match");
            assert_eq!(raw.screen_x_match, 10 + column, "{title}");
            assert_eq!(raw.label_cell_x, 12 + column, "{title}");
            assert_eq!(raw.natural_label, Some('c'), "{title}");
        }
        // The match starts and ends inside one letter of the title.
        let raw =
            raw_match_for_haystack(LeapTarget::Task("3".into()), "x\u{130}y", "xi", 10, 4, None)
                .expect("expected match");
        assert_eq!((raw.screen_x_match, raw.label_cell_x), (10, 12));
        // Far past the edge of any screen.
        let title = format!("{} ab", "x".repeat(70_000));
        let raw =
            raw_match_for_haystack(LeapTarget::Task("3".into()), &title, "ab", 10, 4, Some(80));
        assert!(raw.is_none());
    }

    #[test]
    fn assign_labels_uses_naturals_first() {
        // Holidays → l, House → u, Hot → t
        let raw = vec![mk_raw(Some('l')), mk_raw(Some('u')), mk_raw(Some('t'))];
        let labelled = assign_labels(raw);
        assert_eq!(labelled[0].label, Some('l'));
        assert_eq!(labelled[1].label, Some('u'));
        assert_eq!(labelled[2].label, Some('t'));
    }

    #[test]
    fn assign_labels_duplicate_natural_falls_back_alphabetically() {
        // Holidays → l (wins), House → u, Holidays2 → l (duplicate → fallback)
        let raw = vec![mk_raw(Some('l')), mk_raw(Some('u')), mk_raw(Some('l'))];
        let labelled = assign_labels(raw);
        assert_eq!(labelled[0].label, Some('l'));
        assert_eq!(labelled[1].label, Some('u'));
        // First unused alphabet char skipping {l, u} is 'a'
        assert_eq!(labelled[2].label, Some('a'));
    }

    #[test]
    fn assign_labels_no_natural_uses_pool() {
        // All matches end at the needle (no 3rd char).
        let raw = vec![mk_raw(None), mk_raw(None), mk_raw(None)];
        let labelled = assign_labels(raw);
        assert_eq!(labelled[0].label, Some('a'));
        assert_eq!(labelled[1].label, Some('b'));
        assert_eq!(labelled[2].label, Some('c'));
    }

    #[test]
    fn assign_labels_natural_reserves_pool_char() {
        // First match's natural label is 'a'; the next match (no natural) must
        // skip 'a' and use 'b'.
        let raw = vec![mk_raw(Some('a')), mk_raw(None)];
        let labelled = assign_labels(raw);
        assert_eq!(labelled[0].label, Some('a'));
        assert_eq!(labelled[1].label, Some('b'));
    }

    #[test]
    fn task_prefix_width_no_defer_no_flag() {
        let t = crate::models::Task {
            id: "x".into(),
            title: "Demo".into(),
            is_completed: false,
            is_flagged: false,
            completion: None,
            order: None,
            project_id: None,
            project_name: None,
            area_id: None,
            area_name: None,
            parent_id: None,
            start_date: None,
            due_date: None,
            notes: None,
            tags: vec![],
            attachments: vec![],
            subtasks: vec![],
            reminders: vec![],
            is_overdue: false,
            is_in_inbox: false,
            is_in_today: false,
            is_scheduled: false,
            is_anytime: false,
            is_in_someday_maybe: false,
            is_waiting_for: false,
            is_delegated: false,
            created_at: None,
            updated_at: None,
            completed_at: None,
            is_recurring: false,
            is_template: false,
            template_id: None,
            instance_number: None,
            occurrence_date: None,
            recurrence: None,
            is_logged: false,
            logged_area_name: None,
            logged_project_name: None,
            logged_parent_title: None,
            options: None,
            options_edited: false,
            task_type: None,
            is_trashed: false,
            trashed_at: None,
            trashed_batch_id: None,
            is_context_parent: false,
            is_inbox_departure: false,
            copy_attachments_from: None,
        };
        // flag (2) + status (2) = 4
        assert_eq!(task_title_prefix_width(&t), 4);
    }

    #[test]
    fn task_prefix_width_completed_ignores_defer() {
        let t = crate::models::Task {
            id: "x".into(),
            title: "Demo".into(),
            is_completed: true,
            is_flagged: false,
            completion: None,
            order: None,
            project_id: None,
            project_name: None,
            area_id: None,
            area_name: None,
            parent_id: None,
            start_date: Some("3099-01-01T00:00:00Z".into()),
            due_date: None,
            notes: None,
            tags: vec![],
            attachments: vec![],
            subtasks: vec![],
            reminders: vec![],
            is_overdue: false,
            is_in_inbox: false,
            is_in_today: false,
            is_scheduled: false,
            is_anytime: false,
            is_in_someday_maybe: false,
            is_waiting_for: false,
            is_delegated: false,
            created_at: None,
            updated_at: None,
            completed_at: None,
            is_recurring: false,
            is_template: false,
            template_id: None,
            instance_number: None,
            occurrence_date: None,
            recurrence: None,
            is_logged: false,
            logged_area_name: None,
            logged_project_name: None,
            logged_parent_title: None,
            options: None,
            options_edited: false,
            task_type: None,
            is_trashed: false,
            trashed_at: None,
            trashed_batch_id: None,
            is_context_parent: false,
            is_inbox_departure: false,
            copy_attachments_from: None,
        };
        assert_eq!(task_title_prefix_width(&t), 4);
    }
}
