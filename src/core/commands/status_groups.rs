//! Moving a task into another status group (`cli-gtd-status-grouping`
//! *Moving A Task Into Another Status Group*; web `moveTasksToStatusGroup`).
//! Status and defer date only — never `order`, project, area or parent
//! (rank contract rule 8), so the task reappears wherever its existing rank
//! puts it in the new group. One `ChangeSet`: one undo entry, one push.

use super::ChangeSet;
use chrono::NaiveDate;

use super::hierarchy::local_today;
use crate::core::gtd;
use crate::core::status_groups::{GroupMove, apply_group_move};
use crate::models::Task;

pub(crate) fn move_to_status_group(
    tasks: &mut [Task],
    task_id: &str,
    target: &GroupMove,
    now: &str,
    since: Option<NaiveDate>,
) -> ChangeSet {
    let today = local_today(now);
    let mut changes = ChangeSet::default();
    if let Some(task) = tasks.iter_mut().find(|t| t.id == task_id && !t.is_header()) {
        let before = gtd::current_status(task);
        let start_before = task.start_date.clone();
        apply_group_move(task, target, &today);
        // D3: a group move that changes the status releases an arrival —
        // never the date an Upcoming move just set.
        gtd::release_arrival_on_transition(task, before, start_before.as_deref(), &today, since);
        task.updated_at = Some(now.to_string());
        changes.updated_task(task);
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::commands::tests::task;

    #[test]
    fn a_group_move_writes_status_and_date_only() {
        let mut tasks = vec![Task {
            order: Some("0|hz".to_string()),
            project_id: Some("p".to_string()),
            is_in_someday_maybe: true,
            ..task("t")
        }];
        let before = tasks[0].clone();
        let changes = move_to_status_group(
            &mut tasks,
            "t",
            &GroupMove::Active,
            "2026-09-14T12:00:00Z",
            None,
        );
        assert_eq!(changes.updated_tasks.len(), 1);
        let after = &tasks[0];
        assert!(!after.is_in_someday_maybe && after.is_anytime);
        assert_eq!(after.order, before.order, "rank byte-identical");
        assert_eq!(after.project_id, before.project_id);
    }

    #[test]
    fn headers_never_move_between_groups() {
        let mut tasks = vec![Task {
            task_type: Some(crate::models::TaskType::Header),
            ..task("h")
        }];
        let changes = move_to_status_group(
            &mut tasks,
            "h",
            &GroupMove::Someday,
            "2026-09-14T12:00:00Z",
            None,
        );
        assert!(changes.is_empty());
    }
}
