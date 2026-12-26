//! Project completion lifecycle predicates (web parity).
//!
//! A project moves live → completed → logged. The web keeps every row in its
//! store and filters at the surface; these are the CLI's single copies of
//! those filters:
//!
//! | Web rule | Here |
//! |---|---|
//! | `sortProjectsByAvailability` drops `isLogged` (sidebar, review) | [`is_listed`] |
//! | capture destinations skip `isCompleted \|\| isLogged` | [`is_capture_target`] |
//! | Logbook lists `isLogged && completedAt` | [`is_in_logbook`] |
//! | task matcher hides tasks under a logged project | [`task_in_logged_project`] |
//!
//! A completed but not yet logged project stays listed until the logbook
//! sweep logs it — exactly as a completed task stays in its view.
//!
//! Completing a project with [`open_tasks`] asks first (web
//! `ProjectCompleteModal`); the server has no completion cascade.

use crate::models::{Project, Task};

/// Listed on live surfaces (Lists / Review sidebars, pickers, leap, search).
pub(crate) fn is_listed(project: &Project) -> bool {
    !project.is_logged
}

/// A place new work may be filed: not finished in any sense.
pub(crate) fn is_capture_target(project: &Project) -> bool {
    !project.is_completed && !project.is_logged
}

/// Shown as a project row in the Logbook.
pub(crate) fn is_in_logbook(project: &Project) -> bool {
    project.is_logged && project.completed_at.is_some()
}

/// The task lives under a logged project, so it belongs to that project's
/// Logbook entry and to no live view — headers included.
pub(crate) fn task_in_logged_project(task: &Task, projects: &[Project]) -> bool {
    task.project_id
        .as_deref()
        .is_some_and(|pid| projects.iter().any(|p| p.id == pid && p.is_logged))
}

/// Listed in the Someday view's Projects group: an open, live Someday project.
pub(crate) fn is_in_someday_list(project: &Project) -> bool {
    project.is_someday_maybe && !project.is_completed && !project.is_logged && !project.is_trashed
}

/// The task lives under a Someday project. The Available filter hides it (web
/// hides the project's whole container); its own GTD state is untouched.
pub(crate) fn task_in_someday_project(task: &Task, projects: &[Project]) -> bool {
    task.project_id
        .as_deref()
        .is_some_and(|pid| projects.iter().any(|p| p.id == pid && p.is_someday_maybe))
}

/// The project's tasks that block a plain completion: live, unlogged,
/// incomplete, non-header — subtasks included — in rank order. A recurring
/// template (and its checklist rows) is the series' hidden source row, never
/// an open task (web reads its open tasks from the template-free list).
pub(crate) fn open_tasks<'a>(tasks: &'a [Task], project_id: &str) -> Vec<&'a Task> {
    let mut open: Vec<&Task> = tasks
        .iter()
        .filter(|t| {
            t.project_id.as_deref() == Some(project_id)
                && !t.is_trashed
                && !t.is_logged
                && !t.is_completed
                && !t.is_template
                && !t.is_header()
        })
        .collect();
    open.sort_by(|a, b| a.order.cmp(&b.order));
    open
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(completed: bool, logged: bool, completed_at: Option<&str>) -> Project {
        Project {
            id: "p1".to_string(),
            is_completed: completed,
            is_logged: logged,
            completed_at: completed_at.map(str::to_string),
            ..Project::default()
        }
    }

    fn task_in(project_id: Option<&str>) -> Task {
        Task {
            id: "t1".to_string(),
            project_id: project_id.map(str::to_string),
            ..Task::default()
        }
    }

    #[test]
    fn logged_projects_are_not_listed_completed_ones_still_are() {
        assert!(is_listed(&project(false, false, None)));
        assert!(is_listed(&project(
            true,
            false,
            Some("2026-09-20T10:00:00+00:00")
        )));
        assert!(!is_listed(&project(
            true,
            true,
            Some("2026-09-20T10:00:00+00:00")
        )));
    }

    #[test]
    fn only_unfinished_projects_take_captures() {
        assert!(is_capture_target(&project(false, false, None)));
        assert!(!is_capture_target(&project(true, false, None)));
        assert!(!is_capture_target(&project(true, true, None)));
    }

    #[test]
    fn logbook_needs_logged_and_a_completion_date() {
        assert!(is_in_logbook(&project(
            true,
            true,
            Some("2026-09-20T10:00:00+00:00")
        )));
        assert!(!is_in_logbook(&project(true, true, None)));
        assert!(!is_in_logbook(&project(
            true,
            false,
            Some("2026-09-20T10:00:00+00:00")
        )));
    }

    #[test]
    fn a_task_under_a_logged_project_is_detected() {
        let projects = vec![project(true, true, Some("2026-09-20T10:00:00+00:00"))];
        assert!(task_in_logged_project(&task_in(Some("p1")), &projects));
        assert!(!task_in_logged_project(&task_in(None), &projects));
        assert!(!task_in_logged_project(&task_in(Some("p2")), &projects));
        let live = vec![project(true, false, None)];
        assert!(!task_in_logged_project(&task_in(Some("p1")), &live));
    }

    #[test]
    fn old_caches_without_completion_fields_load_as_live() {
        let p: Project = serde_json::from_value(serde_json::json!({
            "id": "p1", "name": "Old", "areaId": null
        }))
        .unwrap();
        assert!(!p.is_completed && !p.is_logged && p.completed_at.is_none());
        let logged: Project = serde_json::from_value(serde_json::json!({
            "id": "p1", "name": "Done", "areaId": null,
            "isCompleted": true, "completedAt": "2026-09-20T10:00:00+00:00", "isLogged": true
        }))
        .unwrap();
        assert!(is_in_logbook(&logged));
    }

    #[test]
    fn open_tasks_skip_done_trashed_logged_headers_and_other_projects() {
        let t = |id: &str, f: fn(&mut Task)| {
            let mut task = task_in(Some("p1"));
            task.id = id.to_string();
            f(&mut task);
            task
        };
        let tasks = vec![
            t("open", |_| {}),
            t("sub", |t| t.parent_id = Some("open".to_string())),
            t("done", |t| t.is_completed = true),
            t("binned", |t| t.is_trashed = true),
            t("logged", |t| t.is_logged = true),
            t("header", |t| {
                t.task_type = Some(crate::models::TaskType::Header);
            }),
            t("elsewhere", |t| t.project_id = Some("p2".to_string())),
        ];
        let ids: Vec<&str> = open_tasks(&tasks, "p1")
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&"open") && ids.contains(&"sub"));
    }

    #[test]
    fn open_tasks_count_recurring_instances_not_their_template() {
        let template = Task {
            id: "tpl".to_string(),
            is_template: true,
            ..task_in(Some("p1"))
        };
        let checklist = Task {
            id: "tpl-c".to_string(),
            is_template: true,
            parent_id: Some("tpl".to_string()),
            ..task_in(Some("p1"))
        };
        let instance = Task {
            id: "i1".to_string(),
            template_id: Some("tpl".to_string()),
            ..task_in(Some("p1"))
        };
        let tasks = vec![template, checklist, instance];
        let ids: Vec<&str> = open_tasks(&tasks, "p1")
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(ids, ["i1"], "the series' hidden rows block nothing");
    }
}
