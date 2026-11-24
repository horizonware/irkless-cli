//! Logbook writes: the "Completed → Logbook" sweep and un-completing from
//! the Logbook. Split out of `commands.rs` (size budget).

use super::ChangeSet;
use crate::models::{Project, Task};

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

pub(super) fn cleanup_logbook(tasks: &mut [Task], now: &str) -> ChangeSet {
    let eligible: Vec<String> = tasks
        .iter()
        .filter(|t| is_sweep_eligible(tasks, t))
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

/// The whole logbook sweep: completed tasks, then completed projects
/// (`add-cli-project-completion`), as one change.
pub(crate) fn sweep_logbook(tasks: &mut [Task], projects: &mut [Project], now: &str) -> ChangeSet {
    let mut changes = cleanup_logbook(tasks, now);
    changes.merge(super::project_completion::log_completed_projects(
        projects, now,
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
}
