//! Complete, log and reopen a project (openspec `add-cli-project-completion`,
//! web `useProjectCompletionController`). The server has no completion
//! cascade, so the open tasks are handled here, in the same `ChangeSet` as the
//! project: one undo entry, one push batch. Task completions made here go
//! through the store handler's completion post-steps (mirror, follow-ups) like
//! any other.

use super::ChangeSet;
use super::trash::trash_task;
use crate::core::project_state::open_tasks;
use crate::models::{Project, Task};

/// What to do with a project's open tasks (`Esc` writes nothing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProjectCompletion {
    /// Complete every open task with the project's `completedAt`.
    CompleteAll,
    /// Move the open tasks to Trash under one batch id.
    TrashRemaining { batch_id: String },
}

/// Does completing the project need the open-task choice first?
pub(crate) fn project_needs_completion_choice(
    projects: &[Project],
    tasks: &[Task],
    id: &str,
) -> bool {
    projects
        .iter()
        .any(|p| p.id == id && !p.is_completed && !p.is_trashed)
        && !open_tasks(tasks, id).is_empty()
}

/// Completes a live, open project. With open tasks a `choice` is required;
/// without one nothing is written.
pub(crate) fn complete_project(
    projects: &mut [Project],
    tasks: &mut [Task],
    project_id: &str,
    choice: Option<ProjectCompletion>,
    now: &str,
) -> ChangeSet {
    let mut changes = ChangeSet::default();
    if !projects
        .iter()
        .any(|p| p.id == project_id && !p.is_completed && !p.is_trashed)
    {
        return changes;
    }
    let open: Vec<String> = open_tasks(tasks, project_id)
        .iter()
        .map(|t| t.id.clone())
        .collect();
    match (open.is_empty(), choice) {
        (true, _) => {}
        (false, None) => return changes,
        (false, Some(ProjectCompletion::CompleteAll)) => {
            for task in tasks.iter_mut().filter(|t| open.contains(&t.id)) {
                task.is_completed = true;
                task.completed_at = Some(now.to_string());
                task.updated_at = Some(now.to_string());
                changes.updated_task(task);
            }
        }
        (false, Some(ProjectCompletion::TrashRemaining { batch_id })) => {
            // An open parent takes its subtree; a subtask it already took
            // trashes to nothing.
            for id in &open {
                changes.merge(trash_task(tasks, id, &batch_id, now));
            }
        }
    }
    if let Some(project) = projects.iter_mut().find(|p| p.id == project_id) {
        project.is_completed = true;
        project.completed_at = Some(now.to_string());
        project.edits.completion = true;
        project.updated_at = Some(now.to_string());
        changes.updated_project(project);
    }
    changes
}

/// Reopens a completed or logged project: live again, its tasks untouched.
/// Clears `isLogged` too — a logged open project would show nowhere.
pub(crate) fn reopen_project(projects: &mut [Project], project_id: &str, now: &str) -> ChangeSet {
    let mut changes = ChangeSet::default();
    if let Some(project) = projects
        .iter_mut()
        .find(|p| p.id == project_id && (p.is_completed || p.is_logged))
    {
        project.is_completed = false;
        project.is_logged = false;
        project.completed_at = None;
        project.edits.completion = true;
        project.updated_at = Some(now.to_string());
        changes.updated_project(project);
    }
    changes
}

/// The logbook sweep's project half: logs every completed, unlogged project,
/// keeping its `completedAt`.
pub(super) fn log_completed_projects(projects: &mut [Project], now: &str) -> ChangeSet {
    log_projects_where(projects, now, |p| {
        p.is_completed && !p.is_logged && !p.is_trashed
    })
}

/// Log every project `keep` selects, filling a missing `completedAt`.
pub(super) fn log_projects_where(
    projects: &mut [Project],
    now: &str,
    keep: impl Fn(&Project) -> bool,
) -> ChangeSet {
    let mut changes = ChangeSet::default();
    for project in projects.iter_mut().filter(|p| keep(p)) {
        project.is_logged = true;
        if project.completed_at.is_none() {
            project.completed_at = Some(now.to_string());
        }
        project.edits.completion = true;
        project.updated_at = Some(now.to_string());
        changes.updated_project(project);
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::commands::tests::{NOW, project, task};

    fn in_project(id: &str, parent: Option<&str>, order: &str) -> Task {
        Task {
            project_id: Some("p1".to_string()),
            parent_id: parent.map(str::to_string),
            order: Some(order.to_string()),
            ..task(id)
        }
    }

    fn fixture() -> (Vec<Project>, Vec<Task>) {
        let done = Task {
            is_completed: true,
            completed_at: Some("2026-05-01T00:00:00Z".to_string()),
            ..in_project("done", None, "0|a")
        };
        (
            vec![project("p1", None)],
            vec![
                in_project("venue", None, "0|b"),
                in_project("deposit", Some("venue"), "0|c"),
                in_project("invites", None, "0|d"),
                done,
            ],
        )
    }

    #[test]
    fn without_open_tasks_it_completes_at_once() {
        let (mut projects, _) = fixture();
        let mut tasks = vec![];
        assert!(!project_needs_completion_choice(&projects, &tasks, "p1"));
        let changes = complete_project(&mut projects, &mut tasks, "p1", None, NOW);
        let p = &changes.updated_projects[0];
        assert!(p.is_completed && p.edits.completion);
        assert_eq!(p.completed_at.as_deref(), Some(NOW));
    }

    #[test]
    fn open_tasks_need_a_choice() {
        let (mut projects, mut tasks) = fixture();
        assert!(project_needs_completion_choice(&projects, &tasks, "p1"));
        let changes = complete_project(&mut projects, &mut tasks, "p1", None, NOW);
        assert!(changes.is_empty());
    }

    #[test]
    fn complete_all_completes_open_tasks_and_subtasks_with_the_project() {
        let (mut projects, mut tasks) = fixture();
        let changes = complete_project(
            &mut projects,
            &mut tasks,
            "p1",
            Some(ProjectCompletion::CompleteAll),
            NOW,
        );
        let mut ids: Vec<&str> = changes
            .updated_tasks
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        ids.sort_unstable();
        assert_eq!(
            ids,
            ["deposit", "invites", "venue"],
            "the done task is untouched"
        );
        assert!(
            changes
                .updated_tasks
                .iter()
                .all(|t| t.is_completed && t.completed_at.as_deref() == Some(NOW))
        );
        assert!(changes.updated_projects[0].is_completed);
    }

    #[test]
    fn trash_remaining_uses_one_batch_and_completes_the_project() {
        let (mut projects, mut tasks) = fixture();
        let changes = complete_project(
            &mut projects,
            &mut tasks,
            "p1",
            Some(ProjectCompletion::TrashRemaining {
                batch_id: "b1".to_string(),
            }),
            NOW,
        );
        let trashed: Vec<&Task> = changes
            .updated_tasks
            .iter()
            .filter(|t| t.is_trashed)
            .collect();
        assert_eq!(trashed.len(), 3);
        assert!(
            trashed
                .iter()
                .all(|t| t.trashed_batch_id.as_deref() == Some("b1"))
        );
        assert!(changes.updated_projects[0].is_completed);
    }

    /// A series in `p1`: its hidden template, a checklist row, one instance.
    fn series() -> Vec<Task> {
        let hidden = |id: &str, parent: Option<&str>, order: &str| Task {
            is_template: true,
            ..in_project(id, parent, order)
        };
        vec![
            hidden("tpl", None, "0|b"),
            hidden("tpl-c", Some("tpl"), "0|c"),
            Task {
                template_id: Some("tpl".to_string()),
                ..in_project("i1", None, "0|d")
            },
        ]
    }

    #[test]
    fn a_lone_template_needs_no_choice() {
        let (projects, _) = fixture();
        let tasks: Vec<Task> = series().into_iter().filter(|t| t.is_template).collect();
        assert!(!project_needs_completion_choice(&projects, &tasks, "p1"));
    }

    #[test]
    fn either_choice_leaves_the_series_template_alone() {
        let choices = [
            ProjectCompletion::CompleteAll,
            ProjectCompletion::TrashRemaining {
                batch_id: "b1".to_string(),
            },
        ];
        for choice in choices {
            let (mut projects, _) = fixture();
            let mut tasks = series();
            let changes = complete_project(&mut projects, &mut tasks, "p1", Some(choice), NOW);
            let ids: Vec<&str> = (changes.updated_tasks.iter())
                .map(|t| t.id.as_str())
                .collect();
            assert_eq!(ids, ["i1"], "only the instance is handled");
            assert!(
                (tasks.iter().filter(|t| t.is_template)).all(|t| !t.is_completed && !t.is_trashed),
                "the template rows stay as they were"
            );
            assert!(changes.updated_projects[0].is_completed);
        }
    }

    #[test]
    fn completed_or_trashed_projects_are_not_recompleted() {
        let (mut projects, mut tasks) = fixture();
        projects[0].is_completed = true;
        assert!(complete_project(&mut projects, &mut tasks, "p1", None, NOW).is_empty());
    }

    #[test]
    fn reopen_clears_logged_and_leaves_tasks() {
        let mut projects = vec![Project {
            is_completed: true,
            is_logged: true,
            completed_at: Some(NOW.to_string()),
            ..project("p1", None)
        }];
        let changes = reopen_project(&mut projects, "p1", NOW);
        let p = &changes.updated_projects[0];
        assert!(!p.is_completed && !p.is_logged && p.completed_at.is_none());
        assert!(p.edits.completion);
        assert!(changes.updated_tasks.is_empty());
        assert!(
            reopen_project(&mut projects, "p1", NOW).is_empty(),
            "already open"
        );
    }

    #[test]
    fn sweep_logs_completed_projects_only() {
        let mut projects = vec![
            Project {
                is_completed: true,
                completed_at: Some("2026-05-01T00:00:00Z".to_string()),
                ..project("done", None)
            },
            project("open", None),
        ];
        let changes = log_completed_projects(&mut projects, NOW);
        assert_eq!(changes.updated_projects.len(), 1);
        let p = &changes.updated_projects[0];
        assert!(p.is_logged && p.edits.completion);
        assert_eq!(p.completed_at.as_deref(), Some("2026-05-01T00:00:00Z"));
    }
}
