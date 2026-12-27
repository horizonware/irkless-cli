//! Calendar-month and calendar-year boundaries (Forecast calendar and
//! intervals, the Logbook date buckets). Every helper is total: day 1 of a
//! month always exists, so they step by whole days from a known date instead
//! of rebuilding dates with `from_ymd_opt(..).unwrap()`.
//!
//! Also the range of dates the app accepts: years 1 to 9999, the ones a
//! stored `YYYY-MM-DD` can hold.

use chrono::{Datelike, Days, Duration, NaiveDate};

/// Whether `day` is in years 1 to 9999.
pub(crate) fn is_storable(day: NaiveDate) -> bool {
    (1..=9999).contains(&day.year())
}

/// `day` moved by `count` days, or `None` when that leaves years 1 to 9999.
pub(crate) fn add_days(day: NaiveDate, count: i64) -> Option<NaiveDate> {
    day.checked_add_signed(Duration::try_days(count)?)
        .filter(|moved| is_storable(*moved))
}

/// Day 1 of `day`'s month.
pub(crate) fn month_start(day: NaiveDate) -> NaiveDate {
    day - Days::new(u64::from(day.day0()))
}

/// Day 1 of the month after `day`'s.
pub(crate) fn next_month_start(day: NaiveDate) -> NaiveDate {
    let first = month_start(day);
    first + Days::new(u64::from(first.num_days_in_month()))
}

/// Day 1 of the month before `day`'s.
pub(crate) fn prev_month_start(day: NaiveDate) -> NaiveDate {
    month_start(month_start(day) - Days::new(1))
}

/// Last day of `day`'s month.
pub(crate) fn month_end(day: NaiveDate) -> NaiveDate {
    next_month_start(day) - Days::new(1)
}

/// 1 January of `day`'s year.
pub(crate) fn year_start(day: NaiveDate) -> NaiveDate {
    day - Days::new(u64::from(day.ordinal0()))
}

/// 31 December of `day`'s year.
pub(crate) fn year_end(day: NaiveDate) -> NaiveDate {
    let days_in_year = if day.leap_year() { 366 } else { 365 };
    year_start(day) + Days::new(days_in_year - 1)
}

/// Week rows a Monday-first month grid needs for `day`'s month (4–6).
pub(crate) fn month_grid_weeks(day: NaiveDate) -> u32 {
    let first = month_start(day);
    let leading_blanks = first.weekday().num_days_from_monday();
    (leading_blanks + u32::from(first.num_days_in_month())).div_ceil(7)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn month_boundaries_cross_the_year_both_ways() {
        assert_eq!(month_start(d(2026, 10, 14)), d(2026, 10, 1));
        assert_eq!(next_month_start(d(2026, 12, 31)), d(2027, 1, 1));
        assert_eq!(prev_month_start(d(2026, 1, 15)), d(2025, 12, 1));
        assert_eq!(prev_month_start(d(2026, 3, 1)), d(2026, 2, 1));
    }

    #[test]
    fn month_end_knows_february_in_leap_years() {
        assert_eq!(month_end(d(2024, 2, 10)), d(2024, 2, 29));
        assert_eq!(month_end(d(2026, 2, 10)), d(2026, 2, 28));
        assert_eq!(month_end(d(2026, 12, 1)), d(2026, 12, 31));
    }

    #[test]
    fn year_bounds() {
        assert_eq!(year_start(d(2026, 10, 14)), d(2026, 1, 1));
        assert_eq!(year_end(d(2024, 3, 1)), d(2024, 12, 31));
        assert_eq!(year_end(d(2026, 1, 1)), d(2026, 12, 31));
    }

    #[test]
    fn month_grid_needs_four_to_six_weeks() {
        // Feb 2027 starts on a Monday and has 28 days: exactly 4 rows.
        assert_eq!(month_grid_weeks(d(2027, 2, 9)), 4);
        // Oct 2026 starts on a Thursday: 3 blanks + 31 days = 5 rows.
        assert_eq!(month_grid_weeks(d(2026, 10, 14)), 5);
        // Aug 2026 starts on a Saturday: 5 blanks + 31 days = 6 rows.
        assert_eq!(month_grid_weeks(d(2026, 8, 1)), 6);
    }
}
