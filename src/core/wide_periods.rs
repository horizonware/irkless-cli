//! Forecast Past / Future grouping by wide period (web `computeWidePeriodGroups`,
//! `forecastViewLogic.ts`): three months one by one, then "Rest of <year>"
//! ("Earlier in <year>" for Past), then whole years. Future runs forward from
//! the month its range opens; Past runs back from yesterday's month, newest
//! group first. Groups only exist for dates that have tasks, so empty ones
//! never show.

use chrono::{Datelike, NaiveDate};

/// How many months are listed one by one before the year buckets.
const WIDE_MONTH_COUNT: i32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WideDirection {
    Past,
    Future,
}

/// One wide-period group: `order` sorts groups into display order (ascending)
/// and is unique per group, so it doubles as the grouping key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WidePeriod {
    pub order: i64,
    pub label: String,
}

/// Months since year 0, so consecutive months differ by one.
fn month_index(day: NaiveDate) -> i64 {
    i64::from(day.year()) * 12 + i64::from(day.month0())
}

/// The group `date` falls in. `first` is any day in the first listed month:
/// the month the Future range opens, or yesterday's month for Past.
pub(crate) fn wide_period(
    date: NaiveDate,
    first: NaiveDate,
    direction: WideDirection,
) -> WidePeriod {
    let future = direction == WideDirection::Future;
    let first_idx = month_index(first);
    let step = i64::from(WIDE_MONTH_COUNT - 1);
    let edge_idx = if future {
        first_idx + step
    } else {
        first_idx - step
    };
    let edge_year = edge_idx.div_euclid(12);
    let idx = month_index(date);
    let beyond = if future {
        idx > edge_idx
    } else {
        idx < edge_idx
    };
    // Past lists newest first: negate so a later month sorts earlier. Each
    // month takes an even slot; the rest-of-year bucket takes the odd slot
    // just after the edge month.
    let sign = if future { 1 } else { -1 };

    if !beyond {
        return WidePeriod {
            order: sign * idx * 2,
            label: date.format("%B %Y").to_string(),
        };
    }
    let year = i64::from(date.year());
    if year == edge_year {
        let label = if future {
            format!("Rest of {year}")
        } else {
            format!("Earlier in {year}")
        };
        return WidePeriod {
            order: sign * edge_idx * 2 + 1,
            label,
        };
    }
    WidePeriod {
        order: sign * year * 12 * 2,
        label: year.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).expect("valid test date")
    }

    fn label(date: NaiveDate, first: NaiveDate, dir: WideDirection) -> String {
        wide_period(date, first, dir).label
    }

    #[test]
    fn future_lists_three_months_then_rest_of_year_then_years() {
        let first = d(2027, 2, 25);
        let f = WideDirection::Future;
        assert_eq!(label(d(2027, 2, 26), first, f), "February 2027");
        assert_eq!(label(d(2027, 3, 1), first, f), "March 2027");
        assert_eq!(label(d(2027, 4, 30), first, f), "April 2027");
        assert_eq!(label(d(2027, 5, 1), first, f), "Rest of 2027");
        assert_eq!(label(d(2027, 12, 31), first, f), "Rest of 2027");
        assert_eq!(label(d(2028, 1, 1), first, f), "2028");
        assert_eq!(label(d(2031, 6, 1), first, f), "2031");
    }

    #[test]
    fn future_groups_sort_forward() {
        let first = d(2027, 2, 25);
        let f = WideDirection::Future;
        let orders: Vec<i64> = [
            d(2027, 2, 26),
            d(2027, 4, 1),
            d(2027, 9, 1),
            d(2028, 1, 1),
            d(2030, 1, 1),
        ]
        .iter()
        .map(|day| wide_period(*day, first, f).order)
        .collect();
        assert!(orders.windows(2).all(|w| w[0] < w[1]), "{orders:?}");
    }

    #[test]
    fn past_runs_back_from_yesterdays_month_newest_first() {
        // Today 2026-12-26: yesterday's month is December 2026.
        let first = d(2026, 12, 25);
        let p = WideDirection::Past;
        assert_eq!(label(d(2026, 12, 1), first, p), "December 2026");
        assert_eq!(label(d(2026, 11, 3), first, p), "November 2026");
        assert_eq!(label(d(2026, 10, 3), first, p), "October 2026");
        assert_eq!(label(d(2026, 9, 30), first, p), "Earlier in 2026");
        assert_eq!(label(d(2026, 1, 1), first, p), "Earlier in 2026");
        assert_eq!(label(d(2025, 12, 31), first, p), "2025");

        let orders: Vec<i64> = [
            d(2026, 12, 1),
            d(2026, 10, 3),
            d(2026, 2, 1),
            d(2025, 6, 1),
            d(2019, 6, 1),
        ]
        .iter()
        .map(|day| wide_period(*day, first, p).order)
        .collect();
        assert!(orders.windows(2).all(|w| w[0] < w[1]), "{orders:?}");
    }

    #[test]
    fn three_months_can_cross_a_year_boundary() {
        // Future opens in November: Nov, Dec, Jan listed, then rest of the
        // edge month's year, then later years.
        let first = d(2026, 11, 10);
        let f = WideDirection::Future;
        assert_eq!(label(d(2026, 12, 5), first, f), "December 2026");
        assert_eq!(label(d(2027, 1, 5), first, f), "January 2027");
        assert_eq!(label(d(2027, 2, 5), first, f), "Rest of 2027");
        assert_eq!(label(d(2028, 2, 5), first, f), "2028");

        // Past from February: Feb, Jan, Dec listed; earlier in the edge
        // month's year (2025), then whole years.
        let first = d(2026, 2, 3);
        let p = WideDirection::Past;
        assert_eq!(label(d(2026, 1, 5), first, p), "January 2026");
        assert_eq!(label(d(2025, 12, 5), first, p), "December 2025");
        assert_eq!(label(d(2025, 11, 5), first, p), "Earlier in 2025");
        assert_eq!(label(d(2024, 11, 5), first, p), "2024");
    }
}
