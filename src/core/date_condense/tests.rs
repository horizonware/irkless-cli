//! Ported from `frontend/tests/unit/services/domain/task/dateCondenser.test.ts`
//! (day-first, en_GB, no comma).

use super::*;
use chrono::TimeZone;

fn ymd(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

/// Sat 17 Oct 2026: "this year" is 2026.
fn today() -> NaiveDate {
    ymd(2026, 10, 17)
}

#[test]
fn shows_day_and_month_within_the_current_year() {
    assert_eq!(condensed_day(ymd(2026, 7, 17), today()), "17 Jul");
    assert_eq!(condensed("2026-10-17", today()), "17 Oct");
}

#[test]
fn adds_the_year_one_year_either_side() {
    assert_eq!(condensed_day(ymd(2027, 7, 17), today()), "17 Jul 2027");
    assert_eq!(condensed_day(ymd(2025, 12, 3), today()), "3 Dec 2025");
}

#[test]
fn shows_the_year_alone_two_or_more_years_either_side() {
    assert_eq!(condensed_day(ymd(2028, 3, 1), today()), "2028");
    assert_eq!(condensed_day(ymd(2024, 8, 9), today()), "2024");
    assert_eq!(condensed_day(ymd(2031, 1, 1), today()), "2031");
    assert_eq!(condensed_day(ymd(2021, 5, 20), today()), "2021");
}

#[test]
fn counts_years_not_days_across_new_year() {
    let last_day = ymd(2026, 12, 31);
    assert_eq!(condensed_day(ymd(2027, 1, 1), last_day), "1 Jan 2027");
    assert_eq!(condensed_day(ymd(2026, 1, 1), last_day), "1 Jan");
    assert_eq!(
        condensed_day(ymd(2026, 12, 31), ymd(2027, 1, 1)),
        "31 Dec 2026"
    );
}

#[test]
fn reads_a_date_only_string_as_that_calendar_day() {
    assert_eq!(condensed("2026-01-01", ymd(2026, 1, 1)), "1 Jan");
    assert_eq!(condensed("2027-07-17", today()), "17 Jul 2027");
    assert_eq!(condensed("2028-03-04", today()), "2028");
}

#[test]
fn keeps_the_local_day_of_an_instant() {
    // 23:30 local on 17 Jul: the UTC day may already be the 18th (or still
    // the 17th) — the local day wins.
    let instant = Local
        .with_ymd_and_hms(2026, 7, 17, 23, 30, 0)
        .single()
        .unwrap()
        .to_rfc3339();
    assert_eq!(calendar_day(&instant), Some(ymd(2026, 7, 17)));
    assert_eq!(condensed(&instant, today()), "17 Jul");
}

#[test]
fn a_midnight_value_is_the_date_as_written_in_every_zone() {
    // How the server sends start / due dates: never a day early west of UTC.
    assert_eq!(
        calendar_day("2026-11-11T00:00:00+00:00"),
        Some(ymd(2026, 11, 11))
    );
    assert_eq!(
        calendar_day("2026-11-11T00:00:00Z"),
        Some(ymd(2026, 11, 11))
    );
}

#[test]
fn unreadable_text_is_shown_as_it_is() {
    assert_eq!(condensed("not a date", today()), "not a date");
    assert_eq!(compact_task_date("", today()), "");
}

#[test]
fn the_next_six_days_show_their_weekday() {
    // Today itself and a week out keep the date.
    assert_eq!(compact_task_date("2026-10-17", today()), "17 Oct");
    assert_eq!(compact_task_date("2026-10-18", today()), "Sun");
    assert_eq!(compact_task_date("2026-10-23", today()), "Fri");
    assert_eq!(compact_task_date("2026-10-24", today()), "24 Oct");
    assert_eq!(compact_task_date("2026-10-16", today()), "16 Oct");
}

#[test]
fn compact_dates_condense_the_year() {
    assert_eq!(compact_task_date("2027-07-17", today()), "17 Jul 2027");
    assert_eq!(compact_task_date("2099-12-25T00:00:00Z", today()), "2099");
}
