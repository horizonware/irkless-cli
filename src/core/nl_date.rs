//! Natural-language date entry for the task form's *Defer Until* / *Due By*
//! fields.
//!
//! The form keeps whatever the user typed as raw text while the modal is open
//! (so "next tuesday" can be edited to "next wednesday" without doing calendar
//! arithmetic in your head); this module turns that text into a real date at
//! commit time, and drives the live hint shown beside the field.
//!
//! Pure domain: it takes the text plus "today" and returns a date. No clock,
//! no terminal, no store — callers supply `today` so every rule is testable.
//!
//! # Resolution order
//!
//! 1. ISO `YYYY-MM-DD` — what the calendar overlay writes and what a reopened
//!    modal is seeded with, so it must never reach a fuzzy rule.
//! 2. Our own keywords: `today`, `tomorrow`, `yesterday`, and periods —
//!    `next`/`last`/`previous`/`this` + `week`/`fortnight`/`month`/`year`
//!    (plurals and `wk`/`mth`/`mo`/`yr` too). Month anchors: `end of month`
//!    (`eom`, `end of next month`) is that month's last day; `next month 5`
//!    (`5th of next month`) is that day of it, unparsed if the month is short.
//! 3. Weekday names, with `next`/`this`/`on`/`coming` treated as filler:
//!    both `tuesday` and `next tuesday` mean the next Tuesday strictly after
//!    today.
//! 4. Offsets: `in 3 days`, `3 days`, `2 weeks`, `a month`, `4 days ago`.
//! 5. Anything left over goes to the [`interim`] crate, which covers date
//!    literals (`1 sept`, `sept 1`, `01/09/2026`, `12 May 2027`) and the
//!    phrasings we don't spell out.
//!
//! Steps 2–4 exist because the fallback crate lexes `month` as `mon(day)`
//! (`last month`, `this month`, `next months` all came back as a Monday) —
//! the leading rules own the vocabulary we promise, and the fallback never
//! sees a `month` word at all.

use chrono::{Datelike, NaiveDate, TimeZone, Utc, Weekday};

use crate::core::month::{add_days, is_storable};

/// Longest run of digits handed to the fallback: enough for any date or
/// time, too short to overflow its arithmetic.
const MAX_FALLBACK_DIGITS: usize = 6;

/// Longest run of letters handed to the fallback.
const MAX_FALLBACK_LETTERS: usize = 15;

/// What a date field's raw text means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DateInput {
    /// Blank (or whitespace-only) — the field carries no date.
    Empty,
    /// The text resolved to a calendar date.
    Resolved(NaiveDate),
    /// Non-blank text that no rule could interpret.
    Unparsed,
}

impl DateInput {
    /// The resolved date, if there is one.
    pub(crate) fn date(self) -> Option<NaiveDate> {
        match self {
            Self::Resolved(d) => Some(d),
            Self::Empty | Self::Unparsed => None,
        }
    }
}

/// Interpret a date field's raw text relative to `today`.
pub(crate) fn interpret(input: &str, today: NaiveDate) -> DateInput {
    let raw = input.trim();
    if raw.is_empty() {
        return DateInput::Empty;
    }
    let text = normalise(raw);
    let resolved = iso(&text)
        .or_else(|| keyword(&text, today))
        .or_else(|| weekday(&text, today))
        .or_else(|| offset(&text, today))
        .or_else(|| fallback(raw, today))
        .filter(|date| is_storable(*date));
    match resolved {
        Some(date) => DateInput::Resolved(date),
        None => DateInput::Unparsed,
    }
}

/// The canonical `YYYY-MM-DD` string a resolved field commits as.
pub(crate) fn to_iso(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

/// Short human form for the live hint beside the field, e.g. `Tue 4 Aug`.
/// Includes the year when it isn't the current one.
pub(crate) fn hint_label(date: NaiveDate, today: NaiveDate) -> String {
    if date.year() == today.year() {
        date.format("%a %-d %b").to_string()
    } else {
        date.format("%a %-d %b %Y").to_string()
    }
}

/// Lowercase, and collapse runs of whitespace to single spaces.
fn normalise(text: &str) -> String {
    text.to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn iso(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()
}

fn keyword(text: &str, today: NaiveDate) -> Option<NaiveDate> {
    match text {
        "today" | "tod" | "now" => Some(today),
        "tomorrow" | "tom" | "tmr" | "tmrw" => today.succ_opt(),
        "yesterday" | "yest" => today.pred_opt(),
        _ => end_of_month(text, today)
            .or_else(|| day_of_month(text, today))
            .or_else(|| period(text, today)),
    }
}

/// `month`, `this month`, `next month`, `last month`… → months from today's.
fn month_shift(text: &str) -> Option<i64> {
    let text = text.strip_prefix("the ").unwrap_or(text);
    let (direction, unit) = text.split_once(' ').unwrap_or(("this", text));
    if !matches!(unit, "month" | "mth" | "mo") {
        return None;
    }
    match direction {
        "this" => Some(0),
        "next" => Some(1),
        "last" | "previous" | "prev" => Some(-1),
        _ => None,
    }
}

/// `end of month`, `end of the month`, `eom`, `end of next month`: the last
/// day of that month.
fn end_of_month(text: &str, today: NaiveDate) -> Option<NaiveDate> {
    let shift = match text {
        "eom" => 0,
        _ => month_shift(text.strip_prefix("end of ")?)?,
    };
    let month = add_months(today.with_day(1)?, shift)?;
    month.with_day(days_in_month(month.year(), month.month())?)
}

/// `next month 5`, `this month the 12th`, `5th of next month`, `the 5th next
/// month`: that day of that month. A day the month doesn't have is no match
/// (and so unparsed), never clamped to a different date.
fn day_of_month(text: &str, today: NaiveDate) -> Option<NaiveDate> {
    let (month_text, day_text) = ["this ", "next ", "last ", "previous ", "prev "]
        .iter()
        .find_map(|d| {
            let pos = text.find(d)?;
            let rest = &text[pos..];
            let unit_end = rest.find(" month").map(|i| i + " month".len())?;
            let month_text = &rest[..unit_end];
            let day_text = format!("{} {}", &text[..pos], &rest[unit_end..]);
            Some((month_text.to_string(), day_text))
        })?;
    let day_text = day_text.trim();
    let day_text = day_text.strip_suffix(" of").unwrap_or(day_text).trim();
    let day_text = day_text.strip_prefix("the ").unwrap_or(day_text);
    let digits = day_text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let suffix = &day_text[digits.len()..];
    if digits.is_empty() || !matches!(suffix, "" | "st" | "nd" | "rd" | "th") {
        return None;
    }
    let day: u32 = digits.parse().ok()?;
    let month = add_months(today.with_day(1)?, month_shift(&month_text)?)?;
    month.with_day(day)
}

/// `next month`, `last week`, `this year`, `previous fortnight`…: one period
/// forward, back, or (`this`) today — except `next week`, which is the first
/// day of next week (app `update-capture-next-week`).
fn period(text: &str, today: NaiveDate) -> Option<NaiveDate> {
    let (direction, unit) = text.split_once(' ')?;
    let count: i64 = match direction {
        "next" => 1,
        "last" | "previous" | "prev" => -1,
        "this" => 0,
        _ => return None,
    };
    match unit.trim_end_matches('s') {
        "week" | "wk" if count == 1 => Some(next_monday(today)),
        "week" | "wk" => Some(today + chrono::Duration::days(7 * count)),
        "fortnight" => Some(today + chrono::Duration::days(14 * count)),
        "month" | "mth" | "mo" => add_months(today, count),
        "year" | "yr" => add_months(today, 12 * count),
        _ => None,
    }
}

/// The first day of next week: the next Monday strictly after today (1–7
/// days on). The CLI has no week-start setting, so its weeks start on Monday.
fn next_monday(today: NaiveDate) -> NaiveDate {
    today + chrono::Duration::days(i64::from(7 - today.weekday().num_days_from_monday()))
}

/// `interim` reads any `month…` word as `mon(day)`. Text our rules didn't
/// claim that still says "month" is unparsed, never a silent Monday.
fn mentions_month(text: &str) -> bool {
    text.split(|c: char| !c.is_alphabetic())
        .any(|w| w.starts_with("month") || w == "mth" || w == "mths")
}

/// A weekday name, optionally prefixed with a filler word. Resolves to the
/// next occurrence *strictly after* today, so a bare `tuesday` typed on a
/// Tuesday means the one a week out.
fn weekday(text: &str, today: NaiveDate) -> Option<NaiveDate> {
    let bare = text
        .strip_prefix("next ")
        .or_else(|| text.strip_prefix("this "))
        .or_else(|| text.strip_prefix("on "))
        .or_else(|| text.strip_prefix("coming "))
        .unwrap_or(text);
    let target = weekday_from_name(bare)?;
    let ahead = (target.num_days_from_monday() + 7 - today.weekday().num_days_from_monday()) % 7;
    let ahead = if ahead == 0 { 7 } else { ahead };
    Some(today + chrono::Duration::days(i64::from(ahead)))
}

pub(crate) fn weekday_from_name(name: &str) -> Option<Weekday> {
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

/// `in 3 days`, `3 days`, `2 weeks`, `a month`, `6 weeks time`, `4 days ago`.
fn offset(text: &str, today: NaiveDate) -> Option<NaiveDate> {
    let mut words: Vec<&str> = text.split(' ').collect();
    if words.first() == Some(&"in") {
        words.remove(0);
    }
    let mut back = false;
    while let Some(last) = words.last() {
        match *last {
            "ago" => {
                back = true;
                words.pop();
            }
            // "in 3 days time" / "in 3 days' time"
            "time" | "'s" => {
                words.pop();
            }
            _ => break,
        }
    }
    let [count, unit] = words[..] else {
        return None;
    };
    let count: i64 = match count {
        "a" | "an" | "one" => 1,
        n => n.parse().ok()?,
    };
    let count = if back { count.checked_neg()? } else { count };
    match unit.trim_end_matches('s') {
        "day" => add_days(today, count),
        "week" => add_days(today, count.checked_mul(7)?),
        "fortnight" => add_days(today, count.checked_mul(14)?),
        "month" => add_months(today, count),
        "year" => add_months(today, count.checked_mul(12)?),
        _ => None,
    }
}

/// Everything our own rules didn't claim, handed to `interim`. It wants a
/// `DateTime` for "now"; midday UTC keeps the arithmetic clear of any
/// day-boundary rounding.
fn fallback(raw: &str, today: NaiveDate) -> Option<NaiveDate> {
    if mentions_month(&raw.to_lowercase()) {
        return None;
    }
    let noon = today.and_hms_opt(12, 0, 0)?;
    let now = Utc.from_utc_datetime(&noon);
    interim::parse_date_string(&fallback_text(raw)?, now, interim::Dialect::Uk)
        .ok()
        .map(|dt| dt.date_naive())
}

/// `raw` in a form `interim` can't panic on, or `None` when there is none. It
/// does unchecked arithmetic on the numbers it reads, and after a number it
/// asserts that a word is lower case and at most 15 letters. Only the `T` of
/// `2026-09-01T10:00` has to be a capital, and a space does the same job.
fn fallback_text(raw: &str) -> Option<String> {
    let digits = |run: &str| run.len() > MAX_FALLBACK_DIGITS;
    let letters = |run: &str| run.len() > MAX_FALLBACK_LETTERS;
    if raw.split(|c: char| !c.is_ascii_digit()).any(digits)
        || raw.split(|c: char| !c.is_ascii_alphabetic()).any(letters)
    {
        return None;
    }
    let mut text = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    let mut after_number = false;
    while let Some(c) = chars.next() {
        let separator = c == 'T' && after_number && chars.peek().is_some_and(char::is_ascii_digit);
        text.push(if separator {
            ' '
        } else {
            c.to_ascii_lowercase()
        });
        if !c.is_whitespace() {
            after_number = c.is_ascii_digit();
        }
    }
    Some(text)
}

/// Shift by whole months, keeping the day of month where the target month is
/// long enough and clamping to its last day where it isn't (31 Jan + 1 month
/// = 28/29 Feb).
pub(crate) fn add_months(date: NaiveDate, months: i64) -> Option<NaiveDate> {
    let zero_based =
        (i64::from(date.year()) * 12 + i64::from(date.month0())).checked_add(months)?;
    let year = i32::try_from(zero_based.div_euclid(12)).ok()?;
    let month = u32::try_from(zero_based.rem_euclid(12)).ok()? + 1;
    let day = date.day().min(days_in_month(year, month)?);
    NaiveDate::from_ymd_opt(year, month, day)
}

pub(crate) fn days_in_month(year: i32, month: u32) -> Option<u32> {
    let first = NaiveDate::from_ymd_opt(year, month, 1)?;
    Some(u32::from(first.num_days_in_month()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sunday 2 August 2026 — the anchor for every case below.
    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 8, 2).unwrap()
    }

    fn on(input: &str) -> DateInput {
        interpret(input, today())
    }

    fn date(input: &str) -> NaiveDate {
        on(input)
            .date()
            .unwrap_or_else(|| panic!("{input:?} should resolve"))
    }

    fn ymd(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn blank_input_is_empty_not_unparsed() {
        assert_eq!(on(""), DateInput::Empty);
        assert_eq!(on("   "), DateInput::Empty);
    }

    #[test]
    fn a_date_outside_years_1_to_9999_is_unparsed() {
        for text in [
            "in 9999999999999 days",
            "9999999999999 days ago",
            "in 999999999 weeks",
            "in 9223372036854775807 weeks",
            "in 9223372036854775807 fortnights",
            "-9223372036854775808 days ago",
            "in 9223372036854775807 months",
            "in 9223372036854775807 years",
            "in 25769803776 months",
            "in 300000 years",
            "in 9000 years",
            "3000 years ago",
            "99999999999999999999 days",
            "9999999999999999 hours",
            "in 9999999999999 mins",
            "in 999999 centuries",
            "0000-01-01",
            "+10000-01-01",
            "-0001-01-01",
            "1 jan 99999999999",
        ] {
            assert_eq!(on(text), DateInput::Unparsed, "{text}");
        }
        assert_eq!(date("9999-12-31"), ymd(9999, 12, 31));
        assert_eq!(date("0001-01-01"), ymd(1, 1, 1));
        assert_eq!(date("in 5000 weeks"), ymd(2122, 5, 31));
    }

    #[test]
    fn capitals_after_a_number_read_as_lower_case() {
        for text in [
            "friday 5PM",
            "tomorrow 9AM",
            "2026-08-02 5PM",
            "FRIDAY 5 Pm",
            "friday 5P",
            "2026-09-01 10:00Z",
            "SEPT5",
            "1 SEPT",
        ] {
            assert_eq!(on(text), on(&text.to_lowercase()), "{text}");
        }
        assert_eq!(date("friday 5PM"), ymd(2026, 8, 7));
        assert_eq!(date("SEPT5"), ymd(2026, 9, 5));
        assert_eq!(on("T5"), DateInput::Unparsed);
        for text in ["2026-09-01T10:00", "2026-09-01T10:00:00Z"] {
            assert_eq!(date(text), ymd(2026, 9, 1), "{text}");
        }
    }

    #[test]
    fn a_very_long_word_is_unparsed() {
        assert_eq!(on("friday 5 abcdefghijklmnop"), DateInput::Unparsed);
        assert_eq!(on("5 ABCDEFGHIJKLMNOPQRSTUVWXYZ"), DateInput::Unparsed);
    }

    /// Any text can be typed, and the form reads it on every draw.
    #[test]
    fn random_text_never_panics() {
        const PARTS: [&str; 40] = [
            "friday",
            "FRI",
            "sept",
            "May",
            "next",
            "last",
            "ago",
            "in",
            "a",
            "T",
            "t",
            "Z",
            "PM",
            "am",
            "P",
            "days",
            "Weeks",
            "hours",
            "years",
            "month",
            "abcdefghijklmnopq",
            "0",
            "5",
            "12",
            "31",
            "99",
            "2026",
            "999999",
            "9999999",
            "-",
            "/",
            ":",
            ".",
            ",",
            "+",
            " ",
            " ",
            " ",
            "é",
            "\u{212A}",
        ];
        // xorshift64, fixed seed.
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut below = |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state >> 33).unwrap() % n
        };
        for _ in 0..20_000 {
            let len = 1 + below(9);
            let text: String = (0..len).map(|_| PARTS[below(PARTS.len())]).collect();
            if let Some(day) = on(&text).date() {
                assert!(is_storable(day), "{text:?}");
            }
        }
    }

    #[test]
    fn iso_passes_through_untouched() {
        assert_eq!(date("2026-09-01"), ymd(2026, 9, 1));
        assert_eq!(date("2027-02-28"), ymd(2027, 2, 28));
    }

    #[test]
    fn day_keywords() {
        assert_eq!(date("today"), ymd(2026, 8, 2));
        assert_eq!(date("tomorrow"), ymd(2026, 8, 3));
        assert_eq!(date("yesterday"), ymd(2026, 8, 1));
    }

    #[test]
    fn keywords_ignore_case_and_padding() {
        assert_eq!(date("  ToMoRRow "), ymd(2026, 8, 3));
        assert_eq!(date("Next   Week"), ymd(2026, 8, 3));
    }

    /// `next week` is the next Monday, never today: Sunday → the next day,
    /// Wednesday → five days on, Monday → a week out.
    #[test]
    fn next_week_is_the_next_monday() {
        let on_day =
            |y, m, d| interpret("next week", NaiveDate::from_ymd_opt(y, m, d).unwrap()).date();
        assert_eq!(on_day(2026, 8, 2), Some(ymd(2026, 8, 3)));
        assert_eq!(on_day(2026, 9, 2), Some(ymd(2026, 9, 7)));
        assert_eq!(on_day(2026, 8, 10), Some(ymd(2026, 8, 17)));
        assert_eq!(date("last week"), ymd(2026, 7, 26));
    }

    #[test]
    fn next_period_keywords() {
        assert_eq!(date("next week"), ymd(2026, 8, 3));
        assert_eq!(date("next month"), ymd(2026, 9, 2));
        assert_eq!(date("next year"), ymd(2027, 8, 2));
    }

    #[test]
    fn last_and_this_period_keywords() {
        assert_eq!(date("last week"), ymd(2026, 7, 26));
        assert_eq!(date("last month"), ymd(2026, 7, 2));
        assert_eq!(date("last year"), ymd(2025, 8, 2));
        assert_eq!(date("previous fortnight"), ymd(2026, 7, 19));
        assert_eq!(date("this week"), today());
        assert_eq!(date("this month"), today());
        assert_eq!(date("this year"), today());
    }

    #[test]
    fn period_plurals_and_abbreviations() {
        assert_eq!(date("next months"), ymd(2026, 9, 2));
        assert_eq!(date("next mth"), ymd(2026, 9, 2));
        assert_eq!(date("next wk"), ymd(2026, 8, 3));
        assert_eq!(date("next yr"), ymd(2027, 8, 2));
        assert_eq!(date("last yr"), ymd(2025, 8, 2));
    }

    /// Before the period rule, each of these reached the fallback crate and
    /// came back as a Monday.
    #[test]
    fn no_month_phrase_ever_resolves_to_a_monday() {
        let monday = |s: &str| on(s).date().is_some_and(|d| d.weekday() == Weekday::Mon);
        for text in [
            "last month",
            "this month",
            "next months",
            "month",
            "the next month",
        ] {
            assert!(!monday(text), "{text} -> {:?}", on(text));
        }
        assert_eq!(on("month"), DateInput::Unparsed);
    }

    /// The fallback crate lexes "month" as "mon(day)"; our keyword rule has to
    /// win, or "next month" silently means "next Monday".
    #[test]
    fn next_month_is_a_month_not_a_monday() {
        assert_eq!(date("next month"), ymd(2026, 9, 2));
        assert_ne!(date("next month"), date("next monday"));
    }

    #[test]
    fn bare_weekday_is_the_next_occurrence() {
        assert_eq!(date("tuesday"), ymd(2026, 8, 4));
        assert_eq!(date("Tuesday"), ymd(2026, 8, 4));
        assert_eq!(date("tue"), ymd(2026, 8, 4));
        assert_eq!(date("friday"), ymd(2026, 8, 7));
    }

    #[test]
    fn next_weekday_means_the_same_as_the_bare_weekday() {
        for day in [
            "monday",
            "tuesday",
            "wednesday",
            "thursday",
            "friday",
            "saturday",
        ] {
            assert_eq!(
                date(day),
                date(&format!("next {day}")),
                "{day}: 'next' should be filler"
            );
        }
    }

    #[test]
    fn weekday_filler_words() {
        assert_eq!(date("this friday"), ymd(2026, 8, 7));
        assert_eq!(date("on friday"), ymd(2026, 8, 7));
        assert_eq!(date("coming friday"), ymd(2026, 8, 7));
    }

    /// Today is a Sunday, so "sunday" is the one a week out — never today.
    #[test]
    fn same_weekday_as_today_lands_a_week_out() {
        assert_eq!(date("sunday"), ymd(2026, 8, 9));
    }

    #[test]
    fn offsets_forward() {
        assert_eq!(date("in 3 days"), ymd(2026, 8, 5));
        assert_eq!(date("3 days"), ymd(2026, 8, 5));
        assert_eq!(date("2 weeks"), ymd(2026, 8, 16));
        assert_eq!(date("in 2 weeks time"), ymd(2026, 8, 16));
        assert_eq!(date("a week"), ymd(2026, 8, 9));
        assert_eq!(date("1 month"), ymd(2026, 9, 2));
        assert_eq!(date("in 6 months"), ymd(2027, 2, 2));
        assert_eq!(date("2 years"), ymd(2028, 8, 2));
    }

    #[test]
    fn offsets_backward() {
        assert_eq!(date("3 days ago"), ymd(2026, 7, 30));
        assert_eq!(date("2 weeks ago"), ymd(2026, 7, 19));
        assert_eq!(date("a month ago"), ymd(2026, 7, 2));
    }

    #[test]
    fn month_arithmetic_clamps_to_the_short_month() {
        let jan31 = ymd(2026, 1, 31);
        assert_eq!(
            interpret("next month", jan31).date(),
            Some(ymd(2026, 2, 28))
        );
        let leap = ymd(2028, 1, 31);
        assert_eq!(interpret("next month", leap).date(), Some(ymd(2028, 2, 29)));
        // 29 Feb + 1 year has nowhere to land but 28 Feb.
        let feb29 = ymd(2028, 2, 29);
        assert_eq!(interpret("next year", feb29).date(), Some(ymd(2029, 2, 28)));
    }

    #[test]
    fn month_arithmetic_crosses_the_year_boundary() {
        let nov = ymd(2026, 11, 15);
        assert_eq!(interpret("in 3 months", nov).date(), Some(ymd(2027, 2, 15)));
        let feb = ymd(2026, 2, 15);
        assert_eq!(
            interpret("3 months ago", feb).date(),
            Some(ymd(2025, 11, 15))
        );
    }

    /// Date literals we deliberately don't hand-roll — these come from the
    /// fallback crate, in UK (day-first) dialect.
    #[test]
    fn date_literals_come_from_the_fallback() {
        assert_eq!(date("1 sept"), ymd(2026, 9, 1));
        assert_eq!(date("sept 1"), ymd(2026, 9, 1));
        assert_eq!(date("01/09/2026"), ymd(2026, 9, 1));
        assert_eq!(date("12 May 2027"), ymd(2027, 5, 12));
    }

    #[test]
    fn nonsense_is_unparsed() {
        assert_eq!(on("gibberish"), DateInput::Unparsed);
        assert_eq!(on("nxt tuesdya"), DateInput::Unparsed);
        assert_eq!(on("2026-13-45"), DateInput::Unparsed);
        assert_eq!(on("!!"), DateInput::Unparsed);
    }

    #[test]
    fn iso_round_trips_through_to_iso() {
        assert_eq!(to_iso(date("next tuesday")), "2026-08-04");
        assert_eq!(date(&to_iso(date("next month"))), date("next month"));
    }

    #[test]
    fn hint_label_shows_the_year_only_when_it_differs() {
        assert_eq!(hint_label(ymd(2026, 8, 4), today()), "Tue 4 Aug");
        assert_eq!(hint_label(ymd(2027, 1, 4), today()), "Mon 4 Jan 2027");
    }

    #[test]
    fn end_of_month_is_the_last_day_of_that_month() {
        assert_eq!(date("end of month"), ymd(2026, 8, 31));
        assert_eq!(date("End of the  Month"), ymd(2026, 8, 31));
        assert_eq!(date("eom"), ymd(2026, 8, 31));
        assert_eq!(date("end of this month"), ymd(2026, 8, 31));
        assert_eq!(date("end of next month"), ymd(2026, 9, 30));
        assert_eq!(date("end of last month"), ymd(2026, 7, 31));
    }

    #[test]
    fn a_day_of_a_named_month() {
        assert_eq!(date("next month 5"), ymd(2026, 9, 5));
        assert_eq!(date("next month 5th"), ymd(2026, 9, 5));
        assert_eq!(date("5th of next month"), ymd(2026, 9, 5));
        assert_eq!(date("the 5th of next month"), ymd(2026, 9, 5));
        assert_eq!(date("the 21st next month"), ymd(2026, 9, 21));
        assert_eq!(date("this month the 12th"), ymd(2026, 8, 12));
        assert_eq!(date("last month 1"), ymd(2026, 7, 1));
    }

    #[test]
    fn a_day_the_month_lacks_is_unparsed_not_clamped() {
        assert_eq!(on("next month 31"), DateInput::Unparsed);
        assert_eq!(on("next month 0"), DateInput::Unparsed);
        assert_eq!(on("next month 5x"), DateInput::Unparsed);
    }

    #[test]
    fn month_anchors_roll_over_the_year_and_handle_february() {
        let dec = ymd(2026, 12, 31);
        assert_eq!(
            interpret("next month 5", dec),
            DateInput::Resolved(ymd(2027, 1, 5))
        );
        assert_eq!(
            interpret("end of next month", dec),
            DateInput::Resolved(ymd(2027, 1, 31))
        );
        let jan = ymd(2028, 1, 31);
        assert_eq!(
            interpret("end of next month", jan),
            DateInput::Resolved(ymd(2028, 2, 29))
        );
        assert_eq!(interpret("next month 30", jan), DateInput::Unparsed);
    }
}
