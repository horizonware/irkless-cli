//! Calendar periods: the one definition of "this week", "this month" and the
//! like for the Logbook (filters, counts and headings) and the Trash bands
//! (spec `cli-calendar-periods`; web `calendar-periods.ts`,
//! `logbook-date-filter.ts`, `logbook-buckets.ts`).
//!
//! - A week starts on the first day of the week, Monday by default
//!   ([`DEFAULT_WEEK_START`]); every week helper takes it as a parameter.
//! - Days are local calendar days (`NaiveDate`), so a range `[start, end)` of
//!   whole days is half-open by construction: the 1st belongs to its own month
//!   only, and no DST shift can move an edge.
//! - A week can straddle the 1st (or 1 January). How each list resolves that:
//!   - CUMULATIVE filters (Logbook sidebar, Trash bands): each wider period
//!     reaches back to cover the narrower one, so This month starts on the
//!     week's first day when the week began last month, and Year so far
//!     likewise, so the counts always nest ([`cumulative_starts`]).
//!   - EXCLUSIVE headings (Logbook list): one bucket per row, first match wins;
//!     the week claims its days first and the month keeps the rest, headed
//!     "Earlier in <month>" ([`logbook_bucket`]).
//!
//! Pure: callers pass `today` in the zone whose calendar applies.

use chrono::{DateTime, Days, NaiveDate, TimeZone, Weekday};

use super::month::{month_start, next_month_start, prev_month_start, year_start};
use super::view_prefs::LogbookDateFilter;

/// The first day of the week when none is configured (web default; the CLI
/// has no week-start preference yet).
pub(crate) const DEFAULT_WEEK_START: Weekday = Weekday::Mon;

/// A half-open range of days, `[start, end)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Period {
    pub(crate) start: NaiveDate,
    pub(crate) end: NaiveDate,
}

impl Period {
    pub(crate) fn contains(self, day: NaiveDate) -> bool {
        day >= self.start && day < self.end
    }
}

/// The calendar day in `tz` on which a completion stamp falls: the instant's
/// local day, as on the web (an 18:00 completion in Los Angeles, stored as
/// 01:00Z the next day, is still that day). A bare `YYYY-MM-DD` is that day.
pub(crate) fn completion_day<Tz: TimeZone>(value: &str, tz: &Tz) -> Option<NaiveDate> {
    let value = value.trim();
    DateTime::parse_from_rfc3339(value)
        .or_else(|_| DateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f%z"))
        .map(|at| at.with_timezone(tz).date_naive())
        .ok()
        .or_else(|| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
        .filter(|day| crate::core::month::is_storable(*day))
}

/// The first day of the week holding `day`.
pub(crate) fn week_start(day: NaiveDate, first: Weekday) -> NaiveDate {
    use chrono::Datelike;
    // Both are 0..=6, so 7 + a - b never underflows.
    let back = (7 + day.weekday().num_days_from_monday() - first.num_days_from_monday()) % 7;
    day - Days::new(u64::from(back))
}

/// The calendar month holding `day`, the 1st to the next 1st.
pub(crate) fn calendar_month(day: NaiveDate) -> Period {
    Period {
        start: month_start(day),
        end: next_month_start(day),
    }
}

/// The calendar month before the one holding `today`.
pub(crate) fn previous_month(today: NaiveDate) -> Period {
    Period {
        start: prev_month_start(today),
        end: month_start(today),
    }
}

/// The calendar year before the one holding `today`.
pub(crate) fn previous_year(today: NaiveDate) -> Period {
    let this_year = year_start(today);
    Period {
        start: year_start(this_year - Days::new(1)),
        end: this_year,
    }
}

/// Where each cumulative looking-back period starts:
/// `today ≥ week ≥ month ≥ year` always holds. On Fri 2 Oct 2026 a Monday
/// week began Mon 28 Sep, so `month` starts on 28 Sep too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CumulativeStarts {
    pub(crate) today: NaiveDate,
    pub(crate) week: NaiveDate,
    pub(crate) month: NaiveDate,
    pub(crate) year: NaiveDate,
}

pub(crate) fn cumulative_starts(today: NaiveDate, first: Weekday) -> CumulativeStarts {
    let week = week_start(today, first);
    let month = month_start(today).min(week);
    let year = year_start(today).min(month);
    CumulativeStarts {
        today,
        week,
        month,
        year,
    }
}

/// The Logbook sidebar's date filters: one rule for the sidebar counts, the
/// list they narrow and the manifest's "outside range" marks. This week ⊆
/// This month ⊆ Year so far are cumulative; Last month and Last year are
/// their calendar periods; Older is everything before last year.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LogbookRanges {
    pub(crate) starts: CumulativeStarts,
    pub(crate) last_month: Period,
    pub(crate) last_year: Period,
}

impl LogbookRanges {
    pub(crate) fn new(today: NaiveDate, first: Weekday) -> Self {
        Self {
            starts: cumulative_starts(today, first),
            last_month: previous_month(today),
            last_year: previous_year(today),
        }
    }

    /// Does a completion on `day` fall inside `filter`?
    pub(crate) fn matches(&self, filter: &LogbookDateFilter, day: NaiveDate) -> bool {
        match filter {
            LogbookDateFilter::ThisWeek => day >= self.starts.week,
            LogbookDateFilter::ThisMonth => day >= self.starts.month,
            LogbookDateFilter::LastMonth => self.last_month.contains(day),
            LogbookDateFilter::YearSoFar => day >= self.starts.year,
            LogbookDateFilter::LastYear => self.last_year.contains(day),
            LogbookDateFilter::Older => day < self.last_year.start,
            LogbookDateFilter::All => true,
        }
    }

    /// The earliest day `filter` reaches back to, or `None` when it is
    /// unbounded (Older, All).
    pub(crate) fn earliest(&self, filter: &LogbookDateFilter) -> Option<NaiveDate> {
        match filter {
            LogbookDateFilter::ThisWeek => Some(self.starts.week),
            LogbookDateFilter::ThisMonth => Some(self.starts.month),
            LogbookDateFilter::LastMonth => Some(self.last_month.start),
            LogbookDateFilter::YearSoFar => Some(self.starts.year),
            LogbookDateFilter::LastYear => Some(self.last_year.start),
            LogbookDateFilter::Older | LogbookDateFilter::All => None,
        }
    }
}

/// A Logbook list heading. Exclusive, in list order: each completion sits
/// under exactly one. Not the sidebar filters: `Older` here is everything
/// before last month, where the Older filter is everything before last year.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogbookBucket {
    Today,
    Yesterday,
    ThisWeek,
    /// The days of this month before this week's first day.
    EarlierInMonth,
    LastMonth,
    BeforeLastMonth,
}

impl LogbookBucket {
    /// List order, most recent first.
    pub(crate) const ORDER: [Self; 6] = [
        Self::Today,
        Self::Yesterday,
        Self::ThisWeek,
        Self::EarlierInMonth,
        Self::LastMonth,
        Self::BeforeLastMonth,
    ];

    /// The heading text; "Earlier in <month>" names `today`'s month.
    pub(crate) fn heading(self, today: NaiveDate) -> String {
        match self {
            Self::Today => "Today".to_string(),
            Self::Yesterday => "Yesterday".to_string(),
            Self::ThisWeek => "This Week".to_string(),
            Self::EarlierInMonth => format!("Earlier in {}", today.format("%B")),
            Self::LastMonth => "Last Month".to_string(),
            Self::BeforeLastMonth => "Older".to_string(),
        }
    }
}

/// Which heading a completion on `day` sits under, seen from `today`. First
/// match wins: Today, Yesterday, the rest of this week (a day after today,
/// from clock skew, lands here too), the rest of this month, last month,
/// older.
pub(crate) fn logbook_bucket(day: NaiveDate, today: NaiveDate, first: Weekday) -> LogbookBucket {
    if day == today {
        LogbookBucket::Today
    } else if today.pred_opt() == Some(day) {
        LogbookBucket::Yesterday
    } else if day >= week_start(today, first) {
        LogbookBucket::ThisWeek
    } else if calendar_month(today).contains(day) {
        LogbookBucket::EarlierInMonth
    } else if previous_month(today).contains(day) {
        LogbookBucket::LastMonth
    } else {
        LogbookBucket::BeforeLastMonth
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use LogbookBucket as B;
    use LogbookDateFilter as F;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    const FILTERS: [F; 6] = [
        F::ThisWeek,
        F::ThisMonth,
        F::LastMonth,
        F::YearSoFar,
        F::LastYear,
        F::Older,
    ];

    /// The filters a completion on `day` counts under, Monday weeks.
    fn filters_of(day: NaiveDate, today: NaiveDate) -> Vec<F> {
        let ranges = LogbookRanges::new(today, DEFAULT_WEEK_START);
        FILTERS
            .into_iter()
            .filter(|f| ranges.matches(f, day))
            .collect()
    }

    // ── completion day ───────────────────────────────────────────────────

    #[test]
    fn completion_day_is_the_local_day_of_the_instant() {
        use chrono::FixedOffset;
        let la = FixedOffset::west_opt(7 * 3600).unwrap();
        let berlin = FixedOffset::east_opt(2 * 3600).unwrap();
        // 18:00 on 1 Oct in Los Angeles is stored as 01:00Z on 2 Oct.
        assert_eq!(
            completion_day("2026-10-02T01:00:00Z", &la),
            Some(d(2026, 10, 1))
        );
        assert_eq!(
            completion_day("2026-10-02T01:00:00Z", &chrono::Utc),
            Some(d(2026, 10, 2))
        );
        // 00:30 on 1 Oct in Berlin is 22:30Z on 30 Sep.
        assert_eq!(
            completion_day("2026-09-30T22:30:00+00:00", &berlin),
            Some(d(2026, 10, 1))
        );
        assert_eq!(
            completion_day("2026-09-30T22:30:00.123Z", &berlin),
            Some(d(2026, 10, 1))
        );
        assert_eq!(
            completion_day("2026-09-30T22:30:00+0000", &berlin),
            Some(d(2026, 10, 1))
        );
        // A bare date is that day, in any zone.
        assert_eq!(completion_day("2026-09-30", &la), Some(d(2026, 9, 30)));
        assert_eq!(completion_day("not a date", &la), None);
        assert_eq!(completion_day("+262142-12-31", &la), None, "past 9999");
    }

    // ── cumulative starts (web calendarPeriods.test.ts) ──────────────────

    #[test]
    fn a_week_that_began_last_month_pulls_the_month_back() {
        // Fri 2 Oct 2026: the week began Mon 28 Sep.
        let s = cumulative_starts(d(2026, 10, 2), Weekday::Mon);
        assert_eq!(s.week, d(2026, 9, 28));
        assert_eq!(s.month, d(2026, 9, 28));
        assert_eq!(s.year, d(2026, 1, 1));
    }

    #[test]
    fn mid_month_uses_plain_calendar_edges() {
        let s = cumulative_starts(d(2026, 10, 15), Weekday::Mon);
        assert_eq!(s.week, d(2026, 10, 12));
        assert_eq!(s.month, d(2026, 10, 1));
    }

    #[test]
    fn new_year_inside_a_week_pulls_month_and_year_back() {
        // Fri 1 Jan 2027: the week began Mon 28 Dec 2026.
        let s = cumulative_starts(d(2027, 1, 1), Weekday::Mon);
        assert_eq!(s.week, d(2026, 12, 28));
        assert_eq!(s.month, d(2026, 12, 28));
        assert_eq!(s.year, d(2026, 12, 28));
    }

    #[test]
    fn first_day_of_the_week_and_of_the_month() {
        // Mon 1 Feb 2027 opens both its week and its month.
        let s = cumulative_starts(d(2027, 2, 1), Weekday::Mon);
        assert_eq!(
            (s.today, s.week, s.month),
            (d(2027, 2, 1), d(2027, 2, 1), d(2027, 2, 1))
        );
        assert_eq!(s.year, d(2027, 1, 1));
        // Mon 12 Oct 2026: first day of the week, mid-month.
        let s = cumulative_starts(d(2026, 10, 12), Weekday::Mon);
        assert_eq!((s.week, s.month), (d(2026, 10, 12), d(2026, 10, 1)));
        // Thu 1 Oct 2026: first of the month, mid-week.
        let s = cumulative_starts(d(2026, 10, 1), Weekday::Mon);
        assert_eq!((s.week, s.month), (d(2026, 9, 28), d(2026, 9, 28)));
    }

    #[test]
    fn starts_always_nest_over_two_years() {
        let mut day = d(2026, 1, 1);
        while day < d(2028, 1, 1) {
            for first in [Weekday::Mon, Weekday::Sun] {
                let s = cumulative_starts(day, first);
                assert!(
                    s.today >= s.week && s.week >= s.month && s.month >= s.year,
                    "{day}"
                );
                assert!(s.today - s.week < chrono::Duration::days(7), "{day}");
            }
            day = day.succ_opt().unwrap();
        }
    }

    #[test]
    fn week_start_takes_the_first_day_as_a_parameter() {
        // Wed 14 Oct 2026: a Sunday week began Sun 11 Oct, a Monday week Mon 12 Oct.
        assert_eq!(week_start(d(2026, 10, 14), Weekday::Sun), d(2026, 10, 11));
        assert_eq!(week_start(d(2026, 10, 14), Weekday::Mon), d(2026, 10, 12));
        // Sun 4 Oct 2026 opens its own Sunday week; a Monday week began 28 Sep.
        assert_eq!(week_start(d(2026, 10, 4), Weekday::Sun), d(2026, 10, 4));
        assert_eq!(week_start(d(2026, 10, 4), Weekday::Mon), d(2026, 9, 28));
        // Thu 1 Oct 2026, Sunday week: This month reaches back to Sun 27 Sep.
        assert_eq!(
            cumulative_starts(d(2026, 10, 1), Weekday::Sun).month,
            d(2026, 9, 27)
        );
    }

    #[test]
    fn periods_are_half_open() {
        let today = d(2026, 10, 2);
        assert!(calendar_month(today).contains(d(2026, 10, 1)));
        assert!(!previous_month(today).contains(d(2026, 10, 1)));
        assert!(previous_month(today).contains(d(2026, 9, 30)));
        assert_eq!(
            previous_year(today),
            Period {
                start: d(2025, 1, 1),
                end: d(2026, 1, 1)
            }
        );
    }

    #[test]
    fn january_reaches_back_into_last_year() {
        let today = d(2027, 1, 15);
        assert_eq!(
            previous_month(today),
            Period {
                start: d(2026, 12, 1),
                end: d(2027, 1, 1)
            }
        );
        assert_eq!(previous_year(today).start, d(2026, 1, 1));
        assert_eq!(
            filters_of(d(2026, 12, 31), today),
            [F::LastMonth, F::LastYear]
        );
    }

    #[test]
    fn leap_day_is_an_ordinary_day() {
        // Thu 29 Feb 2024: the week began Mon 26 Feb.
        let today = d(2024, 2, 29);
        let s = cumulative_starts(today, Weekday::Mon);
        assert_eq!((s.week, s.month), (d(2024, 2, 26), d(2024, 2, 1)));
        // Seen from Fri 1 Mar 2024 (week began Mon 26 Feb), the leap day is
        // This week, This month (pulled back) and Last month.
        assert_eq!(
            filters_of(d(2024, 2, 29), d(2024, 3, 1)),
            [F::ThisWeek, F::ThisMonth, F::LastMonth, F::YearSoFar]
        );
        assert_eq!(
            previous_month(d(2024, 3, 10)),
            Period {
                start: d(2024, 2, 1),
                end: d(2024, 3, 1)
            }
        );
    }

    // ── Logbook filters (web logbookDateFilter.test.ts) ──────────────────

    #[test]
    fn filters_a_week_that_began_last_month() {
        let friday = d(2026, 10, 2);
        assert_eq!(
            filters_of(d(2026, 9, 28), friday),
            [F::ThisWeek, F::ThisMonth, F::LastMonth, F::YearSoFar]
        );
        // The day before that Monday is Last month only (plus Year so far).
        assert_eq!(
            filters_of(d(2026, 9, 27), friday),
            [F::LastMonth, F::YearSoFar]
        );
    }

    #[test]
    fn filters_the_first_of_the_month_is_this_month_only() {
        let mid = d(2026, 10, 15);
        assert_eq!(
            filters_of(d(2026, 10, 1), mid),
            [F::ThisMonth, F::YearSoFar]
        );
        assert_eq!(
            filters_of(d(2026, 9, 30), mid),
            [F::LastMonth, F::YearSoFar]
        );
    }

    #[test]
    fn filters_one_january_is_year_so_far_only() {
        let mid = d(2026, 6, 15);
        assert_eq!(filters_of(d(2026, 1, 1), mid), [F::YearSoFar]);
        assert_eq!(filters_of(d(2025, 12, 31), mid), [F::LastYear]);
        assert_eq!(filters_of(d(2024, 12, 31), mid), [F::Older]);
    }

    #[test]
    fn filters_a_sunday_week_claims_the_sunday() {
        let friday = d(2026, 10, 2);
        let sunday = d(2026, 9, 27);
        assert!(LogbookRanges::new(friday, Weekday::Sun).matches(&F::ThisWeek, sunday));
        assert!(!LogbookRanges::new(friday, Weekday::Mon).matches(&F::ThisWeek, sunday));
    }

    #[test]
    fn filters_this_week_never_counts_more_than_this_month() {
        let mut today = d(2026, 1, 1);
        while today < d(2027, 1, 1) {
            let ranges = LogbookRanges::new(today, DEFAULT_WEEK_START);
            for back in 0..40 {
                let day = today - Days::new(back);
                if ranges.matches(&F::ThisWeek, day) {
                    assert!(ranges.matches(&F::ThisMonth, day), "{today} {day}");
                }
                if ranges.matches(&F::ThisMonth, day) {
                    assert!(ranges.matches(&F::YearSoFar, day), "{today} {day}");
                }
            }
            today = today.succ_opt().unwrap();
        }
    }

    #[test]
    fn earliest_follows_the_cumulative_starts() {
        let ranges = LogbookRanges::new(d(2027, 1, 1), DEFAULT_WEEK_START);
        assert_eq!(ranges.earliest(&F::YearSoFar), Some(d(2026, 12, 28)));
        assert_eq!(ranges.earliest(&F::LastYear), Some(d(2026, 1, 1)));
        assert_eq!(ranges.earliest(&F::All), None);
    }

    // ── Logbook headings (web logbookBuckets.test.ts) ────────────────────

    /// Wed 2 Sep 2026: a Monday week runs 31 Aug … 6 Sep.
    fn now() -> NaiveDate {
        d(2026, 9, 2)
    }

    fn bucket(day: NaiveDate, today: NaiveDate) -> LogbookBucket {
        logbook_bucket(day, today, DEFAULT_WEEK_START)
    }

    #[test]
    fn headings_today_and_yesterday() {
        assert_eq!(bucket(d(2026, 9, 2), now()), B::Today);
        assert_eq!(bucket(d(2026, 9, 1), now()), B::Yesterday);
    }

    #[test]
    fn headings_this_week_includes_days_of_last_month() {
        assert_eq!(bucket(d(2026, 8, 31), now()), B::ThisWeek);
    }

    #[test]
    fn headings_earlier_in_the_month() {
        assert_eq!(bucket(d(2026, 9, 3), d(2026, 9, 20)), B::EarlierInMonth);
        assert_eq!(
            B::EarlierInMonth.heading(d(2026, 9, 20)),
            "Earlier in September"
        );
    }

    #[test]
    fn headings_last_month_and_older() {
        assert_eq!(bucket(d(2026, 8, 28), now()), B::LastMonth);
        assert_eq!(bucket(d(2026, 8, 1), now()), B::LastMonth);
        assert_eq!(bucket(d(2026, 7, 31), now()), B::BeforeLastMonth);
        assert_eq!(bucket(d(2024, 1, 1), now()), B::BeforeLastMonth);
    }

    #[test]
    fn headings_when_the_week_began_last_month() {
        // Spec scenario: Fri 2 Oct; 28 Sep is This week, 10 Sep Last month,
        // and nothing is "Earlier in October".
        let friday = d(2026, 10, 2);
        assert_eq!(bucket(d(2026, 9, 28), friday), B::ThisWeek);
        assert_eq!(bucket(d(2026, 9, 10), friday), B::LastMonth);
        assert!(
            (1..=31)
                .filter_map(|n| NaiveDate::from_ymd_opt(2026, 10, n))
                .filter(|day| *day <= friday)
                .all(|day| bucket(day, friday) != B::EarlierInMonth)
        );
    }

    #[test]
    fn headings_the_month_remainder() {
        // Spec scenario: Tue 20 Oct; 3 Oct is "Earlier in October".
        assert_eq!(bucket(d(2026, 10, 3), d(2026, 10, 20)), B::EarlierInMonth);
        assert_eq!(
            B::EarlierInMonth.heading(d(2026, 10, 20)),
            "Earlier in October"
        );
    }

    #[test]
    fn headings_first_day_of_week() {
        // A Sunday week claims the Sunday before its Monday; a Monday week does not.
        let sunday_before = d(2026, 8, 30);
        assert_eq!(
            logbook_bucket(sunday_before, now(), Weekday::Sun),
            B::ThisWeek
        );
        assert_eq!(
            logbook_bucket(sunday_before, now(), Weekday::Mon),
            B::LastMonth
        );
    }

    #[test]
    fn headings_a_monday_yesterday_is_last_week() {
        // Mon 12 Oct 2026: yesterday (Sun 11) is still "Yesterday", not This week.
        assert_eq!(bucket(d(2026, 10, 11), d(2026, 10, 12)), B::Yesterday);
        assert_eq!(bucket(d(2026, 10, 10), d(2026, 10, 12)), B::EarlierInMonth);
    }

    #[test]
    fn headings_a_future_day_is_this_week() {
        assert_eq!(bucket(d(2026, 9, 3), now()), B::ThisWeek);
    }

    #[test]
    fn headings_january_last_month_is_december() {
        let today = d(2027, 1, 20);
        assert_eq!(bucket(d(2026, 12, 5), today), B::LastMonth);
        assert_eq!(bucket(d(2026, 11, 30), today), B::BeforeLastMonth);
        assert_eq!(bucket(d(2027, 1, 4), today), B::EarlierInMonth);
        assert_eq!(B::EarlierInMonth.heading(today), "Earlier in January");
    }

    #[test]
    fn headings_cover_every_day_exactly_once_in_order() {
        // Buckets are exclusive and monotonic: walking back from today never
        // returns to a more recent bucket.
        let today = d(2026, 10, 2);
        let mut last = 0;
        for back in 0..120 {
            let b = bucket(today - Days::new(back), today);
            let pos = LogbookBucket::ORDER.iter().position(|x| *x == b).unwrap();
            assert!(pos >= last, "{back}");
            last = pos;
        }
    }
}
