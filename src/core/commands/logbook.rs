//! Logbook writes: the "Completed → Logbook" sweep (manual, and the
//! automatic one that only takes completions older than N days) and
//! un-completing from the Logbook. Split out of `commands.rs` (size budget).

use chrono::{DateTime, Utc};

use super::ChangeSet;
use crate::models::{Project, Task};

/// Auto-move to Logbook day count (web `logbook-sweep.ts`): the default and
/// the range a configured value is clamped to.
pub(crate) const AUTO_LOGBOOK_DEFAULT_DAYS: u32 = 7;
const AUTO_LOGBOOK_MIN_DAYS: u32 = 1;
const AUTO_LOGBOOK_MAX_DAYS: u32 = 365;

/// A configured day count as whole days in range; not a finite number →
/// the default (web `normalizeAutoLogbookDays`).
pub(crate) fn normalize_auto_logbook_days(value: f64) -> u32 {
    if !value.is_finite() {
        return AUTO_LOGBOOK_DEFAULT_DAYS;
    }
    let clamped = value.round().clamp(
        f64::from(AUTO_LOGBOOK_MIN_DAYS),
        f64::from(AUTO_LOGBOOK_MAX_DAYS),
    );
    // In 1..=365 after the clamp, so the cast is exact.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let days = clamped as u32;
    days
}

/// Sweep scope (`cli-subtasks` *Logbook Sweep Keeps Subtasks Under Open
/// Parents*; web `isSweepEligible`): a completed, unlogged task, except a
/// subtask whose parent is still incomplete — it stays in its parent's
/// progress and logs with it. A parent missing from the store leaves nothing
/// to hold the subtask back, so it sweeps as a top-level task.
fn is_sweep_eligible(tasks: &[Task], task: &Task) -> bool {
    task.is_completed
        && !task.is_logged
        && task.parent_id.as_deref().is_none_or(|pid| {
            tasks
                .iter()
                .find(|p| p.id == pid)
                .is_none_or(|parent| parent.is_completed)
        })
}

/// Log every task `keep` selects, filling a missing `completedAt`.
fn log_tasks_where(
    tasks: &mut [Task],
    now: &str,
    keep: impl Fn(&[Task], &Task) -> bool,
) -> ChangeSet {
    let eligible: Vec<String> = tasks
        .iter()
        .filter(|t| keep(tasks, t))
        .map(|t| t.id.clone())
        .collect();
    let mut changes = ChangeSet::default();
    for task in tasks.iter_mut().filter(|t| eligible.contains(&t.id)) {
        task.is_logged = true;
        if task.completed_at.is_none() {
            task.completed_at = Some(now.to_string());
        }
        task.updated_at = Some(now.to_string());
        changes.updated_task(task);
    }
    changes
}

pub(super) fn cleanup_logbook(tasks: &mut [Task], now: &str) -> ChangeSet {
    log_tasks_where(tasks, now, is_sweep_eligible)
}

/// The whole logbook sweep: completed tasks, then completed projects
/// (`add-cli-project-completion`), as one change.
pub(crate) fn sweep_logbook(tasks: &mut [Task], projects: &mut [Project], now: &str) -> ChangeSet {
    let mut changes = cleanup_logbook(tasks, now);
    changes.merge(super::project_completion::log_completed_projects(
        projects, now,
    ));
    changes
}

/// A completion stamp: RFC 3339, or a bare date read as UTC midnight (as
/// the web's `new Date("YYYY-MM-DD")` does).
fn parse_completed_at(at: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(at)
        .map(|dt| dt.with_timezone(&Utc))
        .ok()
        .or_else(|| {
            chrono::NaiveDate::parse_from_str(at, "%Y-%m-%d")
                .ok()?
                .and_hms_opt(0, 0, 0)
                .map(|dt| dt.and_utc())
        })
}

/// Whether a completion is strictly older than `days` (web `isOlderThan`).
/// No date, or one that doesn't parse, is never old: the sweep would have to
/// invent the date, and the Logbook groups by it.
fn is_older_than(completed_at: Option<&str>, now: DateTime<Utc>, days: u32) -> bool {
    completed_at
        .and_then(parse_completed_at)
        .is_some_and(|at| now.signed_duration_since(at) > chrono::Duration::days(i64::from(days)))
}

/// The project a task lives in: its own, else (a subtask) its parent's.
fn placement_project<'a>(tasks: &'a [Task], task: &'a Task) -> Option<&'a str> {
    task.project_id.as_deref().or_else(|| {
        let pid = task.parent_id.as_deref()?;
        tasks.iter().find(|p| p.id == pid)?.project_id.as_deref()
    })
}

/// Auto-move scope for a task (web `selectStaleSweepTasks`, whose task read
/// leaves out trashed rows, rows under a trashed project and repeat
/// templates): the manual sweep's rule, on completions older than `days`.
fn is_stale_sweep_task(
    tasks: &[Task],
    projects: &[Project],
    task: &Task,
    now: DateTime<Utc>,
    days: u32,
) -> bool {
    !task.is_trashed
        && !task.is_template
        && is_older_than(task.completed_at.as_deref(), now, days)
        && is_sweep_eligible(tasks, task)
        && placement_project(tasks, task)
            .is_none_or(|id| !projects.iter().any(|p| p.id == id && p.is_trashed))
}

/// Auto-move scope for a project (web `selectStaleSweepProjects`).
fn is_stale_sweep_project(project: &Project, now: DateTime<Utc>, days: u32) -> bool {
    project.is_completed
        && !project.is_logged
        && !project.is_trashed
        && is_older_than(project.completed_at.as_deref(), now, days)
}

/// Whether the auto sweep would log anything: the caller queues it only
/// then (an empty sweep would raise `sync.in_flight` with no push to clear it).
pub(crate) fn has_stale_completions(
    tasks: &[Task],
    projects: &[Project],
    now: DateTime<Utc>,
    days: u32,
) -> bool {
    tasks
        .iter()
        .any(|t| is_stale_sweep_task(tasks, projects, t, now, days))
        || projects
            .iter()
            .any(|p| is_stale_sweep_project(p, now, days))
}

/// Auto-move to Logbook (`cli-auto-logbook`): log every task and project
/// completed more than `days` ago, as one change. `completedAt` is kept
/// (only rows that have one qualify); rank is never written.
pub(crate) fn sweep_stale_logbook(
    tasks: &mut [Task],
    projects: &mut [Project],
    now: DateTime<Utc>,
    days: u32,
) -> ChangeSet {
    let stamp = now.to_rfc3339();
    let mut changes = {
        let projects: &[Project] = projects;
        log_tasks_where(tasks, &stamp, |all, t| {
            is_stale_sweep_task(all, projects, t, now, days)
        })
    };
    changes.merge(super::project_completion::log_projects_where(
        projects,
        &stamp,
        |p| is_stale_sweep_project(p, now, days),
    ));
    changes
}

pub(crate) fn uncomplete_logbook(tasks: &mut [Task], task_id: &str, now: &str) -> ChangeSet {
    let mut changes = ChangeSet::default();
    if let Some(task) = tasks.iter_mut().find(|t| t.id == task_id) {
        task.is_completed = false;
        task.is_logged = false;
        task.completed_at = None;
        task.updated_at = Some(now.to_string());
        changes.updated_task(task);
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::commands::tests::task;

    const NOW: &str = "2026-09-14T12:00:00Z";

    fn done(id: &str, parent: Option<&str>) -> Task {
        Task {
            is_completed: true,
            parent_id: parent.map(str::to_string),
            ..task(id)
        }
    }

    #[test]
    fn cleanup_logbook_logs_completed_unlogged_tasks() {
        let mut tasks = vec![
            Task {
                completed_at: None,
                ..done("done", None)
            },
            Task {
                is_completed: false,
                ..task("open")
            },
        ];

        let changes = cleanup_logbook(&mut tasks, NOW);

        assert!(tasks[0].is_logged);
        assert_eq!(tasks[0].completed_at.as_deref(), Some(NOW));
        assert!(!tasks[1].is_logged);
        assert_eq!(changes.updated_tasks.len(), 1);
    }

    #[test]
    fn a_completed_subtask_under_an_open_parent_stays() {
        let mut tasks = vec![task("p"), done("kid", Some("p"))];
        let changes = cleanup_logbook(&mut tasks, NOW);
        assert!(changes.is_empty());
        assert!(!tasks[1].is_logged);
    }

    #[test]
    fn a_completed_parent_and_its_completed_subtasks_log_together() {
        let mut tasks = vec![
            done("p", None),
            done("kid", Some("p")),
            done("orphan", Some("gone")),
        ];
        cleanup_logbook(&mut tasks, NOW);
        assert!(
            tasks.iter().all(|t| t.is_logged),
            "missing parent = top-level"
        );
    }

    // -- Auto-move to Logbook (`cli-auto-logbook`) ---------------------------

    use crate::core::commands::tests::project;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(NOW)
            .unwrap()
            .with_timezone(&Utc)
    }

    /// `ago` before `NOW`, as the server writes it.
    fn at(ago: chrono::Duration) -> Option<String> {
        Some((now() - ago).to_rfc3339())
    }

    fn done_ago(id: &str, parent: Option<&str>, days: i64) -> Task {
        Task {
            completed_at: at(chrono::Duration::days(days)),
            ..done(id, parent)
        }
    }

    fn logged(tasks: &[Task]) -> Vec<&str> {
        tasks
            .iter()
            .filter(|t| t.is_logged)
            .map(|t| t.id.as_str())
            .collect()
    }

    #[test]
    fn days_are_rounded_and_clamped() {
        assert_eq!(normalize_auto_logbook_days(7.0), 7);
        assert_eq!(normalize_auto_logbook_days(7.6), 8);
        assert_eq!(normalize_auto_logbook_days(0.0), 1);
        assert_eq!(normalize_auto_logbook_days(-3.0), 1);
        assert_eq!(normalize_auto_logbook_days(1000.0), 365);
        assert_eq!(normalize_auto_logbook_days(f64::NAN), 7);
        assert_eq!(normalize_auto_logbook_days(f64::INFINITY), 7);
    }

    #[test]
    fn the_age_cutoff_is_strict() {
        let mut tasks = vec![
            Task {
                completed_at: at(chrono::Duration::days(7)),
                ..done("exactly", None)
            },
            Task {
                completed_at: at(chrono::Duration::days(7) + chrono::Duration::seconds(1)),
                ..done("older", None)
            },
            done_ago("recent", None, 2),
        ];
        let changes = sweep_stale_logbook(&mut tasks, &mut [], now(), 7);
        assert_eq!(logged(&tasks), ["older"]);
        assert_eq!(changes.updated_tasks.len(), 1);
    }

    #[test]
    fn completed_at_is_kept_and_rank_untouched() {
        let mut tasks = vec![Task {
            order: Some("0|hz".to_string()),
            ..done_ago("old", None, 30)
        }];
        let before = tasks[0].completed_at.clone();
        sweep_stale_logbook(&mut tasks, &mut [], now(), 7);
        assert!(tasks[0].is_logged);
        assert_eq!(tasks[0].completed_at, before);
        assert_eq!(tasks[0].order.as_deref(), Some("0|hz"));
    }

    #[test]
    fn no_or_bad_completion_date_is_never_swept() {
        let mut tasks = vec![
            Task {
                completed_at: None,
                ..done("undated", None)
            },
            Task {
                completed_at: Some("last week".to_string()),
                ..done("garbled", None)
            },
        ];
        let changes = sweep_stale_logbook(&mut tasks, &mut [], now(), 7);
        assert!(changes.is_empty());
        assert!(!has_stale_completions(&tasks, &[], now(), 7));
    }

    #[test]
    fn server_and_bare_date_stamps_parse() {
        let mut tasks = vec![
            Task {
                completed_at: Some("2026-09-01T11:39:20+00:00".to_string()),
                ..done("server", None)
            },
            Task {
                completed_at: Some("2026-09-01".to_string()),
                ..done("bare", None)
            },
        ];
        sweep_stale_logbook(&mut tasks, &mut [], now(), 7);
        assert_eq!(logged(&tasks), ["server", "bare"]);
    }

    #[test]
    fn a_subtask_waits_for_its_open_parent() {
        let mut tasks = vec![task("p"), done_ago("kid", Some("p"), 30)];
        assert!(sweep_stale_logbook(&mut tasks, &mut [], now(), 7).is_empty());
    }

    #[test]
    fn a_subtask_goes_with_a_completed_or_missing_parent() {
        // The parent completed recently: it stays, its old subtask goes
        // (the parent is complete, so nothing holds the subtask back).
        let mut tasks = vec![
            done_ago("p", None, 1),
            done_ago("kid", Some("p"), 30),
            done_ago("orphan", Some("gone"), 30),
        ];
        sweep_stale_logbook(&mut tasks, &mut [], now(), 7);
        assert_eq!(logged(&tasks), ["kid", "orphan"]);
    }

    #[test]
    fn trashed_rows_templates_and_trashed_projects_are_left_alone() {
        let mut projects = vec![Project {
            is_trashed: true,
            ..project("binned", None)
        }];
        let mut tasks = vec![
            Task {
                is_trashed: true,
                ..done_ago("trashed", None, 30)
            },
            Task {
                is_template: true,
                ..done_ago("template", None, 30)
            },
            Task {
                project_id: Some("binned".to_string()),
                ..done_ago("in-binned", None, 30)
            },
            Task {
                project_id: Some("binned".to_string()),
                ..done_ago("binned-parent", None, 1)
            },
            done_ago("kid-of-binned", Some("binned-parent"), 30),
        ];
        assert!(!has_stale_completions(&tasks, &projects, now(), 7));
        assert!(sweep_stale_logbook(&mut tasks, &mut projects, now(), 7).is_empty());
    }

    #[test]
    fn old_completed_projects_are_logged_recent_ones_stay() {
        let completed = |id: &str, days: i64| Project {
            is_completed: true,
            completed_at: at(chrono::Duration::days(days)),
            ..project(id, None)
        };
        let mut projects = vec![
            completed("old", 30),
            completed("recent", 0),
            Project {
                is_trashed: true,
                ..completed("trashed", 30)
            },
            Project {
                completed_at: None,
                ..completed("undated", 30)
            },
            project("open", None),
        ];
        let changes = sweep_stale_logbook(&mut [], &mut projects, now(), 7);
        let ids: Vec<&str> = projects
            .iter()
            .filter(|p| p.is_logged)
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(ids, ["old"]);
        assert_eq!(changes.updated_projects.len(), 1);
        assert_eq!(projects[0].completed_at, at(chrono::Duration::days(30)));
    }

    #[test]
    fn has_stale_completions_agrees_with_the_sweep() {
        let tasks = vec![done_ago("old", None, 9)];
        assert!(has_stale_completions(&tasks, &[], now(), 7));
        assert!(!has_stale_completions(&tasks, &[], now(), 10));
    }
}
