//! Calendar dates without time, zone or DST. Arithmetic runs on day numbers
//! (days since 1970-01-01, Howard Hinnant's days-from-civil) so a clock change
//! can never move a date; [`NaiveDate`] appears only at the edges.
//!
//! Weekdays are Monday = 0 … Sunday = 6 (RFC 5545 `WKST=MO`). Supported years:
//! 1..=9999, as the reference (`plainDate.ts`) supports.

use chrono::{Datelike, NaiveDate};

use super::error::{ErrorCode, Result, bad};

/// Days since 1970-01-01 (negative before).
pub(crate) type Day = i64;

pub(super) const MIN_YEAR: i64 = 1;
pub(super) const MAX_YEAR: i64 = 9999;
/// 0001-01-01.
pub(super) const MIN_DAY: Day = days_from_civil(MIN_YEAR, 1, 1);
/// 9999-12-31, the last supported day.
pub(super) const MAX_DAY: Day = days_from_civil(MAX_YEAR, 12, 31);

const fn is_leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

pub(super) const fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        2 if is_leap_year(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Day number of a civil date. Does not validate its arguments.
pub(super) const fn days_from_civil(y: i64, m: i64, d: i64) -> Day {
    let yy = if m <= 2 { y - 1 } else { y };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `(year, month, day)` of a day number.
pub(super) const fn civil_from_days(days: Day) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + if m <= 2 { 1 } else { 0 }, m, d)
}

/// Weekday of a day number, Monday = 0 (1970-01-01 was a Thursday).
pub(super) const fn weekday_of(days: Day) -> i64 {
    (days + 3).rem_euclid(7)
}

fn in_range(y: i64) -> bool {
    (MIN_YEAR..=MAX_YEAR).contains(&y)
}

/// Day number of `date`; refuses years outside 1..=9999.
pub(crate) fn to_days(date: NaiveDate) -> Result<Day> {
    let y = i64::from(date.year());
    if !in_range(y) {
        return bad(ErrorCode::InvalidDate, format!("date out of range: {date}"));
    }
    Ok(days_from_civil(
        y,
        i64::from(date.month()),
        i64::from(date.day()),
    ))
}

/// Date of a day number; refuses anything outside years 1..=9999.
pub(crate) fn from_days(days: Day) -> Result<NaiveDate> {
    if !(MIN_DAY..=MAX_DAY).contains(&days) {
        return bad(ErrorCode::InvalidDate, "date out of range (years 1..9999)");
    }
    let (y, m, d) = civil_from_days(days);
    civil(y, m, d)
}

/// A validated civil date.
fn civil(y: i64, m: i64, d: i64) -> Result<NaiveDate> {
    let date = i32::try_from(y)
        .ok()
        .and_then(|y| NaiveDate::from_ymd_opt(y, u32::try_from(m).ok()?, u32::try_from(d).ok()?));
    match date {
        Some(date) if in_range(y) => Ok(date),
        _ => bad(
            ErrorCode::InvalidDate,
            format!("not a calendar date: {y}-{m}-{d}"),
        ),
    }
}

/// Strict `YYYY-MM-DD` (four, two and two ASCII digits), or `None`.
pub(crate) fn try_parse_iso(text: &str) -> Option<NaiveDate> {
    let bytes = text.as_bytes();
    let shaped = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit());
    if !shaped {
        return None;
    }
    let num = |range: std::ops::Range<usize>| text[range].parse::<i64>().ok();
    civil(num(0..4)?, num(5..7)?, num(8..10)?).ok()
}

/// Strict `YYYY-MM-DD`; refuses anything else with `invalidDate`.
pub(crate) fn parse_iso(text: &str) -> Result<NaiveDate> {
    try_parse_iso(text).map_or_else(
        || {
            bad(
                ErrorCode::InvalidDate,
                format!("not an ISO date (YYYY-MM-DD): {text:?}"),
            )
        },
        Ok,
    )
}

/// `YYYY-MM-DD`.
pub(crate) fn format_iso(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

pub(crate) fn add_days(date: NaiveDate, n: i64) -> Result<NaiveDate> {
    match to_days(date)?.checked_add(n) {
        Some(days) => from_days(days),
        None => bad(ErrorCode::InvalidDate, "date out of range"),
    }
}

/// Add calendar months, clamping the day to the target month
/// (31 Jan + 1 month = 28/29 Feb).
// future: conformance-only until after-completion / rule writes run client-side.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn add_months(date: NaiveDate, n: i64) -> Result<NaiveDate> {
    to_days(date)?;
    let total = i64::from(date.year()) * 12 + i64::from(date.month0()) + n;
    let ny = total.div_euclid(12);
    let nm = total.rem_euclid(12) + 1;
    if !in_range(ny) {
        return bad(ErrorCode::InvalidDate, "date out of range");
    }
    civil(ny, nm, i64::from(date.day()).min(days_in_month(ny, nm)))
}

/// Add calendar years, clamping 29 Feb to 28 Feb in common years.
// future: conformance-only until after-completion / rule writes run client-side.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn add_years(date: NaiveDate, n: i64) -> Result<NaiveDate> {
    add_months(date, n * 12)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> NaiveDate {
        parse_iso(text).expect("test date")
    }

    #[test]
    fn day_numbers_round_trip_and_match_chrono() {
        for text in [
            "0001-01-01",
            "1969-12-31",
            "1970-01-01",
            "2028-02-29",
            "9999-12-31",
        ] {
            let date = d(text);
            let days = to_days(date).expect("in range");
            let epoch = NaiveDate::from_ymd_opt(1970, 1, 1).expect("epoch");
            assert_eq!(days, (date - epoch).num_days(), "{text}");
            assert_eq!(from_days(days).expect("in range"), date);
        }
        assert_eq!(weekday_of(0), 3, "1970-01-01 was a Thursday");
    }

    #[test]
    fn iso_parsing_is_strict() {
        for text in [
            "2026-1-01",
            "2026-02-30",
            "0000-01-01",
            "2026-01-01T00",
            "+202-01-01",
            "",
        ] {
            assert!(try_parse_iso(text).is_none(), "{text}");
        }
        assert_eq!(format_iso(d("0099-03-04")), "0099-03-04");
    }

    #[test]
    fn months_clamp_and_range_is_enforced() {
        assert_eq!(add_months(d("2026-01-31"), 1), Ok(d("2026-02-28")));
        assert_eq!(add_years(d("2028-02-29"), 1), Ok(d("2029-02-28")));
        assert_eq!(add_months(d("2026-03-31"), -1), Ok(d("2026-02-28")));
        let err = add_days(d("9999-12-31"), 1).expect_err("past 9999");
        assert_eq!(err.code, ErrorCode::InvalidDate);
        for n in [i64::MAX, i64::MIN] {
            let err = add_days(d("2026-10-17"), n).expect_err("overflow");
            assert_eq!(err.code, ErrorCode::InvalidDate, "{n}");
        }
    }
}
