//! Repeat in words, for the Repeat editor's first field and the task form's
//! Repeat row. Sibling of [`crate::core::nl_date`] (reuses its weekday names
//! and its date reading for `until <date>`).
//!
//! Grammar (case-insensitive; commas and `and` are separators; `every` is
//! optional where unambiguous):
//!
//! * `daily` · `weekly` · `monthly` · `yearly` (`annually`)
//! * `every [N|other] day|week|month|year[s]`
//! * `every weekday` (Mon to Fri) · `every mon, thu` · `weekly on mon and thu`
//!   · `every 2 weeks on mon and thu`
//! * `monthly on the 15th` · `monthly on the 2nd tue` · `monthly on the last fri`
//! * `every N days|weeks|months after done|completion` (weeks x7, months x30,
//!   like the web's `RecurrencePanel`)
//! * suffixes: `until <date>` and `for N times` / `N times`
//!
//! A bare `weekly` repeats on today's weekday; a bare `monthly` on today's
//! day of the month.

use chrono::{Datelike, NaiveDate};

use super::{End, Frequency, Mode, MonthlyPattern, RepeatConfig};
use crate::core::nl_date::{self, DateInput, weekday_from_name};

const HINT: &str =
    "Try: daily · every 2 weeks on mon, thu · monthly on the last fri · every 3 days after done";
const HINT_END_DATE: &str = "Couldn't read that end date, try: until 31 dec";
const HINT_ONE_END: &str = "Use one ending: until <date> or N times";
const HINT_COUNT: &str = "Times must be a number of at least 1";
const HINT_MONTH: &str = "Monthly takes a day (the 15th) or a weekday (the 2nd tue, the last fri)";
const HINT_ON: &str = "Only weekly and monthly rules take 'on ...'";
const HINT_WEEKDAYS: &str = "Weekly takes weekdays, like: weekly on mon and thu";

/// Parse `text` into editor fields, or a hint (never saved). `today` seeds
/// the date reading and the bare `weekly` / `monthly` defaults.
pub(crate) fn parse(text: &str, today: NaiveDate) -> Result<RepeatConfig, &'static str> {
    let lower = text.trim().to_lowercase();
    if lower.is_empty() {
        return Err(HINT);
    }
    let (body, until) = match lower.split_once(" until ") {
        Some((body, date)) => (body.to_string(), Some(date.trim().to_string())),
        None => (lower, None),
    };
    let normalised = body.replace(',', " ");
    let mut tokens: Vec<&str> = normalised.split_whitespace().collect();

    let mut end = None;
    if let Some(count) = strip_times(&mut tokens)? {
        end = Some(End::AfterCount(count));
    }
    if let Some(date_text) = until {
        if end.is_some() {
            return Err(HINT_ONE_END);
        }
        match nl_date::interpret(&date_text, today) {
            DateInput::Resolved(d) => end = Some(End::OnDate(d)),
            DateInput::Empty | DateInput::Unparsed => return Err(HINT_END_DATE),
        }
    }

    let mut cfg = parse_body(&tokens, today)?;
    if let Some(end) = end {
        cfg.end = end;
    }
    Ok(cfg)
}

/// Remove a trailing `for N times` / `N times` / `N time`.
fn strip_times(tokens: &mut Vec<&str>) -> Result<Option<u32>, &'static str> {
    let n = tokens.len();
    if n >= 2 && matches!(tokens[n - 1], "times" | "time") {
        let count: u32 = tokens[n - 2].parse().map_err(|_| HINT_COUNT)?;
        if count < 1 {
            return Err(HINT_COUNT);
        }
        tokens.truncate(n - 2);
        if tokens.last() == Some(&"for") {
            tokens.pop();
        }
        return Ok(Some(count));
    }
    Ok(None)
}

fn parse_body(tokens: &[&str], today: NaiveDate) -> Result<RepeatConfig, &'static str> {
    if let Some(at) = tokens.iter().position(|t| *t == "after") {
        return after_completion(&tokens[..at], &tokens[at + 1..]);
    }
    let rest = tokens.strip_prefix(&["every"]).unwrap_or(tokens);
    if rest.is_empty() {
        return Err(HINT);
    }

    // Weekday-only forms: `every weekday`, `every mon thu`, `mon, thu`.
    if let Some(days) = weekday_list(rest) {
        return Ok(weekly_cfg(1, days));
    }

    let (interval, rest) = leading_interval(rest)?;
    let (frequency, adverb, rest) = take_unit(rest).ok_or(HINT)?;
    if adverb && interval.is_some() {
        return Err(HINT);
    }
    let interval = interval.unwrap_or(1);
    let rest = rest.strip_prefix(&["on"]).unwrap_or(rest);
    let rest = rest.strip_prefix(&["the"]).unwrap_or(rest);

    let mut cfg = RepeatConfig {
        frequency,
        interval,
        ..RepeatConfig::default()
    };
    match frequency {
        Frequency::Weekly => {
            cfg.weekdays = if rest.is_empty() {
                vec![weekday_number(today)]
            } else {
                weekday_list(rest).ok_or(HINT_WEEKDAYS)?
            };
        }
        Frequency::Monthly => {
            cfg.monthly = if rest.is_empty() {
                MonthlyPattern::DayOfMonth(today.day())
            } else {
                month_pattern(rest).ok_or(HINT_MONTH)?
            };
        }
        Frequency::Daily | Frequency::Yearly => {
            if !rest.is_empty() {
                return Err(HINT_ON);
            }
        }
    }
    Ok(cfg)
}

/// `[every] N days|weeks|months after done|completion`.
fn after_completion(left: &[&str], right: &[&str]) -> Result<RepeatConfig, &'static str> {
    const FILLER: [&str; 9] = ["each", "the", "a", "it", "i", "my", "task", "is", "being"];
    const DONE: [&str; 5] = ["done", "completion", "completing", "completed", "complete"];
    if !right.iter().any(|t| DONE.contains(t))
        || !right.iter().all(|t| FILLER.contains(t) || DONE.contains(t))
    {
        return Err(HINT);
    }
    let left = left.strip_prefix(&["every"]).unwrap_or(left);
    let (n, left) = leading_interval(left)?;
    let (unit, rest) = left.split_first().ok_or(HINT)?;
    if !rest.is_empty() {
        return Err(HINT);
    }
    let per_unit = match *unit {
        "day" | "days" => 1,
        "week" | "weeks" => 7,
        "month" | "months" => 30,
        _ => return Err(HINT),
    };
    let interval_days = n
        .unwrap_or(1)
        .checked_mul(per_unit)
        .ok_or("That's too many days")?;
    Ok(RepeatConfig {
        mode: Mode::AfterCompletion { interval_days },
        ..RepeatConfig::default()
    })
}

/// `N` (≥1) or `other` (= 2) at the front.
fn leading_interval<'a>(
    tokens: &'a [&'a str],
) -> Result<(Option<u32>, &'a [&'a str]), &'static str> {
    match tokens.split_first() {
        Some((&"other", rest)) => Ok((Some(2), rest)),
        Some((first, rest)) if first.chars().all(|c| c.is_ascii_digit()) => {
            let n: u32 = first.parse().map_err(|_| "That number is too big")?;
            if n < 1 {
                return Err("Every N needs N of at least 1");
            }
            Ok((Some(n), rest))
        }
        _ => Ok((None, tokens)),
    }
}

/// Unit word → (frequency, is it an adverb like `daily`, remaining tokens).
fn take_unit<'a>(tokens: &'a [&'a str]) -> Option<(Frequency, bool, &'a [&'a str])> {
    let (first, rest) = tokens.split_first()?;
    let (frequency, adverb) = match *first {
        "day" | "days" => (Frequency::Daily, false),
        "week" | "weeks" => (Frequency::Weekly, false),
        "month" | "months" => (Frequency::Monthly, false),
        "year" | "years" => (Frequency::Yearly, false),
        "daily" => (Frequency::Daily, true),
        "weekly" => (Frequency::Weekly, true),
        "monthly" => (Frequency::Monthly, true),
        "yearly" | "annually" => (Frequency::Yearly, true),
        _ => return None,
    };
    Some((frequency, adverb, rest))
}

/// Weekday names (and `weekday(s)` = Mon to Fri) → sorted unique 0=Sun..6=Sat.
/// `None` unless every token is one.
fn weekday_list(tokens: &[&str]) -> Option<Vec<u8>> {
    let mut days = Vec::new();
    for token in tokens.iter().filter(|t| **t != "and") {
        if matches!(*token, "weekday" | "weekdays") {
            days.extend(1..=5);
        } else {
            let wd = weekday_from_name(token)?;
            days.push(u8::try_from(wd.num_days_from_sunday()).ok()?);
        }
    }
    days.sort_unstable();
    days.dedup();
    (!days.is_empty()).then_some(days)
}

fn weekly_cfg(interval: u32, weekdays: Vec<u8>) -> RepeatConfig {
    RepeatConfig {
        frequency: Frequency::Weekly,
        interval,
        weekdays,
        ..RepeatConfig::default()
    }
}

fn weekday_number(date: NaiveDate) -> u8 {
    u8::try_from(date.weekday().num_days_from_sunday()).unwrap_or(0)
}

/// `15th` / `15` · `2nd tue` · `last fri` (after an optional `the`).
fn month_pattern(tokens: &[&str]) -> Option<MonthlyPattern> {
    match tokens {
        [day] => {
            let n: u32 = day
                .trim_end_matches(|c: char| c.is_ascii_alphabetic())
                .parse()
                .ok()?;
            let suffix = &day[day.len()
                - (day.len()
                    - day
                        .trim_end_matches(|c: char| c.is_ascii_alphabetic())
                        .len())..];
            ((1..=31).contains(&n) && matches!(suffix, "" | "st" | "nd" | "rd" | "th"))
                .then_some(MonthlyPattern::DayOfMonth(n))
        }
        [nth, name] => {
            let week = match *nth {
                "last" => -1,
                "first" | "1st" => 1,
                "second" | "2nd" => 2,
                "third" | "3rd" => 3,
                "fourth" | "4th" => 4,
                _ => return None,
            };
            let wd = weekday_from_name(name)?;
            Some(MonthlyPattern::NthWeekday {
                week,
                weekday: u8::try_from(wd.num_days_from_sunday()).ok()?,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::recurrence::{request_body, summary};

    /// A Tuesday.
    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 10, 13).unwrap()
    }

    fn ok(text: &str) -> RepeatConfig {
        parse(text, today()).unwrap_or_else(|hint| panic!("{text:?} -> {hint}"))
    }

    fn sum(text: &str) -> String {
        summary(&ok(text))
    }

    #[test]
    fn plain_frequencies() {
        for (text, want) in [
            ("daily", "Every day"),
            ("Daily", "Every day"),
            ("weekly", "Every week on Tue"),
            ("monthly", "Every month on the 13th"),
            ("yearly", "Every year"),
            ("annually", "Every year"),
            ("every day", "Every day"),
            ("every week", "Every week on Tue"),
            ("every month", "Every month on the 13th"),
            ("every year", "Every year"),
            ("every 3 days", "Every 3 days"),
            ("every 2 weeks", "Every 2 weeks on Tue"),
            ("every 6 months", "Every 6 months on the 13th"),
            ("every 2 years", "Every 2 years"),
            ("every other week", "Every 2 weeks on Tue"),
            ("  EVERY  2  Weeks ", "Every 2 weeks on Tue"),
        ] {
            assert_eq!(sum(text), want, "{text}");
        }
    }

    #[test]
    fn weekdays() {
        for (text, want) in [
            ("every weekday", "Every week on Mon, Tue, Wed, Thu, Fri"),
            ("weekdays", "Every week on Mon, Tue, Wed, Thu, Fri"),
            ("every mon, thu", "Every week on Mon, Thu"),
            ("every monday and thursday", "Every week on Mon, Thu"),
            ("weekly on mon and thu", "Every week on Mon, Thu"),
            ("every week on thu, mon", "Every week on Mon, Thu"),
            ("every 2 weeks on mon and thu", "Every 2 weeks on Mon, Thu"),
            ("every 2 weeks on tuesday", "Every 2 weeks on Tue"),
            ("mon, thu", "Every week on Mon, Thu"),
            ("every sun", "Every week on Sun"),
        ] {
            assert_eq!(sum(text), want, "{text}");
        }
        assert_eq!(ok("every weekday").weekdays, vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn monthly_patterns() {
        for (text, want) in [
            ("monthly on the 15th", MonthlyPattern::DayOfMonth(15)),
            ("monthly on 15", MonthlyPattern::DayOfMonth(15)),
            ("every month on the 1st", MonthlyPattern::DayOfMonth(1)),
            (
                "monthly on the 2nd tue",
                MonthlyPattern::NthWeekday {
                    week: 2,
                    weekday: 2,
                },
            ),
            (
                "monthly on the second tuesday",
                MonthlyPattern::NthWeekday {
                    week: 2,
                    weekday: 2,
                },
            ),
            (
                "monthly on the last fri",
                MonthlyPattern::NthWeekday {
                    week: -1,
                    weekday: 5,
                },
            ),
            (
                "every 2 months on the first mon",
                MonthlyPattern::NthWeekday {
                    week: 1,
                    weekday: 1,
                },
            ),
        ] {
            let cfg = ok(text);
            assert_eq!(cfg.frequency, Frequency::Monthly, "{text}");
            assert_eq!(cfg.monthly, want, "{text}");
        }
        assert_eq!(ok("every 2 months on the first mon").interval, 2);
    }

    #[test]
    fn after_completion() {
        for (text, days) in [
            ("every 3 days after done", 3),
            ("3 days after completion", 3),
            ("every 3 days after completion", 3),
            ("2 weeks after done", 14),
            ("every week after completing", 7),
            ("1 month after done", 30),
            ("every 2 months after completion", 60),
            ("every day after each completion", 1),
        ] {
            assert_eq!(
                ok(text).mode,
                Mode::AfterCompletion {
                    interval_days: days
                },
                "{text}"
            );
        }
    }

    #[test]
    fn a_yearless_until_date_already_past_means_next_year() {
        let jan = NaiveDate::from_ymd_opt(2027, 1, 5).unwrap();
        let cfg = parse("daily until 31 dec", jan).unwrap();
        assert_eq!(
            cfg.end,
            End::OnDate(NaiveDate::from_ymd_opt(2027, 12, 31).unwrap())
        );
    }

    #[test]
    fn endings() {
        let cfg = ok("3 days after done until 31 dec");
        assert_eq!(cfg.mode, Mode::AfterCompletion { interval_days: 3 });
        assert_eq!(
            cfg.end,
            End::OnDate(NaiveDate::from_ymd_opt(2026, 12, 31).unwrap())
        );
        assert_eq!(ok("daily for 5 times").end, End::AfterCount(5));
        assert_eq!(ok("daily 5 times").end, End::AfterCount(5));
        assert_eq!(ok("weekly on mon for 1 time").end, End::AfterCount(1));
        assert_eq!(
            ok("every 2 weeks on mon and thu until 2027-01-31").end,
            End::OnDate(NaiveDate::from_ymd_opt(2027, 1, 31).unwrap())
        );
        assert_eq!(sum("daily for 5 times"), "Every day · 5 times");
    }

    /// Spec scenarios end to end, down to the request body.
    #[test]
    fn spec_scenarios_reach_the_wire() {
        let body = request_body(&ok("every 2 weeks on mon and thu"), "Europe/London");
        assert_eq!(body["frequency"], "weekly");
        assert_eq!(body["interval"], 2);
        assert_eq!(body["daysOfWeek"], serde_json::json!([1, 4]));

        let body = request_body(&ok("monthly on the last fri"), "Europe/London");
        assert_eq!(body["frequency"], "monthly");
        assert_eq!(body["weekOfMonth"], -1);
        assert_eq!(body["dayOfWeek"], 5);

        let body = request_body(&ok("3 days after done until 31 dec"), "Europe/London");
        assert_eq!(body["repeatMode"], "on_completion");
        assert_eq!(body["intervalDays"], 3);
        assert_eq!(body["endDate"], "2026-12-31");
    }

    #[test]
    fn refusals_carry_a_hint() {
        for text in [
            "whenever I feel like it",
            "",
            "   ",
            "every",
            "every 0 days",
            "every 2 daily",
            "every 3 fortnights",
            "daily on mon",
            "weekly on the 15th",
            "monthly on the 32nd",
            "monthly on the 5th tue",
            "monthly on foo",
            "every 3 days after lunch",
            "3 years after done",
            "daily for 0 times",
            "daily for x times",
            "daily until whenever",
            "daily for 5 times until 31 dec",
            "every 99999999999 days",
            "every 2 weekdays",
        ] {
            let err = parse(text, today());
            assert!(err.is_err(), "{text:?} parsed as {err:?}");
            assert!(!err.unwrap_err().is_empty());
        }
        assert!(
            parse("whenever I feel like it", today())
                .unwrap_err()
                .starts_with("Try:")
        );
    }
}
