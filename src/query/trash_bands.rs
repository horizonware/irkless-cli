//! Trash sidebar time bands (spec *Trash Sidebar Time Bands*; web
//! `trash-view.ts` `isInTrashBand` / `countTrashBands` /
//! `filterTrashRowsByBand`).
//!
//! Bands are cumulative and use the viewer's local calendar
//! (`core::calendar_periods`): Last hour is the past 60 minutes, Today is
//! since local midnight, This week since 00:00 on the week's first day
//! (Monday), This month since 00:00 on the 1st or on the week's first day,
//! whichever is earlier, so This week is always inside This month. Older is
//! everything before This month.
//! A missing or unparseable stamp reads as "now" — trashed locally, not yet
//! round-tripped — so it sits in every band but Older. A future stamp (clock
//! skew) is less than an hour old and lands in Last hour.
//!
//! Pure: callers pass `now` in the zone whose calendar applies.

use chrono::{DateTime, Duration, NaiveDate, NaiveTime, Offset, TimeZone, Utc};

use super::trash::parse_trashed_at;
use crate::core::calendar_periods::{DEFAULT_WEEK_START, cumulative_starts};

/// A Trash sidebar band, in sidebar order (All last, as in the Logbook).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrashBand {
    LastHour,
    Today,
    ThisWeek,
    ThisMonth,
    Older,
    All,
}

impl TrashBand {
    pub(crate) const SIDEBAR_ORDER: [Self; 6] = [
        Self::LastHour,
        Self::Today,
        Self::ThisWeek,
        Self::ThisMonth,
        Self::Older,
        Self::All,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::LastHour => "Last hour",
            Self::Today => "Today",
            Self::ThisWeek => "This week",
            Self::ThisMonth => "This month",
            Self::Older => "Older",
            Self::All => "All",
        }
    }
}

/// Whether a row trashed at `stamp` belongs to `band` as seen at `now`.
pub(crate) fn is_in_band<Tz: TimeZone>(
    stamp: Option<&str>,
    band: TrashBand,
    now: &DateTime<Tz>,
) -> bool {
    let now_utc = now.with_timezone(&Utc);
    let t = stamp.and_then(parse_trashed_at).unwrap_or(now_utc);
    let starts = cumulative_starts(now.date_naive(), DEFAULT_WEEK_START);
    match band {
        TrashBand::All => true,
        TrashBand::LastHour => now_utc - t < Duration::hours(1),
        TrashBand::Today => t >= local_midnight(now, starts.today),
        TrashBand::ThisWeek => t >= local_midnight(now, starts.week),
        TrashBand::ThisMonth => t >= local_midnight(now, starts.month),
        TrashBand::Older => t < local_midnight(now, starts.month),
    }
}

/// How many of `stamps` fall in `band` — every trashed row, nested ones
/// included (web `countTrashBands`).
pub(crate) fn count_in_band<'a, Tz: TimeZone>(
    stamps: impl IntoIterator<Item = Option<&'a str>>,
    band: TrashBand,
    now: &DateTime<Tz>,
) -> usize {
    stamps
        .into_iter()
        .filter(|s| is_in_band(*s, band, now))
        .count()
}

/// Keep the top-level rows whose own stamp is in `band`; each row carries its
/// nested children with it (web `filterTrashRowsByBand`).
pub(crate) fn filter_top_level<T, Tz: TimeZone>(
    rows: Vec<T>,
    stamp: impl Fn(&T) -> Option<&str>,
    band: TrashBand,
    now: &DateTime<Tz>,
) -> Vec<T> {
    rows.into_iter()
        .filter(|row| is_in_band(stamp(row), band, now))
        .collect()
}

/// 00:00 on `day` in `now`'s zone, as UTC. A midnight skipped by a DST jump
/// falls back to `now`'s current offset.
fn local_midnight<Tz: TimeZone>(now: &DateTime<Tz>, day: NaiveDate) -> DateTime<Utc> {
    let naive = day.and_time(NaiveTime::MIN);
    now.timezone()
        .from_local_datetime(&naive)
        .earliest()
        .map_or_else(
            || {
                let fixed = now.offset().fix();
                naive.and_utc() - Duration::seconds(i64::from(fixed.local_minus_utc()))
            },
            |dt| dt.with_timezone(&Utc),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    /// Wednesday 2026-09-16 14:30 at UTC+2 (week began Monday the 14th).
    fn now() -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339("2026-09-16T14:30:00+02:00").unwrap()
    }

    fn bands_of(stamp: Option<&str>) -> Vec<TrashBand> {
        TrashBand::SIDEBAR_ORDER
            .into_iter()
            .filter(|b| is_in_band(stamp, *b, &now()))
            .collect()
    }

    use TrashBand::{All, LastHour, Older, ThisMonth, ThisWeek, Today};

    #[test]
    fn exactly_sixty_minutes_is_not_the_last_hour() {
        assert!(!is_in_band(
            Some("2026-09-16T13:30:00+02:00"),
            LastHour,
            &now()
        ));
        assert!(is_in_band(
            Some("2026-09-16T13:30:01+02:00"),
            LastHour,
            &now()
        ));
    }

    #[test]
    fn local_midnight_is_the_today_edge() {
        // 00:00 local = 22:00 UTC the previous day.
        assert_eq!(
            bands_of(Some("2026-09-15T22:00:00Z")),
            [Today, ThisWeek, ThisMonth, All]
        );
        assert_eq!(
            bands_of(Some("2026-09-15T21:59:59Z")),
            [ThisWeek, ThisMonth, All]
        );
    }

    #[test]
    fn monday_midnight_is_the_week_edge() {
        assert_eq!(
            bands_of(Some("2026-09-14T00:00:00+02:00")),
            [ThisWeek, ThisMonth, All]
        );
        assert_eq!(
            bands_of(Some("2026-09-13T23:59:59+02:00")),
            [ThisMonth, All]
        );
    }

    #[test]
    fn the_first_is_the_month_edge_and_older_is_before_it() {
        assert_eq!(
            bands_of(Some("2026-09-01T00:00:00+02:00")),
            [ThisMonth, All]
        );
        assert_eq!(bands_of(Some("2026-08-31T23:59:59+02:00")), [Older, All]);
    }

    #[test]
    fn a_week_that_began_last_month_is_inside_this_month() {
        // Spec scenario: Fri 2 Oct 2026, the week began Mon 28 Sep.
        let friday = DateTime::parse_from_rfc3339("2026-10-02T12:00:00+02:00").unwrap();
        let of = |stamp: &str| -> Vec<TrashBand> {
            TrashBand::SIDEBAR_ORDER
                .into_iter()
                .filter(|b| is_in_band(Some(stamp), *b, &friday))
                .collect()
        };
        assert_eq!(of("2026-09-28T09:00:00+02:00"), [ThisWeek, ThisMonth, All]);
        assert_eq!(of("2026-09-28T00:00:00+02:00"), [ThisWeek, ThisMonth, All]);
        assert_eq!(of("2026-09-27T23:59:59+02:00"), [Older, All]);
        assert_eq!(of("2026-09-27T10:00:00+02:00"), [Older, All]);
        let stamps = [
            Some("2026-09-28T09:00:00+02:00"),
            Some("2026-09-27T10:00:00+02:00"),
            Some("2026-10-01T10:00:00+02:00"),
        ];
        let week = count_in_band(stamps, ThisWeek, &friday);
        let month = count_in_band(stamps, ThisMonth, &friday);
        assert_eq!((week, month), (2, 2));
    }

    #[test]
    fn missing_or_bad_stamp_reads_as_now() {
        let fresh = [LastHour, Today, ThisWeek, ThisMonth, All];
        assert_eq!(bands_of(None), fresh);
        assert_eq!(bands_of(Some("not a date")), fresh);
    }

    #[test]
    fn a_future_stamp_is_in_the_last_hour() {
        assert!(is_in_band(
            Some("2026-09-16T18:00:00+02:00"),
            LastHour,
            &now()
        ));
    }

    #[test]
    fn counts_are_cumulative() {
        // Web scenario: ten minutes ago + yesterday, same week.
        let stamps = [
            Some("2026-09-16T14:20:00+02:00"),
            Some("2026-09-15T09:00:00+02:00"),
        ];
        let counts: Vec<usize> = TrashBand::SIDEBAR_ORDER
            .into_iter()
            .map(|b| count_in_band(stamps, b, &now()))
            .collect();
        assert_eq!(counts, [1, 1, 2, 2, 0, 2]);
    }

    #[test]
    fn filter_keeps_top_level_rows_by_their_own_stamp() {
        let rows = vec![
            ("a", Some("2026-09-16T14:20:00+02:00")),
            ("b", None),
            ("c", Some("2026-08-01T00:00:00+02:00")),
        ];
        let kept = filter_top_level(rows, |r| r.1, Today, &now());
        let ids: Vec<&str> = kept.iter().map(|r| r.0).collect();
        assert_eq!(ids, ["a", "b"]);
    }
}
