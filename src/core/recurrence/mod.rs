//! Repeat rules: the editor's model, the server's wire shape, and the words
//! in between. Pure domain: no clock, terminal, store or HTTP. Callers pass
//! `today` and the IANA timezone name.
//!
//! # Public surface (phase B builds on this)
//!
//! | Need | Item |
//! |---|---|
//! | Editor fields | [`RepeatConfig`] (+ [`Mode`], [`Frequency`], [`MonthlyPattern`], [`End`], [`Anchor`]) |
//! | Stored rule → editor | [`parse_rule`] → [`ParsedRule`] (`Custom(raw)` for shapes outside the subset) |
//! | Editor → `PUT /api/tasks/{id}/recurrence` | [`validate`] then [`request_body`] |
//! | One-line summary | [`summary`] (`Every week on Mon, Thu`) |
//! | "Next: …" preview | [`preview`] → [`Preview`] |
//! | Free text | [`nl::parse`] (`(text, today) -> Result<RepeatConfig, hint>`) |
//! | Target guard | [`repeat_refusal`] → [`Refusal`] (`message()` is the status-line text) |
//!
//! Weekdays are numbered like the server: `0 = Sunday .. 6 = Saturday`.
//! The CLI does not know the user's IANA timezone anywhere (it uses
//! `chrono::Local` for dates only), so [`request_body`] takes it as a
//! parameter.
//!
//! # Server quirks encoded here
//!
//! * The server updates a rule with `isset`, so [`request_body`] always sends
//!   every key relevant to the mode; an offset is cleared with `0`, an end
//!   with `null`.
//! * In `on_completion` mode the stored RRULE is stale; `completionIntervalDays`
//!   wins ([`parse_rule`]).

mod body;
pub(crate) mod engine;
pub(crate) mod ghosts;
pub(crate) mod nl;
mod rrule;
mod summary;
mod zone;

use chrono::NaiveDate;

use crate::core::sync_metadata::SyncState;
use crate::models::Task;

pub(crate) use body::request_body;
pub(crate) use rrule::{ParsedRule, parse_rule};
pub(crate) use summary::{Preview, preview, summary};
pub(crate) use zone::resolve_timezone;

/// Repeat on a calendar schedule, or a fixed gap after each completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Schedule,
    /// Wire `intervalDays`: the next instance appears this many days after
    /// the previous one is completed.
    AfterCompletion {
        interval_days: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Frequency {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

/// Monthly variants. Ignored unless the frequency is monthly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MonthlyPattern {
    /// 1..=31.
    DayOfMonth(u32),
    /// `week` is 1..=4 or -1 (last); `weekday` is 0=Sun..6=Sat.
    NthWeekday { week: i8, weekday: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    Never,
    AfterCount(u32),
    OnDate(NaiveDate),
}

/// Which date an instance shows on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Anchor {
    Due,
    Start,
}

impl Anchor {
    /// The server's `dateAnchor` string.
    pub(crate) fn wire(self) -> &'static str {
        match self {
            Self::Due => "due_date",
            Self::Start => "start_date",
        }
    }

    /// Parse a `dateAnchor` string; anything but `start_date` is `Due`.
    pub(crate) fn from_wire(s: Option<&str>) -> Self {
        if s == Some(Self::Start.wire()) {
            Self::Start
        } else {
            Self::Due
        }
    }
}

/// The repeat editor's fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RepeatConfig {
    pub mode: Mode,
    pub frequency: Frequency,
    /// Every N units (≥ 1). Schedule mode only.
    pub interval: u32,
    /// Weekly only; 0=Sun..6=Sat, kept sorted and unique by the parsers.
    pub weekdays: Vec<u8>,
    pub monthly: MonthlyPattern,
    pub end: End,
    pub anchor: Anchor,
    /// Show this many days early (0 = none).
    pub offset_days: u32,
}

impl Default for RepeatConfig {
    fn default() -> Self {
        Self {
            mode: Mode::Schedule,
            frequency: Frequency::Daily,
            interval: 1,
            weekdays: Vec::new(),
            monthly: MonthlyPattern::DayOfMonth(1),
            end: End::Never,
            anchor: Anchor::Due,
            offset_days: 0,
        }
    }
}

/// Why a [`RepeatConfig`] can't be saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Invalid {
    Interval,
    IntervalDays,
    NoWeekdays,
    Weekday,
    DayOfMonth,
    WeekOfMonth,
    Count,
    EndInPast,
}

impl Invalid {
    pub(crate) const fn message(self) -> &'static str {
        match self {
            Self::Interval => "Repeat interval must be 1 to 999",
            Self::IntervalDays => "Days after completion must be 1 to 999",
            Self::NoWeekdays => "Pick at least one weekday",
            Self::Weekday => "Weekday must be Sun to Sat",
            Self::DayOfMonth => "Day of month must be 1 to 31",
            Self::WeekOfMonth => "Week of month must be 1st to 4th, or last",
            Self::Count => "Number of repeats must be 1 to 999",
            Self::EndInPast => "End date can't be before today",
        }
    }
}

/// The server's cap on an interval, a day gap and a repeat count (the shared
/// engine's `MAX_INTERVAL` / `MAX_COUNT`).
pub(crate) const MAX_REPEAT_NUMBER: u32 = 999;

/// Check a config before sending. `today` is the user's local date.
pub(crate) fn validate(cfg: &RepeatConfig, today: NaiveDate) -> Result<(), Invalid> {
    match cfg.mode {
        Mode::AfterCompletion { interval_days }
            if !(1..=MAX_REPEAT_NUMBER).contains(&interval_days) =>
        {
            return Err(Invalid::IntervalDays);
        }
        Mode::AfterCompletion { .. } => {}
        Mode::Schedule => {
            if !(1..=MAX_REPEAT_NUMBER).contains(&cfg.interval) {
                return Err(Invalid::Interval);
            }
            match cfg.frequency {
                Frequency::Weekly => {
                    if cfg.weekdays.is_empty() {
                        return Err(Invalid::NoWeekdays);
                    }
                    if cfg.weekdays.iter().any(|d| *d > 6) {
                        return Err(Invalid::Weekday);
                    }
                }
                Frequency::Monthly => match cfg.monthly {
                    MonthlyPattern::DayOfMonth(d) if !(1..=31).contains(&d) => {
                        return Err(Invalid::DayOfMonth);
                    }
                    MonthlyPattern::NthWeekday { week, weekday } => {
                        if !matches!(week, 1..=4 | -1) {
                            return Err(Invalid::WeekOfMonth);
                        }
                        if weekday > 6 {
                            return Err(Invalid::Weekday);
                        }
                    }
                    MonthlyPattern::DayOfMonth(_) => {}
                },
                Frequency::Daily | Frequency::Yearly => {}
            }
        }
    }
    match cfg.end {
        End::AfterCount(n) if !(1..=MAX_REPEAT_NUMBER).contains(&n) => Err(Invalid::Count),
        End::OnDate(d) if d < today => Err(Invalid::EndInPast),
        _ => Ok(()),
    }
}

/// Why `R` is refused on a task (status-line text via [`Refusal::message`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    Header,
    Trashed,
    Completed,
    /// Server R1: subtasks can't repeat.
    Subtask,
    /// Not on the server yet (`SyncState::New`).
    Unsynced,
}

impl Refusal {
    pub(crate) const fn message(self) -> &'static str {
        match self {
            Self::Header => "Headers can't repeat",
            Self::Trashed => "Can't repeat a trashed task",
            Self::Completed => "Can't repeat a completed task",
            Self::Subtask => "Subtasks can't repeat",
            Self::Unsynced => "Sync first, then set the repeat",
        }
    }
}

/// May a repeat rule be set on `task`? `None` = yes. Instances are allowed:
/// the caller targets the template's id for them.
pub(crate) fn repeat_refusal(task: &Task, sync_state: &SyncState) -> Option<Refusal> {
    if task.is_header() {
        Some(Refusal::Header)
    } else if task.is_trashed {
        Some(Refusal::Trashed)
    } else if task.is_completed || task.is_logged {
        Some(Refusal::Completed)
    } else if task.parent_id.is_some() {
        Some(Refusal::Subtask)
    } else if *sync_state == SyncState::New {
        Some(Refusal::Unsynced)
    } else {
        None
    }
}

/// Why a rule write can't be sent right now (status-line text).
pub(crate) const OFFLINE_TEXT: &str = "Offline — repeat rules need a connection";

/// Rule writes are online-only: refuse when the API is unreachable or the
/// task has not reached the server (`state` `None` = not in the store, let
/// the server decide). Nothing is ever queued.
pub(crate) fn write_guard(online: bool, state: Option<&SyncState>) -> Result<(), &'static str> {
    if !online {
        Err(OFFLINE_TEXT)
    } else if state == Some(&SyncState::New) {
        Err(Refusal::Unsynced.message())
    } else {
        Ok(())
    }
}

/// Status-line suffix of every successful rule write.
pub(crate) const NOT_UNDOABLE: &str = "can't be undone";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::TaskType;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn weekly() -> RepeatConfig {
        RepeatConfig {
            frequency: Frequency::Weekly,
            weekdays: vec![1],
            ..RepeatConfig::default()
        }
    }

    #[test]
    fn write_guard_is_online_only_and_needs_a_synced_task() {
        assert_eq!(write_guard(true, Some(&SyncState::Synced)), Ok(()));
        assert_eq!(write_guard(true, Some(&SyncState::Updated)), Ok(()));
        assert_eq!(write_guard(true, None), Ok(()));
        assert_eq!(
            write_guard(true, Some(&SyncState::New)),
            Err("Sync first, then set the repeat")
        );
        assert_eq!(
            write_guard(false, Some(&SyncState::Synced)),
            Err(OFFLINE_TEXT)
        );
        assert!(OFFLINE_TEXT.starts_with("Offline"));
    }

    #[test]
    fn valid_configs_pass() {
        let today = d(2026, 10, 13);
        assert_eq!(validate(&weekly(), today), Ok(()));
        let cfg = RepeatConfig {
            end: End::OnDate(today),
            ..weekly()
        };
        assert_eq!(validate(&cfg, today), Ok(()));
    }

    #[test]
    fn validation_table() {
        let today = d(2026, 10, 13);
        let cases: Vec<(RepeatConfig, Invalid)> = vec![
            (
                RepeatConfig {
                    interval: 0,
                    ..weekly()
                },
                Invalid::Interval,
            ),
            (
                RepeatConfig {
                    weekdays: vec![],
                    ..weekly()
                },
                Invalid::NoWeekdays,
            ),
            (
                RepeatConfig {
                    weekdays: vec![7],
                    ..weekly()
                },
                Invalid::Weekday,
            ),
            (
                RepeatConfig {
                    mode: Mode::AfterCompletion { interval_days: 0 },
                    ..RepeatConfig::default()
                },
                Invalid::IntervalDays,
            ),
            (
                RepeatConfig {
                    frequency: Frequency::Monthly,
                    monthly: MonthlyPattern::DayOfMonth(32),
                    ..RepeatConfig::default()
                },
                Invalid::DayOfMonth,
            ),
            (
                RepeatConfig {
                    frequency: Frequency::Monthly,
                    monthly: MonthlyPattern::DayOfMonth(0),
                    ..RepeatConfig::default()
                },
                Invalid::DayOfMonth,
            ),
            (
                RepeatConfig {
                    frequency: Frequency::Monthly,
                    monthly: MonthlyPattern::NthWeekday {
                        week: 5,
                        weekday: 1,
                    },
                    ..RepeatConfig::default()
                },
                Invalid::WeekOfMonth,
            ),
            (
                RepeatConfig {
                    end: End::AfterCount(0),
                    ..weekly()
                },
                Invalid::Count,
            ),
            (
                RepeatConfig {
                    end: End::OnDate(d(2026, 10, 12)),
                    ..weekly()
                },
                Invalid::EndInPast,
            ),
        ];
        for (cfg, want) in cases {
            assert_eq!(validate(&cfg, today), Err(want), "{cfg:?}");
        }
    }

    #[test]
    fn numbers_above_the_server_cap_of_999_are_refused() {
        let today = d(2026, 10, 13);
        let over = [
            (
                RepeatConfig {
                    interval: 1000,
                    ..weekly()
                },
                Invalid::Interval,
            ),
            (
                RepeatConfig {
                    mode: Mode::AfterCompletion {
                        interval_days: 1000,
                    },
                    ..RepeatConfig::default()
                },
                Invalid::IntervalDays,
            ),
            (
                RepeatConfig {
                    end: End::AfterCount(1000),
                    ..weekly()
                },
                Invalid::Count,
            ),
        ];
        for (cfg, want) in over {
            assert_eq!(validate(&cfg, today), Err(want), "{cfg:?}");
        }
        let at_cap = RepeatConfig {
            interval: 999,
            end: End::AfterCount(999),
            ..weekly()
        };
        assert_eq!(validate(&at_cap, today), Ok(()));
        let days_at_cap = RepeatConfig {
            mode: Mode::AfterCompletion { interval_days: 999 },
            ..RepeatConfig::default()
        };
        assert_eq!(validate(&days_at_cap, today), Ok(()));
        assert_eq!(
            Invalid::Interval.message(),
            "Repeat interval must be 1 to 999"
        );
    }

    #[test]
    fn after_completion_ignores_schedule_only_fields() {
        let cfg = RepeatConfig {
            mode: Mode::AfterCompletion { interval_days: 3 },
            interval: 0,
            frequency: Frequency::Weekly,
            weekdays: vec![],
            ..RepeatConfig::default()
        };
        assert_eq!(validate(&cfg, d(2026, 1, 1)), Ok(()));
    }

    #[test]
    fn target_guard() {
        let ok = Task::default();
        let synced = SyncState::Synced;
        assert_eq!(repeat_refusal(&ok, &synced), None);
        assert_eq!(repeat_refusal(&ok, &SyncState::Updated), None);
        // Instances may open the editor (it targets the template).
        let instance = Task {
            template_id: Some("tpl".into()),
            ..Task::default()
        };
        assert_eq!(repeat_refusal(&instance, &synced), None);
        let cases = [
            (
                Task {
                    parent_id: Some("p".into()),
                    ..Task::default()
                },
                &synced,
                Refusal::Subtask,
            ),
            (
                Task {
                    task_type: Some(TaskType::Header),
                    ..Task::default()
                },
                &synced,
                Refusal::Header,
            ),
            (
                Task {
                    is_trashed: true,
                    ..Task::default()
                },
                &synced,
                Refusal::Trashed,
            ),
            (
                Task {
                    is_completed: true,
                    ..Task::default()
                },
                &synced,
                Refusal::Completed,
            ),
            (
                Task {
                    is_logged: true,
                    ..Task::default()
                },
                &synced,
                Refusal::Completed,
            ),
            (Task::default(), &SyncState::New, Refusal::Unsynced),
        ];
        for (task, state, want) in cases {
            assert_eq!(repeat_refusal(&task, state), Some(want));
            assert!(!want.message().is_empty());
        }
        assert_eq!(
            Refusal::Unsynced.message(),
            "Sync first, then set the repeat"
        );
    }
}
