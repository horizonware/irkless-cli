//! One-line summary and "Next: …" preview for a [`RepeatConfig`].

use chrono::{Datelike, Duration, NaiveDate};

use super::{Anchor, End, Frequency, Mode, MonthlyPattern, RepeatConfig};
use crate::core::nl_date::{add_months, days_in_month};

const DAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// `Every 2 weeks on Mon, Thu · 5 times · 2 days early`. Weekdays list
/// Monday first. The anchor is mentioned only when it is the start date.
pub(crate) fn summary(cfg: &RepeatConfig) -> String {
    let mut out = match cfg.mode {
        Mode::AfterCompletion { interval_days } => {
            format!("Every {} after completion", plural(interval_days, "day"))
        }
        Mode::Schedule => schedule_text(cfg),
    };
    match cfg.end {
        End::Never => {}
        End::AfterCount(1) => out.push_str(" · 1 time"),
        End::AfterCount(n) => out.push_str(&format!(" · {n} times")),
        End::OnDate(d) => out.push_str(&format!(" · until {}", d.format("%-d %b %Y"))),
    }
    if cfg.offset_days > 0 {
        out.push_str(&format!(" · {} early", plural(cfg.offset_days, "day")));
    }
    if cfg.anchor == Anchor::Start {
        out.push_str(" · on the start date");
    }
    out
}

fn schedule_text(cfg: &RepeatConfig) -> String {
    let unit = match cfg.frequency {
        Frequency::Daily => "day",
        Frequency::Weekly => "week",
        Frequency::Monthly => "month",
        Frequency::Yearly => "year",
    };
    let mut out = if cfg.interval <= 1 {
        format!("Every {unit}")
    } else {
        format!("Every {} {unit}s", cfg.interval)
    };
    match cfg.frequency {
        Frequency::Weekly if !cfg.weekdays.is_empty() => {
            let mut days = cfg.weekdays.clone();
            days.sort_unstable_by_key(|d| (*d + 6) % 7);
            days.dedup();
            let names: Vec<&str> = days.iter().map(|d| day_name(*d)).collect();
            out.push_str(&format!(" on {}", names.join(", ")));
        }
        Frequency::Monthly => match cfg.monthly {
            MonthlyPattern::DayOfMonth(n) => out.push_str(&format!(" on the {}", ordinal(n))),
            MonthlyPattern::NthWeekday { week, weekday } => {
                let nth = match week {
                    -1 => "last".to_string(),
                    w => ordinal(u32::try_from(w).unwrap_or(0)),
                };
                out.push_str(&format!(" on the {nth} {}", day_name(weekday)));
            }
        },
        _ => {}
    }
    out
}

fn day_name(d: u8) -> &'static str {
    DAY_NAMES[usize::from(d % 7)]
}

fn plural(n: u32, unit: &str) -> String {
    if n == 1 {
        unit.to_string()
    } else {
        format!("{n} {unit}s")
    }
}

/// 1st, 2nd, 3rd, 4th, 11th, 21st, 22nd, 31st.
pub(crate) fn ordinal(n: u32) -> String {
    let suffix = match (n % 100, n % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// What the editor shows after "Next:".
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Preview {
    /// Up to the requested number of upcoming dates (fewer if the end cuts it
    /// short).
    Dates(Vec<NaiveDate>),
    /// After-completion rules have no calendar: `3 days after each completion`.
    AfterEachCompletion(String),
}

/// The next `n` occurrences on or after `from` (the series start, normally
/// the task's date or today). Pure date math; an `AfterCount` end caps the
/// list, `OnDate` stops it.
pub(crate) fn preview(cfg: &RepeatConfig, from: NaiveDate, n: usize) -> Preview {
    if let Mode::AfterCompletion { interval_days } = cfg.mode {
        return Preview::AfterEachCompletion(format!(
            "{} after each completion",
            plural(interval_days, "day")
        ));
    }
    let limit = match cfg.end {
        End::AfterCount(c) => n.min(c as usize),
        _ => n,
    };
    let mut out = Vec::new();
    for date in occurrences(cfg, from) {
        if out.len() >= limit || matches!(cfg.end, End::OnDate(end) if date > end) {
            break;
        }
        out.push(date);
    }
    Preview::Dates(out)
}

/// Lazy occurrences ≥ `from`, in order, bounded so a degenerate config
/// (monthly on the 31st never matching, say) can't spin forever.
fn occurrences(cfg: &RepeatConfig, from: NaiveDate) -> Box<dyn Iterator<Item = NaiveDate> + '_> {
    const PERIODS: u32 = 2000;
    let step = i64::from(cfg.interval.max(1));
    match cfg.frequency {
        Frequency::Daily => {
            Box::new((0..PERIODS).map(move |k| from + Duration::days(step * i64::from(k))))
        }
        Frequency::Weekly => {
            let week_start =
                from - Duration::days(i64::from(from.weekday().num_days_from_monday()));
            let mut days = cfg.weekdays.clone();
            days.sort_unstable_by_key(|d| (*d + 6) % 7);
            days.dedup();
            Box::new(
                (0..PERIODS)
                    .flat_map(move |k| {
                        let base = week_start + Duration::weeks(step * i64::from(k));
                        days.clone()
                            .into_iter()
                            .map(move |d| base + Duration::days(i64::from((d + 6) % 7)))
                    })
                    .filter(move |d| *d >= from),
            )
        }
        Frequency::Monthly => {
            let first = from.with_day(1).unwrap_or(from);
            let monthly = cfg.monthly;
            Box::new(
                (0..PERIODS)
                    .filter_map(move |k| add_months(first, step * i64::from(k)))
                    .filter_map(move |m| month_date(m.year(), m.month(), monthly))
                    .filter(move |d| *d >= from),
            )
        }
        Frequency::Yearly => Box::new(
            (0..PERIODS)
                .filter_map(move |k| {
                    let year = from
                        .year()
                        .checked_add(i32::try_from(step * i64::from(k)).ok()?)?;
                    NaiveDate::from_ymd_opt(year, from.month(), from.day())
                })
                .filter(move |d| *d >= from),
        ),
    }
}

/// The occurrence inside one month, or `None` when it doesn't exist
/// (RFC 5545 skips, e.g. the 31st in April).
fn month_date(year: i32, month: u32, pattern: MonthlyPattern) -> Option<NaiveDate> {
    match pattern {
        MonthlyPattern::DayOfMonth(day) => NaiveDate::from_ymd_opt(year, month, day),
        MonthlyPattern::NthWeekday { week, weekday } => {
            let target = u32::from(weekday % 7);
            if week == -1 {
                let last = NaiveDate::from_ymd_opt(year, month, days_in_month(year, month)?)?;
                let back = (last.weekday().num_days_from_sunday() + 7 - target) % 7;
                Some(last - Duration::days(i64::from(back)))
            } else {
                let first = NaiveDate::from_ymd_opt(year, month, 1)?;
                let ahead = (target + 7 - first.weekday().num_days_from_sunday()) % 7;
                let day = 1 + ahead + 7 * u32::try_from(week - 1).ok()?;
                NaiveDate::from_ymd_opt(year, month, day)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::recurrence::{ParsedRule, parse_rule};
    use crate::models::RecurrenceRule;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn weekly(days: &[u8], interval: u32) -> RepeatConfig {
        RepeatConfig {
            frequency: Frequency::Weekly,
            interval,
            weekdays: days.to_vec(),
            ..RepeatConfig::default()
        }
    }

    fn monthly(m: MonthlyPattern) -> RepeatConfig {
        RepeatConfig {
            frequency: Frequency::Monthly,
            monthly: m,
            ..RepeatConfig::default()
        }
    }

    #[test]
    fn summary_table() {
        let after = RepeatConfig {
            mode: Mode::AfterCompletion { interval_days: 3 },
            ..RepeatConfig::default()
        };
        let cases: Vec<(RepeatConfig, &str)> = vec![
            (weekly(&[4, 1], 1), "Every week on Mon, Thu"),
            (weekly(&[2], 2), "Every 2 weeks on Tue"),
            (weekly(&[0, 6], 1), "Every week on Sat, Sun"),
            (
                monthly(MonthlyPattern::NthWeekday {
                    week: -1,
                    weekday: 5,
                }),
                "Every month on the last Fri",
            ),
            (
                monthly(MonthlyPattern::NthWeekday {
                    week: 2,
                    weekday: 2,
                }),
                "Every month on the 2nd Tue",
            ),
            (
                monthly(MonthlyPattern::DayOfMonth(15)),
                "Every month on the 15th",
            ),
            (
                monthly(MonthlyPattern::DayOfMonth(22)),
                "Every month on the 22nd",
            ),
            (after, "Every 3 days after completion"),
            (
                RepeatConfig {
                    mode: Mode::AfterCompletion { interval_days: 1 },
                    ..RepeatConfig::default()
                },
                "Every day after completion",
            ),
            (
                RepeatConfig {
                    end: End::AfterCount(5),
                    ..RepeatConfig::default()
                },
                "Every day · 5 times",
            ),
            (
                RepeatConfig {
                    frequency: Frequency::Yearly,
                    end: End::OnDate(d(2026, 12, 31)),
                    ..RepeatConfig::default()
                },
                "Every year · until 31 Dec 2026",
            ),
            (
                RepeatConfig {
                    offset_days: 2,
                    anchor: Anchor::Start,
                    ..RepeatConfig::default()
                },
                "Every day · 2 days early · on the start date",
            ),
        ];
        for (cfg, want) in cases {
            assert_eq!(summary(&cfg), want);
        }
    }

    #[test]
    fn ordinals() {
        let got: Vec<String> = [1, 2, 3, 4, 11, 12, 13, 21, 22, 23, 31]
            .iter()
            .map(|n| ordinal(*n))
            .collect();
        assert_eq!(
            got,
            [
                "1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "21st", "22nd", "23rd", "31st"
            ]
        );
    }

    #[test]
    fn server_rrule_to_summary() {
        for (rrule, want) in [
            ("FREQ=WEEKLY;BYDAY=MO,TH", "Every week on Mon, Thu"),
            ("FREQ=WEEKLY;INTERVAL=2;BYDAY=TU", "Every 2 weeks on Tue"),
            ("FREQ=MONTHLY;BYDAY=-1FR", "Every month on the last Fri"),
            ("FREQ=MONTHLY;BYMONTHDAY=15", "Every month on the 15th"),
            ("FREQ=DAILY;COUNT=5", "Every day · 5 times"),
            (
                "FREQ=YEARLY;UNTIL=20261231T000000Z",
                "Every year · until 31 Dec 2026",
            ),
        ] {
            let rule = RecurrenceRule {
                repeat_mode: crate::models::RepeatMode::Schedule,
                rrule_string: rrule.into(),
                dtstart: Some("2026-10-15T00:00:00+00:00".into()),
                ..RecurrenceRule::default()
            };
            let ParsedRule::Config(cfg) = parse_rule(&rule) else {
                panic!("{rrule}");
            };
            assert_eq!(summary(&cfg), want, "{rrule}");
        }
    }

    fn dates(cfg: &RepeatConfig, from: NaiveDate, n: usize) -> Vec<NaiveDate> {
        match preview(cfg, from, n) {
            Preview::Dates(v) => v,
            Preview::AfterEachCompletion(s) => panic!("{s}"),
        }
    }

    #[test]
    fn daily_and_interval() {
        let cfg = RepeatConfig {
            interval: 3,
            ..RepeatConfig::default()
        };
        assert_eq!(
            dates(&cfg, d(2026, 10, 13), 3),
            vec![d(2026, 10, 13), d(2026, 10, 16), d(2026, 10, 19)]
        );
    }

    #[test]
    fn weekly_mon_thu_from_a_tuesday() {
        // 2026-10-13 is a Tuesday.
        assert_eq!(
            dates(&weekly(&[1, 4], 1), d(2026, 10, 13), 3),
            vec![d(2026, 10, 15), d(2026, 10, 19), d(2026, 10, 22)]
        );
    }

    #[test]
    fn biweekly_skips_the_off_weeks() {
        assert_eq!(
            dates(&weekly(&[1, 4], 2), d(2026, 10, 13), 3),
            vec![d(2026, 10, 15), d(2026, 10, 26), d(2026, 10, 29)]
        );
    }

    #[test]
    fn monthly_day_skips_short_months() {
        assert_eq!(
            dates(&monthly(MonthlyPattern::DayOfMonth(31)), d(2026, 10, 13), 3),
            vec![d(2026, 10, 31), d(2026, 12, 31), d(2027, 1, 31)]
        );
    }

    #[test]
    fn monthly_nth_and_last_weekday() {
        assert_eq!(
            dates(
                &monthly(MonthlyPattern::NthWeekday {
                    week: -1,
                    weekday: 5
                }),
                d(2026, 10, 13),
                3
            ),
            vec![d(2026, 10, 30), d(2026, 11, 27), d(2026, 12, 25)]
        );
        assert_eq!(
            dates(
                &monthly(MonthlyPattern::NthWeekday {
                    week: 2,
                    weekday: 2
                }),
                d(2026, 10, 13),
                3
            ),
            vec![d(2026, 10, 13), d(2026, 11, 10), d(2026, 12, 8)]
        );
    }

    #[test]
    fn yearly_skips_missing_leap_day() {
        let cfg = RepeatConfig {
            frequency: Frequency::Yearly,
            ..RepeatConfig::default()
        };
        assert_eq!(
            dates(&cfg, d(2028, 2, 29), 2),
            vec![d(2028, 2, 29), d(2032, 2, 29)]
        );
    }

    #[test]
    fn ends_cut_the_preview() {
        let count = RepeatConfig {
            end: End::AfterCount(2),
            ..RepeatConfig::default()
        };
        assert_eq!(dates(&count, d(2026, 10, 13), 3).len(), 2);
        let until = RepeatConfig {
            end: End::OnDate(d(2026, 10, 14)),
            ..RepeatConfig::default()
        };
        assert_eq!(
            dates(&until, d(2026, 10, 13), 3),
            vec![d(2026, 10, 13), d(2026, 10, 14)]
        );
    }

    #[test]
    fn after_completion_has_no_dates() {
        let cfg = RepeatConfig {
            mode: Mode::AfterCompletion { interval_days: 3 },
            ..RepeatConfig::default()
        };
        assert_eq!(
            preview(&cfg, d(2026, 10, 13), 3),
            Preview::AfterEachCompletion("3 days after each completion".into())
        );
    }
}
