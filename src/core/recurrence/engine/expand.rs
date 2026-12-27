//! Schedule expansion (reference `expand.ts`): the slots of a rule from a
//! `dtstart`.
//!
//! - A slot is a calendar date. Periods (a day, a Monday-based week, a month,
//!   a year) count from the period containing `dtstart`; every `interval`-th
//!   is selected.
//! - Clamp, never skip: a month day past the month's end (31 in April, 29 Feb
//!   in a common year) lands on the month's last day.
//! - A `dtstart` that doesn't match the rule is not a slot; the first slot is
//!   the first match on or after it.
//! - COUNT counts slots from `dtstart` *before* exclusion (exdates and the
//!   window never lengthen the series); UNTIL is inclusive.

use std::collections::HashSet;

use chrono::{Datelike, NaiveDate};

use super::date::{
    Day, MAX_DAY, civil_from_days, days_from_civil, days_in_month, from_days, to_days, weekday_of,
};
use super::error::{ErrorCode, Result, bad};
use super::rule::{ByDay, Freq, Rule, validate_rule};

/// The window of an [`occurrences`] request. All bounds are optional.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Window {
    /// Inclusive lower bound.
    pub(crate) from: Option<NaiveDate>,
    /// Inclusive upper bound.
    pub(crate) to: Option<NaiveDate>,
    /// Exclusive lower bound (slots strictly after).
    pub(crate) after: Option<NaiveDate>,
    /// Most dates returned (after exclusions); must be ≥ 0.
    pub(crate) limit: Option<i64>,
    /// Skipped slots: removed from the result, still counted by COUNT.
    pub(crate) exdates: Vec<NaiveDate>,
}

/// Hard stop for a runaway scan; far above any legitimate request.
const MAX_PERIODS: i64 = 4_000_000;

fn clamp_day(y: i64, m: i64, d: i64) -> i64 {
    let length = days_in_month(y, m);
    if d == -1 { length } else { d.min(length) }
}

/// Day number of the n-th (1..=4) or last (-1) `weekday` (Mon = 0) of a month.
fn nth_weekday_of_month(y: i64, m: i64, weekday: i64, n: i64) -> Day {
    if n > 0 {
        let first = days_from_civil(y, m, 1);
        let delta = (weekday - weekday_of(first)).rem_euclid(7);
        return first + delta + 7 * (n - 1);
    }
    let last = days_from_civil(y, m, days_in_month(y, m));
    last - (weekday_of(last) - weekday).rem_euclid(7)
}

/// First (`set_pos` 1) or last (-1) Monday-to-Friday day of a month.
fn weekday_of_month_position(y: i64, m: i64, set_pos: i64) -> Day {
    if set_pos == 1 {
        let first = days_from_civil(y, m, 1);
        let w = weekday_of(first);
        return if w >= 5 { first + (7 - w) } else { first };
    }
    let last = days_from_civil(y, m, days_in_month(y, m));
    let w = weekday_of(last);
    if w >= 5 { last - (w - 4) } else { last }
}

fn weekday_index(entry: &ByDay) -> i64 {
    i64::from(entry.day.num_days_from_monday())
}

/// The rule with every part that defaults from `dtstart` written out (weekly
/// weekday, monthly day of month, yearly month and day): the same schedule,
/// independent of where `dtstart` moves afterwards.
pub(crate) fn explicit_rule(input: &Rule, dtstart: NaiveDate) -> Result<Rule> {
    let mut rule = validate_rule(input)?;
    to_days(dtstart)?;
    match rule.freq {
        Freq::Weekly if rule.by_day.is_empty() => {
            rule.by_day = vec![ByDay {
                n: None,
                day: dtstart.weekday(),
            }];
        }
        Freq::Monthly if rule.by_day.is_empty() && rule.by_month_day.is_none() => {
            rule.by_month_day = Some(i64::from(dtstart.day()));
        }
        Freq::Yearly => {
            rule.by_month.get_or_insert(i64::from(dtstart.month()));
            if rule.by_day.is_empty() && rule.by_month_day.is_none() {
                rule.by_month_day = Some(i64::from(dtstart.day()));
            }
        }
        _ => {}
    }
    Ok(rule)
}

/// The monthly / yearly slot inside one month.
#[derive(Debug, Clone, Copy)]
enum MonthSlot {
    /// Clamped day of month (or -1 = last).
    Day(i64),
    /// n-th / last weekday (Mon = 0).
    Nth { weekday: i64, n: i64 },
    /// First / last Monday–Friday.
    SetPos(i64),
}

impl MonthSlot {
    fn of(rule: &Rule) -> Self {
        if let Some(pos) = rule.by_set_pos {
            return Self::SetPos(pos);
        }
        match rule.by_day.first() {
            Some(entry) => Self::Nth {
                weekday: weekday_index(entry),
                n: entry.n.unwrap_or(1),
            },
            None => Self::Day(rule.by_month_day.unwrap_or(1)),
        }
    }

    fn day_in(self, y: i64, m: i64) -> Day {
        match self {
            Self::Day(d) => days_from_civil(y, m, clamp_day(y, m, d)),
            Self::Nth { weekday, n } => nth_weekday_of_month(y, m, weekday, n),
            Self::SetPos(pos) => weekday_of_month_position(y, m, pos),
        }
    }
}

/// How periods are laid out for one rule + dtstart.
enum Plan {
    Daily {
        start: Day,
        interval: i64,
    },
    Weekly {
        monday0: Day,
        interval: i64,
        weekdays: Vec<i64>,
    },
    Monthly {
        month0: i64,
        interval: i64,
        slot: MonthSlot,
    },
    Yearly {
        year0: i64,
        interval: i64,
        month: i64,
        slot: MonthSlot,
    },
}

impl Plan {
    fn new(rule: &Rule, dtstart: NaiveDate, start: Day) -> Result<Self> {
        let interval = rule.interval;
        let explicit = explicit_rule(rule, dtstart)?;
        Ok(match rule.freq {
            Freq::Daily => Self::Daily { start, interval },
            Freq::Weekly => Self::Weekly {
                monday0: start - weekday_of(start),
                interval,
                weekdays: explicit.by_day.iter().map(weekday_index).collect(),
            },
            Freq::Monthly => Self::Monthly {
                month0: i64::from(dtstart.year()) * 12 + i64::from(dtstart.month0()),
                interval,
                slot: MonthSlot::of(&explicit),
            },
            Freq::Yearly => Self::Yearly {
                year0: i64::from(dtstart.year()),
                interval,
                month: explicit.by_month.unwrap_or(1),
                slot: MonthSlot::of(&explicit),
            },
        })
    }

    /// `(year, month)` of monthly period `k`.
    fn month_of(month0: i64, interval: i64, k: i64) -> (i64, i64) {
        let index = month0 + k * interval;
        (index.div_euclid(12), index.rem_euclid(12) + 1)
    }

    /// Start of period `k`; every date of the period is ≥ it.
    fn period_start(&self, k: i64) -> Day {
        match *self {
            Self::Daily { start, interval } => start + k * interval,
            Self::Weekly {
                monday0, interval, ..
            } => monday0 + 7 * interval * k,
            Self::Monthly {
                month0, interval, ..
            } => {
                let (y, m) = Self::month_of(month0, interval, k);
                days_from_civil(y, m, 1)
            }
            Self::Yearly {
                year0, interval, ..
            } => days_from_civil(year0 + k * interval, 1, 1),
        }
    }

    /// Ascending day numbers of period `k`'s slots, before the dtstart cut.
    fn period_days(&self, k: i64) -> Vec<Day> {
        match self {
            Self::Daily { .. } => vec![self.period_start(k)],
            Self::Weekly { weekdays, .. } => {
                let base = self.period_start(k);
                weekdays.iter().map(|w| base + w).collect()
            }
            Self::Monthly {
                month0,
                interval,
                slot,
            } => {
                let (y, m) = Self::month_of(*month0, *interval, k);
                vec![slot.day_in(y, m)]
            }
            Self::Yearly {
                year0,
                interval,
                month,
                slot,
            } => vec![slot.day_in(year0 + k * interval, *month)],
        }
    }

    /// First period that can contain a day ≥ `day` (never later than the
    /// right one).
    fn period_at_or_before(&self, day: Day) -> i64 {
        let k = match *self {
            Self::Daily { start, interval } => (day - start).div_euclid(interval),
            Self::Weekly {
                monday0, interval, ..
            } => (day - weekday_of(day) - monday0)
                .div_euclid(7)
                .div_euclid(interval),
            Self::Monthly {
                month0, interval, ..
            } => {
                let (y, m, _) = civil_from_days(day);
                (y * 12 + (m - 1) - month0).div_euclid(interval)
            }
            Self::Yearly {
                year0, interval, ..
            } => (civil_from_days(day).0 - year0).div_euclid(interval),
        };
        k.max(0)
    }
}

/// The window's bounds as day numbers, checked in the reference's order.
struct Bounds {
    lower: Day,
    upper: Option<Day>,
    until: Option<Day>,
    excluded: HashSet<Day>,
}

fn bounds(rule: &Rule, start: Day, window: &Window) -> Result<Bounds> {
    let mut lower = match window.from {
        Some(from) => start.max(to_days(from)?),
        None => start,
    };
    if let Some(after) = window.after {
        lower = lower.max(to_days(after)? + 1);
    }
    let upper = window.to.map(to_days).transpose()?;
    let until = rule.until.map(to_days).transpose()?;
    let excluded = window
        .exdates
        .iter()
        .map(|d| to_days(*d))
        .collect::<Result<HashSet<Day>>>()?;
    Ok(Bounds {
        lower,
        upper,
        until,
        excluded,
    })
}

/// The slots of `rule` from `dtstart`, ascending, inside `window` and not
/// excluded. A request with no `to`, no `limit` and a rule with neither
/// COUNT nor UNTIL is unbounded and refused (`unbounded`).
pub(crate) fn occurrences(
    input: &Rule,
    dtstart: NaiveDate,
    window: &Window,
) -> Result<Vec<NaiveDate>> {
    let rule = validate_rule(input)?;
    let start = to_days(dtstart)?;
    let limit = match window.limit {
        Some(n) if n < 0 => {
            return bad(
                ErrorCode::InvalidArgument,
                "limit must be a non-negative integer",
            );
        }
        Some(0) => return Ok(Vec::new()),
        Some(n) => Some(usize::try_from(n).unwrap_or(usize::MAX)),
        None => None,
    };
    let b = bounds(&rule, start, window)?;
    if b.upper.is_none() && limit.is_none() && rule.count.is_none() && rule.until.is_none() {
        return bad(
            ErrorCode::Unbounded,
            "an open-ended rule needs a `to` bound or a `limit`",
        );
    }
    let upper = b.upper.unwrap_or(Day::MAX);
    let until = b.until.unwrap_or(Day::MAX);
    let count = rule.count.unwrap_or(i64::MAX);

    let plan = Plan::new(&rule, dtstart, start)?;
    // COUNT counts from dtstart, so it scans from the first period;
    // otherwise jump to the window.
    let mut k = if rule.count.is_none() && b.lower > start {
        plan.period_at_or_before(b.lower)
    } else {
        0
    };
    let mut out = Vec::new();
    let mut slot_index: i64 = 0;
    for guard in 0.. {
        if guard > MAX_PERIODS {
            return bad(
                ErrorCode::IterationLimit,
                "expansion scanned too many periods",
            );
        }
        let period_start = plan.period_start(k);
        if period_start > upper || period_start > MAX_DAY {
            break;
        }
        for day in plan.period_days(k) {
            if day < start {
                continue;
            }
            if day > MAX_DAY || day > until || slot_index >= count {
                return Ok(out);
            }
            slot_index += 1;
            if day > upper {
                return Ok(out);
            }
            if day < b.lower || b.excluded.contains(&day) {
                continue;
            }
            out.push(from_days(day)?);
            if limit.is_some_and(|n| out.len() >= n) {
                return Ok(out);
            }
        }
        if slot_index >= count {
            break;
        }
        k += 1;
    }
    Ok(out)
}
