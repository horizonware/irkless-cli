//! Condensed task dates (web D4, `frontend/src/services/domain/task/
//! date-condenser.ts`; Parity `dates-condensed`): the year shows only when it
//! is not this year, and a date two or more calendar years away shows the
//! year alone. Δ is the calendar-year difference, so Dec 31 → Jan 1 is one.
//!
//! CLI order stays day-first (en_GB): `17 Jul` · `17 Jul 2027` · `2028`.
//! "Today" is the LOCAL day. A value's day: `YYYY-MM-DD` is that day; an
//! RFC 3339 value at midnight is a date (the server stores start / due as
//! midnight datetimes, `…T00:00:00+00:00`) and names the date as written, so
//! it never slips a day west of UTC; any other instant (a completion time)
//! is the local day it falls on.

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveTime};

/// The calendar day a task date names, or `None` if unreadable.
pub(crate) fn calendar_day(value: &str) -> Option<NaiveDate> {
    let value = value.trim();
    if let Ok(day) = NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        return Some(day);
    }
    let at = DateTime::parse_from_rfc3339(value).ok()?;
    if at.time() == NaiveTime::MIN {
        return Some(at.date_naive());
    }
    Some(at.with_timezone(&Local).date_naive())
}

/// `day` condensed against `today`: same year `17 Jul`, one year either side
/// `17 Jul 2027`, further `2028`.
pub(crate) fn condensed_day(day: NaiveDate, today: NaiveDate) -> String {
    let pattern = match (day.year() - today.year()).abs() {
        0 => "%-d %b",
        1 => "%-d %b %Y",
        _ => "%Y",
    };
    day.format(pattern).to_string()
}

/// A task row's start / due date: the weekday for the next six days
/// (tomorrow … today + 6), else the condensed day. Unreadable text is shown
/// as it is.
pub(crate) fn compact_task_date(value: &str, today: NaiveDate) -> String {
    let Some(day) = calendar_day(value) else {
        return value.to_string();
    };
    if (1..=6).contains(&(day - today).num_days()) {
        return day.format("%a").to_string();
    }
    condensed_day(day, today)
}

/// A condensed date for a raw value (`YYYY-MM-DD` or RFC 3339) against the
/// local today; unreadable text is shown as it is.
pub(crate) fn condensed(value: &str, today: NaiveDate) -> String {
    calendar_day(value).map_or_else(|| value.to_string(), |day| condensed_day(day, today))
}

/// Today, in the local zone.
pub(crate) fn local_today() -> NaiveDate {
    Local::now().date_naive()
}

#[cfg(test)]
mod tests;
