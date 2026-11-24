//! Stored rule → [`RepeatConfig`]. Parses only the RRULE subset the server
//! writes (FREQ, INTERVAL, BYDAY, BYMONTHDAY, COUNT, UNTIL); everything else
//! is [`ParsedRule::Custom`].

use chrono::{Datelike, NaiveDate};

use super::{Anchor, End, Frequency, Mode, MonthlyPattern, RepeatConfig};
use crate::models::RecurrenceRule;

/// A stored rule as the editor sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ParsedRule {
    Config(RepeatConfig),
    /// Outside the subset: shown verbatim, replaceable and stoppable, never
    /// re-sent unedited. Carries the raw RRULE.
    Custom(String),
}

/// Map the wire rule to editor fields.
pub(crate) fn parse_rule(rule: &RecurrenceRule) -> ParsedRule {
    let anchor = Anchor::from_wire(rule.date_anchor.as_deref());
    let offset_days = rule
        .date_offset_days
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);

    if rule.repeat_mode == crate::models::RepeatMode::OnCompletion {
        // The stored RRULE is stale here: completionIntervalDays wins.
        let interval_days = rule
            .completion_interval_days
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n >= 1)
            .unwrap_or(1);
        return ParsedRule::Config(RepeatConfig {
            mode: Mode::AfterCompletion { interval_days },
            end: wire_end(rule).unwrap_or(End::Never),
            anchor,
            offset_days,
            ..RepeatConfig::default()
        });
    }

    let custom = || ParsedRule::Custom(rule.rrule_string.clone());
    let Some(parts) = Parts::parse(&rule.rrule_string) else {
        return custom();
    };
    let Some(mut cfg) = parts.to_config(rule.dtstart.as_deref()) else {
        return custom();
    };
    if cfg.end == End::Never {
        cfg.end = wire_end(rule).unwrap_or(End::Never);
    }
    cfg.anchor = anchor;
    cfg.offset_days = offset_days;
    ParsedRule::Config(cfg)
}

fn wire_end(rule: &RecurrenceRule) -> Option<End> {
    if let Some(n) = rule
        .count
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n >= 1)
    {
        return Some(End::AfterCount(n));
    }
    rule.until.as_deref().and_then(date_prefix).map(End::OnDate)
}

/// `2026-12-31T00:00:00+00:00`, `2026-12-31`, `20261231T000000Z`, `20261231`.
fn date_prefix(text: &str) -> Option<NaiveDate> {
    let t = text.trim();
    NaiveDate::parse_from_str(t.get(..10)?, "%Y-%m-%d")
        .ok()
        .or_else(|| NaiveDate::parse_from_str(t.get(..8)?, "%Y%m%d").ok())
}

#[derive(Default)]
struct Parts {
    freq: Option<Frequency>,
    interval: u32,
    byday: Vec<(Option<i8>, u8)>,
    bymonthday: Vec<i32>,
    count: Option<u32>,
    until: Option<NaiveDate>,
}

impl Parts {
    /// `None` = a key or value outside the subset.
    fn parse(rrule: &str) -> Option<Self> {
        let mut parts = Self {
            interval: 1,
            ..Self::default()
        };
        let body = rrule.trim().trim_start_matches("RRULE:");
        for pair in body.split(';').filter(|p| !p.is_empty()) {
            let (key, value) = pair.split_once('=')?;
            match key.to_ascii_uppercase().as_str() {
                "FREQ" => {
                    parts.freq = Some(match value.to_ascii_uppercase().as_str() {
                        "DAILY" => Frequency::Daily,
                        "WEEKLY" => Frequency::Weekly,
                        "MONTHLY" => Frequency::Monthly,
                        "YEARLY" => Frequency::Yearly,
                        _ => return None,
                    });
                }
                "INTERVAL" => parts.interval = value.parse().ok().filter(|n| *n >= 1)?,
                "BYDAY" => {
                    for item in value.split(',') {
                        parts.byday.push(parse_byday(item)?);
                    }
                }
                "BYMONTHDAY" => {
                    for item in value.split(',') {
                        parts.bymonthday.push(item.parse().ok()?);
                    }
                }
                "COUNT" => parts.count = Some(value.parse().ok().filter(|n| *n >= 1)?),
                "UNTIL" => parts.until = Some(date_prefix(value)?),
                _ => return None,
            }
        }
        if parts.count.is_some() && parts.until.is_some() {
            return None;
        }
        Some(parts)
    }

    fn to_config(&self, dtstart: Option<&str>) -> Option<RepeatConfig> {
        let frequency = self.freq?;
        let start = dtstart.and_then(date_prefix);
        let mut cfg = RepeatConfig {
            frequency,
            interval: self.interval,
            end: match (self.count, self.until) {
                (Some(n), _) => End::AfterCount(n),
                (None, Some(d)) => End::OnDate(d),
                (None, None) => End::Never,
            },
            ..RepeatConfig::default()
        };
        match frequency {
            Frequency::Daily | Frequency::Yearly => {
                if !self.byday.is_empty() || !self.bymonthday.is_empty() {
                    return None;
                }
            }
            Frequency::Weekly => {
                if !self.bymonthday.is_empty() || self.byday.iter().any(|(n, _)| n.is_some()) {
                    return None;
                }
                let mut days: Vec<u8> = self.byday.iter().map(|(_, d)| *d).collect();
                if days.is_empty() {
                    days.push(u8::try_from(start?.weekday().num_days_from_sunday()).ok()?);
                }
                days.sort_unstable();
                days.dedup();
                cfg.weekdays = days;
            }
            Frequency::Monthly => {
                cfg.monthly = match (self.byday.as_slice(), self.bymonthday.as_slice()) {
                    ([(Some(week), weekday)], []) if matches!(week, 1..=4 | -1) => {
                        MonthlyPattern::NthWeekday {
                            week: *week,
                            weekday: *weekday,
                        }
                    }
                    ([], [day]) if (1..=31).contains(day) => {
                        MonthlyPattern::DayOfMonth(u32::try_from(*day).ok()?)
                    }
                    ([], []) => MonthlyPattern::DayOfMonth(start?.day()),
                    _ => return None,
                };
            }
        }
        Some(cfg)
    }
}

/// `MO`, `-1FR`, `2TU` → (optional nth, 0=Sun..6=Sat).
fn parse_byday(item: &str) -> Option<(Option<i8>, u8)> {
    let item = item.trim().to_ascii_uppercase();
    let split = item.len().checked_sub(2)?;
    let (prefix, day) = (item.get(..split)?, item.get(split..)?);
    let weekday = match day {
        "SU" => 0,
        "MO" => 1,
        "TU" => 2,
        "WE" => 3,
        "TH" => 4,
        "FR" => 5,
        "SA" => 6,
        _ => return None,
    };
    let nth = if prefix.is_empty() {
        None
    } else {
        Some(prefix.trim_start_matches('+').parse::<i8>().ok()?)
    };
    Some((nth, weekday))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(rrule: &str) -> RecurrenceRule {
        RecurrenceRule {
            repeat_mode: crate::models::RepeatMode::Schedule,
            rrule_string: rrule.into(),
            dtstart: Some("2026-10-15T00:00:00+00:00".into()),
            date_anchor: Some("due_date".into()),
            ..RecurrenceRule::default()
        }
    }

    fn cfg(rrule: &str) -> RepeatConfig {
        match parse_rule(&rule(rrule)) {
            ParsedRule::Config(c) => c,
            ParsedRule::Custom(raw) => panic!("{rrule} parsed as custom {raw}"),
        }
    }

    fn is_custom(rrule: &str) -> bool {
        matches!(parse_rule(&rule(rrule)), ParsedRule::Custom(_))
    }

    #[test]
    fn server_written_shapes() {
        let c = cfg("FREQ=WEEKLY;BYDAY=MO,TH");
        assert_eq!((c.frequency, c.interval), (Frequency::Weekly, 1));
        assert_eq!(c.weekdays, vec![1, 4]);

        let c = cfg("FREQ=WEEKLY;INTERVAL=2;BYDAY=TU");
        assert_eq!((c.interval, c.weekdays.clone()), (2, vec![2]));

        let c = cfg("FREQ=MONTHLY;BYDAY=-1FR");
        assert_eq!(
            c.monthly,
            MonthlyPattern::NthWeekday {
                week: -1,
                weekday: 5
            }
        );

        let c = cfg("FREQ=MONTHLY;BYDAY=2TU");
        assert_eq!(
            c.monthly,
            MonthlyPattern::NthWeekday {
                week: 2,
                weekday: 2
            }
        );

        let c = cfg("FREQ=MONTHLY;BYMONTHDAY=15");
        assert_eq!(c.monthly, MonthlyPattern::DayOfMonth(15));

        let c = cfg("FREQ=DAILY;COUNT=5");
        assert_eq!(c.end, End::AfterCount(5));

        let c = cfg("FREQ=YEARLY;UNTIL=20261231T000000Z");
        assert_eq!(
            c.end,
            End::OnDate(NaiveDate::from_ymd_opt(2026, 12, 31).unwrap())
        );
    }

    #[test]
    fn weekly_without_byday_uses_the_dtstart_weekday() {
        // 2026-10-15 is a Thursday.
        assert_eq!(cfg("FREQ=WEEKLY").weekdays, vec![4]);
    }

    #[test]
    fn monthly_without_day_uses_the_dtstart_day() {
        assert_eq!(cfg("FREQ=MONTHLY").monthly, MonthlyPattern::DayOfMonth(15));
    }

    #[test]
    fn shapes_outside_the_subset_are_custom() {
        for raw in [
            "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1",
            "FREQ=MONTHLY;BYMONTHDAY=1,15",
            "FREQ=YEARLY;BYMONTH=3",
            "FREQ=HOURLY",
            "FREQ=DAILY;BYHOUR=9",
            "FREQ=WEEKLY;BYDAY=1MO",
            "FREQ=MONTHLY;BYMONTHDAY=-1",
            "FREQ=MONTHLY;BYDAY=5MO",
            "FREQ=DAILY;COUNT=3;UNTIL=20261231",
            "FREQ=DAILY;BYDAY=MO",
            "FREQ=DAILY;INTERVAL=0",
            "",
            "garbage",
        ] {
            assert!(is_custom(raw), "{raw}");
        }
        let ParsedRule::Custom(raw) = parse_rule(&rule("FREQ=HOURLY")) else {
            unreachable!("asserted custom above");
        };
        assert_eq!(raw, "FREQ=HOURLY");
    }

    #[test]
    fn on_completion_trusts_the_interval_not_the_stale_rrule() {
        let r = RecurrenceRule {
            repeat_mode: crate::models::RepeatMode::OnCompletion,
            rrule_string: "FREQ=HOURLY;BYSETPOS=9".into(),
            completion_interval_days: Some(3),
            date_anchor: Some("start_date".into()),
            date_offset_days: Some(2),
            count: Some(4),
            ..RecurrenceRule::default()
        };
        let ParsedRule::Config(c) = parse_rule(&r) else {
            panic!("custom");
        };
        assert_eq!(c.mode, Mode::AfterCompletion { interval_days: 3 });
        assert_eq!(
            (c.anchor, c.offset_days, c.end),
            (Anchor::Start, 2, End::AfterCount(4))
        );
    }

    #[test]
    fn anchor_offset_and_wire_end_come_from_the_wire_fields() {
        let mut r = rule("FREQ=DAILY");
        r.date_anchor = Some("start_date".into());
        r.date_offset_days = Some(2);
        r.until = Some("2026-12-31T00:00:00+00:00".into());
        let ParsedRule::Config(c) = parse_rule(&r) else {
            panic!("custom");
        };
        assert_eq!((c.anchor, c.offset_days), (Anchor::Start, 2));
        assert_eq!(
            c.end,
            End::OnDate(NaiveDate::from_ymd_opt(2026, 12, 31).unwrap())
        );
    }
}
