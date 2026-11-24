//! [`RepeatConfig`] → the flat `PUT /api/tasks/{id}/recurrence` body.

use serde_json::{Map, Value, json};

use super::{End, Frequency, Mode, MonthlyPattern, RepeatConfig};

/// The FULL body for the config. The server updates with `isset`, so every
/// key relevant to the mode is always present: an offset clears with `0`
/// (the server can't clear it with `null`); `endDate`/`endCount` clear with
/// `null` (they are clearable). Call [`super::validate`] first.
///
/// `timezone` is the user's IANA name (e.g. `Europe/London`); the CLI has no
/// source for it, so the caller supplies it.
pub(crate) fn request_body(cfg: &RepeatConfig, timezone: &str) -> Value {
    let mut body = Map::new();
    let (mode, frequency) = match cfg.mode {
        Mode::Schedule => ("schedule", cfg.frequency),
        // Frequency is sent too so the server never keeps a stale RRULE.
        Mode::AfterCompletion { .. } => ("on_completion", Frequency::Daily),
    };
    body.insert("repeatMode".into(), json!(mode));
    body.insert("frequency".into(), json!(frequency_name(frequency)));
    match cfg.mode {
        Mode::AfterCompletion { interval_days } => {
            body.insert("interval".into(), json!(1));
            body.insert("intervalDays".into(), json!(interval_days));
        }
        Mode::Schedule => {
            body.insert("interval".into(), json!(cfg.interval));
            match cfg.frequency {
                Frequency::Weekly => {
                    body.insert("daysOfWeek".into(), json!(cfg.weekdays));
                }
                Frequency::Monthly => match cfg.monthly {
                    MonthlyPattern::DayOfMonth(day) => {
                        body.insert("dayOfMonth".into(), json!(day));
                    }
                    MonthlyPattern::NthWeekday { week, weekday } => {
                        body.insert("weekOfMonth".into(), json!(week));
                        body.insert("dayOfWeek".into(), json!(weekday));
                    }
                },
                Frequency::Daily | Frequency::Yearly => {}
            }
        }
    }
    body.insert("dateAnchor".into(), json!(cfg.anchor.wire()));
    body.insert("dateOffsetDays".into(), json!(cfg.offset_days));
    let (end_date, end_count) = match cfg.end {
        End::Never => (Value::Null, Value::Null),
        End::AfterCount(n) => (Value::Null, json!(n)),
        End::OnDate(d) => (json!(d.format("%Y-%m-%d").to_string()), Value::Null),
    };
    body.insert("endDate".into(), end_date);
    body.insert("endCount".into(), end_count);
    body.insert("timezone".into(), json!(timezone));
    Value::Object(body)
}

const fn frequency_name(f: Frequency) -> &'static str {
    match f {
        Frequency::Daily => "daily",
        Frequency::Weekly => "weekly",
        Frequency::Monthly => "monthly",
        Frequency::Yearly => "yearly",
    }
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;

    use super::*;
    use crate::core::recurrence::Anchor;
    use crate::core::recurrence::{ParsedRule, parse_rule};
    use crate::models::RecurrenceRule;

    const TZ: &str = "Europe/London";

    #[test]
    fn weekly_mon_thu() {
        let cfg = RepeatConfig {
            frequency: Frequency::Weekly,
            weekdays: vec![1, 4],
            ..RepeatConfig::default()
        };
        assert_eq!(
            request_body(&cfg, TZ),
            json!({
                "repeatMode": "schedule", "frequency": "weekly", "interval": 1,
                "daysOfWeek": [1, 4], "dateAnchor": "due_date", "dateOffsetDays": 0,
                "endDate": null, "endCount": null, "timezone": "Europe/London",
            })
        );
    }

    #[test]
    fn last_friday_of_the_month() {
        let cfg = RepeatConfig {
            frequency: Frequency::Monthly,
            monthly: MonthlyPattern::NthWeekday {
                week: -1,
                weekday: 5,
            },
            ..RepeatConfig::default()
        };
        let b = request_body(&cfg, TZ);
        assert_eq!(
            (&b["weekOfMonth"], &b["dayOfWeek"]),
            (&json!(-1), &json!(5))
        );
        assert!(b.get("dayOfMonth").is_none());
    }

    #[test]
    fn day_of_month_has_no_nth_keys() {
        let cfg = RepeatConfig {
            frequency: Frequency::Monthly,
            interval: 2,
            monthly: MonthlyPattern::DayOfMonth(15),
            ..RepeatConfig::default()
        };
        let b = request_body(&cfg, TZ);
        assert_eq!((&b["dayOfMonth"], &b["interval"]), (&json!(15), &json!(2)));
        assert!(b.get("weekOfMonth").is_none() && b.get("dayOfWeek").is_none());
    }

    #[test]
    fn after_completion_sends_interval_days_and_a_frequency() {
        let cfg = RepeatConfig {
            mode: Mode::AfterCompletion { interval_days: 3 },
            anchor: Anchor::Start,
            offset_days: 2,
            end: End::OnDate(NaiveDate::from_ymd_opt(2026, 12, 31).unwrap()),
            ..RepeatConfig::default()
        };
        assert_eq!(
            request_body(&cfg, TZ),
            json!({
                "repeatMode": "on_completion", "frequency": "daily", "interval": 1,
                "intervalDays": 3, "dateAnchor": "start_date", "dateOffsetDays": 2,
                "endDate": "2026-12-31", "endCount": null, "timezone": "Europe/London",
            })
        );
    }

    #[test]
    fn count_end_and_yearly() {
        let cfg = RepeatConfig {
            frequency: Frequency::Yearly,
            end: End::AfterCount(5),
            ..RepeatConfig::default()
        };
        let b = request_body(&cfg, TZ);
        assert_eq!(b["frequency"], "yearly");
        assert_eq!((&b["endCount"], &b["endDate"]), (&json!(5), &Value::Null));
        assert!(b.get("daysOfWeek").is_none());
    }

    /// Server-written rule → config → body keeps the shape the server wrote.
    #[test]
    fn round_trip_from_server_rrules() {
        for (rrule, expect) in [
            (
                "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,TH",
                json!({"frequency": "weekly", "interval": 2, "daysOfWeek": [1, 4]}),
            ),
            (
                "FREQ=MONTHLY;BYDAY=-1FR",
                json!({"frequency": "monthly", "weekOfMonth": -1, "dayOfWeek": 5}),
            ),
            (
                "FREQ=MONTHLY;BYMONTHDAY=15;COUNT=6",
                json!({"frequency": "monthly", "dayOfMonth": 15, "endCount": 6}),
            ),
        ] {
            let rule = RecurrenceRule {
                repeat_mode: crate::models::RepeatMode::Schedule,
                rrule_string: rrule.into(),
                dtstart: Some("2026-10-15T00:00:00+00:00".into()),
                ..RecurrenceRule::default()
            };
            let ParsedRule::Config(cfg) = parse_rule(&rule) else {
                panic!("{rrule} custom");
            };
            let body = request_body(&cfg, TZ);
            for (k, v) in expect.as_object().unwrap() {
                assert_eq!(&body[k], v, "{rrule} {k}");
            }
        }
    }
}
