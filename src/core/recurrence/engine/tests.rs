//! Engine behaviour the fixtures don't pin on their own.

use chrono::NaiveDate;

use super::*;

fn d(text: &str) -> NaiveDate {
    parse_iso(text).expect("test date")
}

fn first(rule: &str, dtstart: &str, n: i64) -> Vec<String> {
    let window = Window {
        limit: Some(n),
        ..Window::default()
    };
    occurrences(&parse_rule(rule).expect("rule"), d(dtstart), &window)
        .expect("dates")
        .into_iter()
        .map(format_iso)
        .collect()
}

#[test]
fn monthly_31st_clamps_to_month_end() {
    assert_eq!(
        first("FREQ=MONTHLY;BYMONTHDAY=31", "2026-01-31", 4),
        ["2026-01-31", "2026-02-28", "2026-03-31", "2026-04-30"]
    );
}

#[test]
fn yearly_leap_day_clamps_in_common_years() {
    assert_eq!(
        first("FREQ=YEARLY", "2028-02-29", 2),
        ["2028-02-29", "2029-02-28"]
    );
}

#[test]
fn errors_carry_the_contract_code() {
    let e = parse_rule("FREQ=HOURLY").expect_err("refused");
    assert_eq!(e.code, ErrorCode::UnsupportedFreq);
    assert_eq!(e.to_string(), "unsupportedFreq: unsupported FREQ: HOURLY");
}

#[test]
fn window_jump_matches_a_full_scan() {
    // Jumping straight to `from` must give what a scan from dtstart gives.
    let rule = parse_rule("FREQ=WEEKLY;INTERVAL=3;BYDAY=MO,FR").expect("rule");
    let from = d("2031-06-04");
    let jumped = occurrences(
        &rule,
        d("2026-01-01"),
        &Window {
            from: Some(from),
            limit: Some(6),
            ..Window::default()
        },
    )
    .expect("dates");
    let scanned: Vec<NaiveDate> = occurrences(
        &rule,
        d("2026-01-01"),
        &Window {
            to: Some(d("2032-01-01")),
            ..Window::default()
        },
    )
    .expect("dates")
    .into_iter()
    .filter(|x| *x >= from)
    .take(6)
    .collect();
    assert_eq!(jumped, scanned);
}

#[test]
fn materialise_refuses_exdates_and_existing_slots_outside_years_1_to_9999() {
    let far = NaiveDate::from_ymd_opt(10_000, 1, 1).expect("chrono date");
    let input = |exdates: Vec<NaiveDate>, existing: Vec<NaiveDate>| MaterialiseInput {
        rule: parse_rule("FREQ=DAILY").expect("rule"),
        dtstart: d("2026-10-10"),
        exdates,
        materialised_through: None,
        local_today: d("2026-10-17"),
        anchor: crate::core::recurrence::Anchor::Due,
        offset: None,
        existing_slots: existing,
        cap: None,
    };
    for case in [input(vec![far], vec![]), input(vec![], vec![far])] {
        let err = slots_to_materialise(&case).expect_err("out of range");
        assert_eq!(err.code, ErrorCode::InvalidDate);
    }
    let err = rebase(
        &parse_rule("FREQ=DAILY").expect("rule"),
        d("2026-10-10"),
        &[far],
        d("2026-10-12"),
    )
    .expect_err("out of range");
    assert_eq!(err.code, ErrorCode::InvalidDate);
}
