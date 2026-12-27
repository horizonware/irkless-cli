//! The date grammar for single-line capture.
//!
//! Split out from the passes that use it because it is the part with real
//! vocabulary — and the part most likely to grow. Everything here is
//! deliberately narrower than [`crate::core::nl_date`]'s field-level grammar:
//! a scanner that fires on ordinary prose is worse than one that misses a
//! phrasing, because the user loses words out of their title without noticing.
//!
//! Accepted forms are listed on [`resolve`]; each rejection has a test.

use chrono::{Datelike, NaiveDate, Weekday};

use super::{Piece, Scan, Span};
use crate::core::month::{add_days, is_storable};
use crate::core::nl_date::add_months;

/// The longest date phrase the scanner will consider, in words
/// (`in 3 days time`).
const MAX_PHRASE_WORDS: usize = 4;

/// One recognised date phrase.
struct DateHit {
    span: Span,
    date: NaiveDate,
    /// Was it prefixed `defer:` / `d:`? Only consulted when the line holds
    /// exactly one date.
    marker: bool,
}

/// A word of unclaimed text, lowercased, with its position in the line.
struct Word {
    start: usize,
    end: usize,
    text: String,
}

/// Find up to two dates and assign their roles: one date is a due date (or a
/// defer date when marked), two dates are earliest-defer / latest-due with any
/// markers ignored. Later dates stay in the title rather than being dropped.
pub(super) fn extract_dates(
    line: &str,
    today: NaiveDate,
    scan: &mut Scan,
) -> (Option<NaiveDate>, Option<NaiveDate>) {
    let hits = scan_dates(line, scan, today);
    let used = hits.iter().take(2).collect::<Vec<_>>();
    let roles = match used.as_slice() {
        [] => (None, None),
        [one] => {
            if one.marker {
                (Some(one.date), None)
            } else {
                (None, Some(one.date))
            }
        }
        [first, second, ..] => {
            if first.date <= second.date {
                (Some(first.date), Some(second.date))
            } else {
                (Some(second.date), Some(first.date))
            }
        }
    };
    let spans: Vec<Span> = used.iter().map(|hit| hit.span).collect();
    for span in spans {
        scan.take(span, Piece::Date);
    }
    roles
}

fn scan_dates(line: &str, scan: &Scan, today: NaiveDate) -> Vec<DateHit> {
    let mut hits = Vec::new();
    for run in free_runs(line, scan) {
        let words = words_in(line, run);
        let mut index = 0usize;
        while index < words.len() {
            let longest = MAX_PHRASE_WORDS.min(words.len() - index);
            let mut matched = 0usize;
            for length in (1..=longest).rev() {
                let Some(phrase) = words.get(index..index + length) else {
                    continue;
                };
                if let Some(hit) = match_phrase(phrase, today) {
                    hits.push(hit);
                    matched = length;
                    break;
                }
            }
            index += matched.max(1);
        }
    }
    hits
}

fn match_phrase(words: &[Word], today: NaiveDate) -> Option<DateHit> {
    let first = words.first()?;
    let last = words.last()?;
    let (marker, texts) = split_marker(words)?;
    let date = resolve(&texts, today)?;
    Some(DateHit {
        span: Span {
            start: first.start,
            end: last.end,
        },
        date,
        marker,
    })
}

/// Peel a `defer:` / `d:` prefix off the phrase, whether it is attached to the
/// first word (`d:fri`) or standing alone before it (`defer: fri`).
fn split_marker(words: &[Word]) -> Option<(bool, Vec<&str>)> {
    let mut texts: Vec<&str> = words.iter().map(|word| word.text.as_str()).collect();
    let first = *texts.first()?;
    if first == "d:" || first == "defer:" {
        texts.remove(0);
        return if texts.is_empty() {
            None
        } else {
            Some((true, texts))
        };
    }
    for prefix in ["defer:", "d:"] {
        if let Some(rest) = first.strip_prefix(prefix) {
            if rest.is_empty() {
                return None;
            }
            texts[0] = rest;
            return Some((true, texts));
        }
    }
    Some((false, texts))
}

/// The accepted date grammar, by phrase length.
///
/// Deliberately excludes forms that read as ordinary prose: a bare number
/// (`3`), a bare month name (`may`, `march`), the bare offset (`3 days` —
/// `in` is required), and `now` / `tom` / `tod`, which are a word and two
/// names. `nl_date` accepts all of those because there it is the whole field.
fn resolve(words: &[&str], today: NaiveDate) -> Option<NaiveDate> {
    let date = match words {
        [one] => iso(one)
            .or_else(|| slashed(one, today))
            .or_else(|| keyword(one, today))
            .or_else(|| weekday_from_name(one).map(|day| next_weekday(day, today))),
        [a, b] => period(a, b, today)
            .or_else(|| prefixed_weekday(a, b, today))
            .or_else(|| day_month(a, b, None, today)),
        [a, b, c] => offset(a, b, c, today).or_else(|| day_month(a, b, Some(c), today)),
        [a, b, c, "time"] => offset(a, b, c, today),
        _ => None,
    };
    date.filter(|date| is_storable(*date))
}

fn iso(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()
}

/// `12/08/2026`, `12/08/26`, `12/08` — day-first, matching the task form's UK
/// dialect. A year-less date that has already passed rolls to next year.
fn slashed(text: &str, today: NaiveDate) -> Option<NaiveDate> {
    let parts: Vec<&str> = text.split('/').collect();
    if !parts
        .iter()
        .all(|part| !part.is_empty() && part.len() <= 4 && part.chars().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    let number = |part: Option<&&str>| part.and_then(|text| text.parse::<i32>().ok());
    let day = number(parts.first())?;
    let month = number(parts.get(1))?;
    match parts.len() {
        2 => ymd(today.year(), month, day).map(|date| roll_forward(date, today)),
        3 => {
            let year = number(parts.get(2))?;
            let year = if parts.get(2).is_some_and(|part| part.len() <= 2) {
                2000 + year
            } else {
                year
            };
            ymd(year, month, day)
        }
        _ => None,
    }
}

fn keyword(text: &str, today: NaiveDate) -> Option<NaiveDate> {
    match text {
        "today" => Some(today),
        "tomorrow" | "tmr" | "tmrw" => today.succ_opt(),
        "yesterday" | "yest" => today.pred_opt(),
        _ => None,
    }
}

fn period(first: &str, second: &str, today: NaiveDate) -> Option<NaiveDate> {
    if first != "next" {
        return None;
    }
    match second {
        // The first day of next week, never today (app `update-capture-next-week`).
        "week" => Some(next_weekday(Weekday::Mon, today)),
        "fortnight" => Some(today + chrono::Duration::days(14)),
        "month" => add_months(today, 1),
        "year" => add_months(today, 12),
        _ => None,
    }
}

fn prefixed_weekday(first: &str, second: &str, today: NaiveDate) -> Option<NaiveDate> {
    if !matches!(first, "next" | "this" | "coming" | "on") {
        return None;
    }
    weekday_from_name(second).map(|day| next_weekday(day, today))
}

/// `in 3 days`, `in a week`, `in 6 months`. The `in` is mandatory: without it
/// `3 days` is a quantity far more often than it is a deadline.
fn offset(first: &str, count: &str, unit: &str, today: NaiveDate) -> Option<NaiveDate> {
    if first != "in" {
        return None;
    }
    let count: i64 = match count {
        "a" | "an" | "one" => 1,
        number => number.parse().ok()?,
    };
    match unit.trim_end_matches('s') {
        "day" => add_days(today, count),
        "week" => add_days(today, count.checked_mul(7)?),
        "fortnight" => add_days(today, count.checked_mul(14)?),
        "month" => add_months(today, count),
        "year" => add_months(today, count.checked_mul(12)?),
        _ => None,
    }
}

/// `1 sept`, `sept 1`, `12 may 2027`, `1st september`. The month must be
/// spelled, so a bare number is never a date and a bare month never is either.
fn day_month(
    first: &str,
    second: &str,
    year: Option<&&str>,
    today: NaiveDate,
) -> Option<NaiveDate> {
    let (day, month) = match (day_number(first), month_number(second)) {
        (Some(day), Some(month)) => (day, month),
        _ => (day_number(second)?, month_number(first)?),
    };
    match year {
        Some(text) => {
            let year: i32 = text.parse().ok()?;
            if text.len() != 4 {
                return None;
            }
            ymd(year, month, day)
        }
        None => ymd(today.year(), month, day).map(|date| roll_forward(date, today)),
    }
}

fn day_number(text: &str) -> Option<i32> {
    let bare = ["st", "nd", "rd", "th"]
        .iter()
        .find_map(|suffix| text.strip_suffix(suffix))
        .unwrap_or(text);
    let day: i32 = bare.parse().ok()?;
    (1..=31).contains(&day).then_some(day)
}

fn month_number(text: &str) -> Option<i32> {
    let month = match text {
        "jan" | "january" => 1,
        "feb" | "february" => 2,
        "mar" | "march" => 3,
        "apr" | "april" => 4,
        "may" => 5,
        "jun" | "june" => 6,
        "jul" | "july" => 7,
        "aug" | "august" => 8,
        "sep" | "sept" | "september" => 9,
        "oct" | "october" => 10,
        "nov" | "november" => 11,
        "dec" | "december" => 12,
        _ => return None,
    };
    Some(month)
}

fn weekday_from_name(name: &str) -> Option<Weekday> {
    match name {
        "monday" | "mon" => Some(Weekday::Mon),
        "tuesday" | "tue" | "tues" => Some(Weekday::Tue),
        "wednesday" | "wed" | "weds" => Some(Weekday::Wed),
        "thursday" | "thu" | "thur" | "thurs" => Some(Weekday::Thu),
        "friday" | "fri" => Some(Weekday::Fri),
        "saturday" | "sat" => Some(Weekday::Sat),
        "sunday" | "sun" => Some(Weekday::Sun),
        _ => None,
    }
}

/// The next occurrence strictly after today, matching the task form's rule.
fn next_weekday(target: Weekday, today: NaiveDate) -> NaiveDate {
    let ahead = (target.num_days_from_monday() + 7 - today.weekday().num_days_from_monday()) % 7;
    let ahead = if ahead == 0 { 7 } else { ahead };
    today + chrono::Duration::days(i64::from(ahead))
}

fn ymd(year: i32, month: i32, day: i32) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(year, u32::try_from(month).ok()?, u32::try_from(day).ok()?)
}

/// A year-less date in the past almost always means the one coming up.
fn roll_forward(date: NaiveDate, today: NaiveDate) -> NaiveDate {
    if date >= today {
        date
    } else {
        add_months(date, 12).unwrap_or(date)
    }
}

// -- word scanning over unclaimed text ---------------------------------

/// Maximal ranges of unclaimed bytes.
fn free_runs(line: &str, scan: &Scan) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    let mut start: Option<usize> = None;
    for (i, _) in line.char_indices() {
        match (scan.free(i), start) {
            (true, None) => start = Some(i),
            (false, Some(from)) => {
                runs.push((from, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(from) = start {
        runs.push((from, line.len()));
    }
    runs
}

/// Whitespace-delimited words within a run, lowercased, positioned in `line`.
fn words_in(line: &str, run: (usize, usize)) -> Vec<Word> {
    let (from, to) = run;
    let Some(slice) = line.get(from..to) else {
        return Vec::new();
    };
    let mut words = Vec::new();
    let mut start: Option<usize> = None;
    let push = |words: &mut Vec<Word>, begin: usize, end: usize| {
        if let Some(text) = line.get(begin..end) {
            words.push(Word {
                start: begin,
                end,
                text: text.to_lowercase(),
            });
        }
    };
    for (offset, ch) in slice.char_indices() {
        if ch.is_whitespace() {
            if let Some(begin) = start.take() {
                push(&mut words, from + begin, from + offset);
            }
        } else if start.is_none() {
            start = Some(offset);
        }
    }
    if let Some(begin) = start {
        push(&mut words, from + begin, to);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::super::{CaptureTarget, ParsedCapture, TargetKind, parse};
    use chrono::NaiveDate;

    /// Sunday 2 August 2026 — the same anchor the sibling tests use.
    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 8, 2).unwrap()
    }

    fn ymd_on(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    fn on(line: &str) -> ParsedCapture {
        let targets = vec![CaptureTarget::new("Inbox", TargetKind::Location)];
        parse(line, today(), &[], &targets)
    }

    #[test]
    fn a_date_outside_years_1_to_9999_stays_in_the_title() {
        for text in [
            "in 9999999999999 days",
            "in 999999999 weeks",
            "in 9223372036854775807 weeks",
            "in 9223372036854775807 fortnights",
            "in 9223372036854775807 months",
            "in 9223372036854775807 years",
            "in 9000 years",
            "0000-01-01",
            "+10000-01-01",
            "1/1/0000",
        ] {
            let line = format!("buy milk {text}");
            let parsed = on(&line);
            assert_eq!(parsed.title, line);
            assert_eq!((parsed.due, parsed.defer), (None, None), "{text}");
        }
        assert_eq!(on("x 9999-12-31").due, Some(ymd_on(9999, 12, 31)));
    }

    // -- dates: recognition -------------------------------------------------

    #[test]
    fn a_weekday_is_recognised_and_stripped() {
        let parsed = on("submit report fri");
        assert_eq!(parsed.title, "submit report");
        assert_eq!(parsed.due, Some(ymd_on(2026, 8, 7)));
    }

    #[test]
    fn iso_and_slashed_dates() {
        assert_eq!(on("renew 2026-09-12").due, Some(ymd_on(2026, 9, 12)));
        assert_eq!(on("renew 12/09/2026").due, Some(ymd_on(2026, 9, 12)));
        assert_eq!(on("renew 12/09/26").due, Some(ymd_on(2026, 9, 12)));
    }

    #[test]
    fn a_year_less_date_rolls_forward_when_it_has_passed() {
        assert_eq!(on("renew 12/09").due, Some(ymd_on(2026, 9, 12)));
        assert_eq!(on("renew 12/01").due, Some(ymd_on(2027, 1, 12)));
    }

    #[test]
    fn date_literals() {
        assert_eq!(on("pay 1 sept").due, Some(ymd_on(2026, 9, 1)));
        assert_eq!(on("pay sept 1").due, Some(ymd_on(2026, 9, 1)));
        assert_eq!(on("pay 1st september").due, Some(ymd_on(2026, 9, 1)));
        assert_eq!(on("pay 12 May 2027").due, Some(ymd_on(2027, 5, 12)));
    }

    #[test]
    fn keywords_and_periods() {
        assert_eq!(on("ring back today").due, Some(ymd_on(2026, 8, 2)));
        assert_eq!(on("ring back tomorrow").due, Some(ymd_on(2026, 8, 3)));
        assert_eq!(on("ring back next week").due, Some(ymd_on(2026, 8, 3)));
        assert_eq!(on("ring back next month").due, Some(ymd_on(2026, 9, 2)));
    }

    /// `next week` is the next Monday: on Wednesday 2 Sep 2026, Monday 7 Sep.
    #[test]
    fn next_week_is_the_next_monday() {
        let targets = vec![CaptureTarget::new("Inbox", TargetKind::Location)];
        let parsed = parse("meet next week", ymd_on(2026, 9, 2), &[], &targets);
        assert_eq!(parsed.title, "meet");
        assert_eq!(parsed.due, Some(ymd_on(2026, 9, 7)));
    }

    /// The fallback crate lexes `next month` as `next mon(day)`; this grammar
    /// owns the vocabulary, same as `nl_date` does.
    #[test]
    fn next_month_is_a_month_not_a_monday() {
        assert_ne!(on("x next month").due, on("x next monday").due);
        assert_eq!(on("x next monday").due, Some(ymd_on(2026, 8, 3)));
    }

    #[test]
    fn weekday_filler_words_are_consumed_with_the_date() {
        let parsed = on("call the bank on friday");
        assert_eq!(parsed.title, "call the bank");
        assert_eq!(parsed.due, Some(ymd_on(2026, 8, 7)));
    }

    #[test]
    fn the_offset_form_is_recognised_with_its_preposition() {
        let parsed = on("restock in 3 days");
        assert_eq!(parsed.title, "restock");
        assert_eq!(parsed.due, Some(ymd_on(2026, 8, 5)));
        assert_eq!(on("restock in a week").due, Some(ymd_on(2026, 8, 9)));
        assert_eq!(on("restock in 2 weeks time").due, Some(ymd_on(2026, 8, 16)));
    }

    // -- dates: what must NOT match ----------------------------------------
    //
    // These are the cases a naive "run nl_date over every substring" scanner
    // gets wrong, which is why the grammar is hand-written.

    #[test]
    fn a_bare_number_is_not_a_date() {
        let parsed = on("buy 3 apples");
        assert_eq!(parsed.title, "buy 3 apples");
        assert_eq!(parsed.due, None);
    }

    #[test]
    fn a_bare_month_name_is_not_a_date() {
        let parsed = on("call May about the invoice");
        assert_eq!(parsed.title, "call May about the invoice");
        assert_eq!(parsed.due, None);
        let parsed = on("review the march plans");
        assert_eq!(parsed.title, "review the march plans");
        assert_eq!(parsed.due, None);
    }

    #[test]
    fn the_bare_offset_form_needs_its_preposition() {
        let parsed = on("3 days of food");
        assert_eq!(parsed.title, "3 days of food");
        assert_eq!(parsed.due, None);
    }

    #[test]
    fn a_weekday_inside_a_word_is_not_a_date() {
        let parsed = on("monitor the situation");
        assert_eq!(parsed.title, "monitor the situation");
        assert_eq!(parsed.due, None);
    }

    #[test]
    fn names_that_read_as_keywords_are_not_dates() {
        for line in ["call tom", "do it now", "ask tod"] {
            let parsed = on(line);
            assert_eq!(parsed.due, None, "{line:?} should not resolve");
            assert_eq!(parsed.title, line);
        }
    }

    // -- dates: roles -------------------------------------------------------

    #[test]
    fn one_date_is_a_due_date() {
        let parsed = on("pay invoice tomorrow");
        assert_eq!(parsed.due, Some(ymd_on(2026, 8, 3)));
        assert_eq!(parsed.defer, None);
    }

    #[test]
    fn a_marked_single_date_is_a_defer_date() {
        for line in ["chase supplier d:tomorrow", "chase supplier defer:tomorrow"] {
            let parsed = on(line);
            assert_eq!(parsed.defer, Some(ymd_on(2026, 8, 3)), "{line:?}");
            assert_eq!(parsed.due, None, "{line:?}");
            assert_eq!(parsed.title, "chase supplier", "{line:?}");
        }
    }

    #[test]
    fn a_detached_marker_also_defers() {
        let parsed = on("chase supplier defer: tomorrow");
        assert_eq!(parsed.defer, Some(ymd_on(2026, 8, 3)));
        assert_eq!(parsed.title, "chase supplier");
    }

    #[test]
    fn two_dates_split_earliest_defer_latest_due() {
        let parsed = on("book venue 20/09 12/09");
        assert_eq!(parsed.defer, Some(ymd_on(2026, 9, 12)));
        assert_eq!(parsed.due, Some(ymd_on(2026, 9, 20)));
        assert_eq!(parsed.title, "book venue");
    }

    /// Decision 3: with two dates the markers stop mattering entirely. Anchored
    /// on Sunday 2 Aug, `mon` is the 3rd and `fri` the 7th, so the marked
    /// `d:fri` still ends up as the *due* date.
    #[test]
    fn two_marked_dates_still_split_by_value() {
        let parsed = on("ship it d:fri d:mon");
        assert_eq!(parsed.defer, Some(ymd_on(2026, 8, 3)));
        assert_eq!(parsed.due, Some(ymd_on(2026, 8, 7)));
        assert_eq!(parsed.title, "ship it");
    }

    #[test]
    fn a_third_date_stays_in_the_title() {
        let parsed = on("plan mon tue wed");
        assert_eq!(parsed.defer, Some(ymd_on(2026, 8, 3)));
        assert_eq!(parsed.due, Some(ymd_on(2026, 8, 4)));
        assert_eq!(parsed.title, "plan wed");
    }
}
