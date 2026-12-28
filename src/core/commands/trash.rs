//! Trash and restore commands. Split out of `commands.rs` (over its size
//! budget).

use std::collections::HashMap;

use super::{
    ChangeSet, DeleteProjectMode, LocationTarget, TrashEntity, delete_task, resolve_location,
};
use crate::core::gtd::{self, GtdStatus};
use crate::core::workspace::WorkspaceData;
use crate::models::{Area, Project, Task};

/// Ids of `root` and every live descendant (subtask subtree), root first.
fn live_subtree_ids(tasks: &[Task], root: &str) -> Vec<String> {
    let mut ids = vec![root.to_string()];
    let mut i = 0;
    while i < ids.len() {
        let parent = ids[i].clone();
        for child in tasks
            .iter()
            .filter(|t| !t.is_trashed && t.parent_id.as_deref() == Some(parent.as_str()))
        {
            if !ids.iter().any(|id| id == &child.id) {
                ids.push(child.id.clone());
            }
        }
        i += 1;
    }
    ids
}

fn stamp_trashed_task(task: &mut Task, batch_id: &str, now: &str) {
    task.is_trashed = true;
    // Provisional; the server re-stamps on the false→true transition and the
    // next pull replaces this value.
    task.trashed_at = Some(now.to_string());
    task.trashed_batch_id = Some(batch_id.to_string());
    task.updated_at = Some(now.to_string());
}

fn stamp_trashed_project(project: &mut Project, batch_id: &str, now: &str) {
    project.is_trashed = true;
    project.trashed_at = Some(now.to_string());
    project.trashed_batch_id = Some(batch_id.to_string());
    project.updated_at = Some(now.to_string());
}

/// Move a task and its whole subtask subtree to Trash under one batch id.
/// A subtask trashed alone leaves its parent untouched. Headers and already
/// trashed rows are refused (empty `ChangeSet`).
pub(crate) fn trash_task(
    tasks: &mut [Task],
    task_id: &str,
    batch_id: &str,
    now: &str,
) -> ChangeSet {
    let mut changes = ChangeSet::default();
    let Some(root) = tasks.iter().find(|t| t.id == task_id) else {
        return changes;
    };
    if root.is_trashed || root.is_header() {
        return changes;
    }
    let doomed = live_subtree_ids(tasks, task_id);
    for task in tasks
        .iter_mut()
        .filter(|t| doomed.iter().any(|id| id == &t.id))
    {
        stamp_trashed_task(task, batch_id, now);
        changes.updated_task(task);
    }
    changes
}

/// Move a project to Trash. `Cascade` carries every live task of the project
/// (and their subtrees) in the same batch; `MoveTasksThenDelete` relocates the
/// tasks first and trashes the project alone.
pub(crate) fn trash_project(
    projects: &mut [Project],
    tasks: &mut [Task],
    project_id: &str,
    mode: DeleteProjectMode,
    batch_id: &str,
    now: &str,
) -> ChangeSet {
    let mut changes = ChangeSet::default();
    let Some(project) = projects.iter().find(|p| p.id == project_id) else {
        return changes;
    };
    if project.is_trashed {
        return changes;
    }

    match mode {
        DeleteProjectMode::MoveTasksThenDelete(target) => {
            let (new_project_id, new_area_id) = resolve_location(projects, &target);
            // Hierarchy container lock: the status transition applies to the
            // project's root tasks; their children follow the container.
            let in_project =
                |t: &Task| !t.is_trashed && t.project_id.as_deref() == Some(project_id);
            let roots: Vec<String> = tasks
                .iter()
                .filter(|t| in_project(t))
                .filter(|t| {
                    t.parent_id
                        .as_deref()
                        .is_none_or(|pid| !tasks.iter().any(|p| p.id == pid && in_project(p)))
                })
                .map(|t| t.id.clone())
                .collect();
            for root_id in &roots {
                if let Some(task) = tasks.iter_mut().find(|t| t.id == *root_id) {
                    task.project_id = new_project_id.clone();
                    task.area_id = new_area_id.clone();
                    match &target {
                        LocationTarget::Inbox => gtd::apply_status(task, GtdStatus::Inbox),
                        LocationTarget::Project(_) | LocationTarget::Area(_) => {
                            gtd::apply_container_assignment(task);
                        }
                        LocationTarget::NoProject => {}
                    }
                    task.updated_at = Some(now.to_string());
                    changes.updated_task(task);
                }
                super::hierarchy::propagate_container(tasks, root_id, now, &mut changes);
            }
        }
        DeleteProjectMode::Cascade => {
            let roots: Vec<String> = tasks
                .iter()
                .filter(|t| !t.is_trashed && t.project_id.as_deref() == Some(project_id))
                .map(|t| t.id.clone())
                .collect();
            let mut doomed: Vec<String> = Vec::new();
            for root in &roots {
                for id in live_subtree_ids(tasks, root) {
                    if !doomed.contains(&id) {
                        doomed.push(id);
                    }
                }
            }
            for task in tasks
                .iter_mut()
                .filter(|t| doomed.iter().any(|id| id == &t.id))
            {
                stamp_trashed_task(task, batch_id, now);
                changes.updated_task(task);
            }
        }
    }

    if let Some(project) = projects.iter_mut().find(|p| p.id == project_id) {
        stamp_trashed_project(project, batch_id, now);
        changes.updated_project(project);
    }
    changes
}

/// Restore trashed rows. Returns the `ChangeSet` plus one human-readable
/// note per cascade correction (D6): a child restored while its parent stays
/// trashed goes to top level; a task whose project stays trashed keeps its
/// area but loses the project; a project whose area is gone loses the area.
/// GTD flags, dates, tags and `order` are restored exactly as trashed.
pub(crate) fn restore_entities(
    areas: &[Area],
    projects: &mut [Project],
    tasks: &mut [Task],
    targets: &[TrashEntity],
    now: &str,
) -> (ChangeSet, Vec<String>) {
    let mut changes = ChangeSet::default();
    let mut notes = Vec::new();

    let restoring_task = |id: &str| {
        targets
            .iter()
            .any(|t| matches!(t, TrashEntity::Task(tid) if tid == id))
    };
    let restoring_project = |id: &str| {
        targets
            .iter()
            .any(|t| matches!(t, TrashEntity::Project(pid) if pid == id))
    };

    for target in targets {
        match target {
            TrashEntity::Project(id) => {
                let Some(project) = projects.iter_mut().find(|p| p.id == *id && p.is_trashed)
                else {
                    continue;
                };
                project.is_trashed = false;
                project.trashed_at = None;
                project.trashed_batch_id = None;
                if let Some(area_id) = project.area_id.clone()
                    && !areas.iter().any(|a| a.id == area_id)
                {
                    project.area_id = None;
                    notes.push(format!(
                        "\"{}\" restored without an area (area no longer exists)",
                        project.name
                    ));
                }
                project.updated_at = Some(now.to_string());
                changes.updated_project(project);
            }
            TrashEntity::Task(id) => {
                let Some(pos) = tasks.iter().position(|t| t.id == *id && t.is_trashed) else {
                    continue;
                };
                let still_trashed_parent = tasks[pos].parent_id.as_deref().and_then(|pid| {
                    tasks
                        .iter()
                        .find(|t| t.id == pid && t.is_trashed && !restoring_task(&t.id))
                });
                let detach_parent = still_trashed_parent.is_some();
                // A checklist row leaving its template with no rule of its
                // own becomes an ordinary task (server `leaveTemplate`,
                // IR-24); left `is_template` it is an orphan no list shows.
                let leaves_template = still_trashed_parent.is_some_and(|p| p.is_template)
                    && tasks[pos].is_template
                    && tasks[pos].recurrence.is_none();
                let clear_project = tasks[pos].project_id.as_deref().is_some_and(|pid| {
                    projects
                        .iter()
                        .any(|p| p.id == pid && p.is_trashed && !restoring_project(&p.id))
                });
                let task = &mut tasks[pos];
                task.is_trashed = false;
                task.trashed_at = None;
                task.trashed_batch_id = None;
                if detach_parent {
                    task.parent_id = None;
                    if leaves_template {
                        task.is_template = false;
                    }
                    notes.push(format!(
                        "\"{}\" restored to the top level (parent is still in Trash)",
                        task.title
                    ));
                }
                if clear_project {
                    task.project_id = None;
                    notes.push(format!(
                        "\"{}\" restored without its project (project is still in Trash)",
                        task.title
                    ));
                }
                task.updated_at = Some(now.to_string());
                changes.updated_task(task);
            }
        }
    }

    (changes, notes)
}

/// Every task and project carrying `batch_id`, projects first so a task's
/// project-still-trashed check sees the project already in the restore set.
fn batch_members(projects: &[Project], tasks: &[Task], batch_id: &str) -> Vec<TrashEntity> {
    let mut members: Vec<TrashEntity> = projects
        .iter()
        .filter(|p| p.is_trashed && p.trashed_batch_id.as_deref() == Some(batch_id))
        .map(|p| TrashEntity::Project(p.id.clone()))
        .collect();
    members.extend(
        tasks
            .iter()
            .filter(|t| t.is_trashed && t.trashed_batch_id.as_deref() == Some(batch_id))
            .map(|t| TrashEntity::Task(t.id.clone())),
    );
    members
}

/// Restore every row carrying `batch_id` in one action.
pub(crate) fn restore_batch(
    areas: &[Area],
    projects: &mut [Project],
    tasks: &mut [Task],
    batch_id: &str,
    now: &str,
) -> (ChangeSet, Vec<String>) {
    let members = batch_members(projects, tasks, batch_id);
    restore_entities(areas, projects, tasks, &members, now)
}

/// Delete `target` for good; a project takes the tasks with it that were moved
/// to the Trash with it, and lets go of the others, as the server does: those
/// trashed on their own stay in the Trash. `None`: it isn't in the Trash.
pub(crate) fn delete_trashed(
    workspace: &mut WorkspaceData,
    target: &TrashEntity,
    now: &str,
) -> Option<ChangeSet> {
    let (tasks, projects) = (&mut workspace.tasks, &mut workspace.projects);
    match target {
        TrashEntity::Task(id) => {
            tasks.iter().find(|t| &t.id == id && t.is_trashed)?;
            Some(delete_task(tasks, id))
        }
        TrashEntity::Project(id) => {
            let project = projects.iter().find(|p| &p.id == id && p.is_trashed)?;
            let batch = project.trashed_batch_id.clone();
            // Id → whether it is a series template.
            let going: HashMap<String, bool> = tasks
                .iter()
                .filter(|t| t.is_trashed && batch.is_some() && t.trashed_batch_id == batch)
                .map(|t| (t.id.clone(), t.is_template))
                .collect();
            let mut changes = let_go_of_other_tasks(tasks, id, &going, now);
            tasks.retain(|task| {
                let stays = !going.contains_key(&task.id);
                if !stays {
                    changes.deleted_task_ids.push(task.id.clone());
                }
                stays
            });
            projects.retain(|p| &p.id != id);
            changes.deleted_project_ids.push(id.clone());
            Some(changes)
        }
    }
}

/// Take the tasks that aren't `going` out of the project, and from under the
/// parents that go with it.
fn let_go_of_other_tasks(
    tasks: &mut [Task],
    project_id: &str,
    going: &HashMap<String, bool>,
    now: &str,
) -> ChangeSet {
    let mut changes = ChangeSet::default();
    let is_in = |task: &Task| task.project_id.as_deref() == Some(project_id);
    for task in tasks.iter_mut().filter(|t| !going.contains_key(&t.id)) {
        let parent = task.parent_id.as_ref().and_then(|id| going.get(id));
        if parent.is_none() && !is_in(task) {
            continue;
        }
        if let Some(of_template) = parent {
            task.parent_id = None;
            // A checklist row that outlives its template is an ordinary task.
            if *of_template && task.recurrence.is_none() {
                task.is_template = false;
            }
        }
        if is_in(task) {
            task.project_id = None;
            task.project_name = None;
        }
        task.updated_at = Some(now.to_string());
        changes.updated_task(task);
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::super::tests::{NOW, area, project, task};
    use super::*;

    fn trashed(mut t: Task, batch: &str) -> Task {
        t.is_trashed = true;
        t.trashed_at = Some(NOW.to_string());
        t.trashed_batch_id = Some(batch.to_string());
        t
    }

    #[test]
    fn a_project_deleted_for_good_lets_go_of_the_tasks_that_are_not_in_the_trash() {
        let in_project = |id: &str| Task {
            project_id: Some("p".into()),
            project_name: Some("p".into()),
            is_in_someday_maybe: true,
            ..task(id)
        };
        let mut gone = project("p", None);
        gone.is_trashed = true;
        gone.trashed_batch_id = Some("b".into());
        let mut workspace = WorkspaceData {
            projects: vec![gone],
            tasks: vec![
                in_project("live"),
                trashed(in_project("trashed"), "b"),
                trashed(task("no project id"), "b"),
                trashed(task("another's"), "a"),
                trashed(in_project("earlier"), "a"),
                Task {
                    parent_id: Some("trashed".into()),
                    ..in_project("child")
                },
            ],
            ..WorkspaceData::default()
        };
        let target = TrashEntity::Project("p".into());
        let changes = delete_trashed(&mut workspace, &target, NOW).unwrap();
        assert_eq!(changes.deleted_task_ids, ["trashed", "no project id"]);
        assert_eq!(changes.deleted_project_ids, ["p"]);
        let other = workspace.tasks.iter().position(|t| t.id == "another's");
        assert!(workspace.tasks.remove(other.unwrap()).is_trashed);
        for kept in [&workspace.tasks, &changes.updated_tasks] {
            let ids: Vec<&str> = kept.iter().map(|t| t.id.as_str()).collect();
            assert_eq!(ids, ["live", "earlier", "child"]);
            for task in kept {
                assert!(task.project_id.is_none() && task.project_name.is_none());
                assert!(task.parent_id.is_none());
                assert!(task.is_in_someday_maybe, "its list stays");
                assert_eq!(task.is_trashed, task.id == "earlier");
            }
        }
    }

    #[test]
    fn trash_task_carries_its_subtree_under_one_batch() {
        let mut tasks = vec![
            task("root"),
            Task {
                parent_id: Some("root".into()),
                ..task("child")
            },
            Task {
                parent_id: Some("child".into()),
                ..task("grandchild")
            },
            task("bystander"),
        ];

        let changes = trash_task(&mut tasks, "root", "batch-1", NOW);

        assert_eq!(changes.updated_tasks.len(), 3);
        for id in ["root", "child", "grandchild"] {
            let t = tasks.iter().find(|t| t.id == id).unwrap();
            assert!(t.is_trashed, "{id} trashed");
            assert_eq!(t.trashed_batch_id.as_deref(), Some("batch-1"));
            assert_eq!(t.trashed_at.as_deref(), Some(NOW), "provisional stamp");
            assert_eq!(t.updated_at.as_deref(), Some(NOW));
        }
        assert!(!tasks[3].is_trashed);
        // Queued as an update, never a delete.
        assert!(changes.deleted_task_ids.is_empty());
    }

    #[test]
    fn trash_subtask_alone_leaves_parent_live() {
        let mut tasks = vec![
            task("root"),
            Task {
                parent_id: Some("root".into()),
                ..task("child")
            },
        ];
        let changes = trash_task(&mut tasks, "child", "batch-1", NOW);
        assert_eq!(changes.updated_tasks.len(), 1);
        assert!(!tasks[0].is_trashed);
        assert!(tasks[1].is_trashed);
        assert_eq!(
            tasks[1].parent_id.as_deref(),
            Some("root"),
            "parent link kept"
        );
    }

    #[test]
    fn trash_task_refuses_headers_and_already_trashed_rows() {
        let mut tasks = vec![
            Task {
                task_type: Some(crate::models::TaskType::Header),
                ..task("h")
            },
            trashed(task("gone"), "old"),
        ];
        assert!(trash_task(&mut tasks, "h", "b", NOW).is_empty());
        assert!(trash_task(&mut tasks, "gone", "b", NOW).is_empty());
        assert_eq!(tasks[1].trashed_batch_id.as_deref(), Some("old"));
    }

    #[test]
    fn trash_project_cascade_shares_one_batch_with_its_tasks() {
        let mut projects = vec![project("p1", Some("a1")), project("p2", None)];
        let mut tasks = vec![
            Task {
                project_id: Some("p1".into()),
                ..task("t1")
            },
            Task {
                project_id: Some("p1".into()),
                parent_id: Some("t1".into()),
                ..task("t1-child")
            },
            Task {
                project_id: Some("p2".into()),
                ..task("other")
            },
        ];

        let changes = trash_project(
            &mut projects,
            &mut tasks,
            "p1",
            DeleteProjectMode::Cascade,
            "batch-p",
            NOW,
        );

        assert!(projects[0].is_trashed);
        assert_eq!(projects[0].trashed_batch_id.as_deref(), Some("batch-p"));
        assert!(tasks[0].is_trashed && tasks[1].is_trashed);
        assert_eq!(tasks[0].trashed_batch_id.as_deref(), Some("batch-p"));
        assert!(!tasks[2].is_trashed);
        assert_eq!(changes.updated_tasks.len(), 2);
        assert_eq!(changes.updated_projects.len(), 1);
        assert!(changes.deleted_project_ids.is_empty());
    }

    #[test]
    fn trash_project_move_out_relocates_tasks_and_trashes_project_alone() {
        let mut projects = vec![project("p1", Some("a1")), project("p2", Some("a2"))];
        let mut tasks = vec![Task {
            project_id: Some("p1".into()),
            area_id: Some("a1".into()),
            ..task("t1")
        }];

        let changes = trash_project(
            &mut projects,
            &mut tasks,
            "p1",
            DeleteProjectMode::MoveTasksThenDelete(LocationTarget::Project("p2".into())),
            "batch-p",
            NOW,
        );

        assert!(projects[0].is_trashed);
        assert!(!tasks[0].is_trashed);
        assert_eq!(tasks[0].project_id.as_deref(), Some("p2"));
        assert_eq!(tasks[0].area_id.as_deref(), Some("a2"));
        assert_eq!(changes.updated_tasks.len(), 1);
        assert_eq!(changes.updated_projects.len(), 1);
    }

    #[test]
    fn move_out_to_inbox_sends_roots_to_inbox_and_children_follow() {
        let mut projects = vec![project("p1", Some("a1"))];
        let mut tasks = vec![
            Task {
                project_id: Some("p1".into()),
                area_id: Some("a1".into()),
                is_anytime: true,
                ..task("root")
            },
            Task {
                project_id: Some("p1".into()),
                area_id: Some("a1".into()),
                parent_id: Some("root".into()),
                ..task("kid")
            },
        ];
        trash_project(
            &mut projects,
            &mut tasks,
            "p1",
            DeleteProjectMode::MoveTasksThenDelete(LocationTarget::Inbox),
            "batch-p",
            NOW,
        );
        assert!(tasks[0].is_in_inbox && tasks[0].project_id.is_none());
        let kid = &tasks[1];
        assert_eq!(kid.parent_id.as_deref(), Some("root"), "stays nested");
        assert!(kid.project_id.is_none() && kid.area_id.is_none());
        assert!(!kid.is_in_inbox, "the child inherits; no own Inbox flag");
    }

    #[test]
    fn restore_single_clears_trash_fields_and_keeps_everything_else() {
        let mut projects = vec![];
        let mut tasks = vec![trashed(
            Task {
                order: Some("0|hz".into()),
                is_flagged: true,
                is_in_today: true,
                ..task("t1")
            },
            "b",
        )];
        let (changes, notes) = restore_entities(
            &[],
            &mut projects,
            &mut tasks,
            &[TrashEntity::Task("t1".into())],
            NOW,
        );
        assert!(notes.is_empty());
        assert_eq!(changes.updated_tasks.len(), 1);
        let t = &tasks[0];
        assert!(!t.is_trashed);
        assert!(t.trashed_at.is_none() && t.trashed_batch_id.is_none());
        assert_eq!(t.order.as_deref(), Some("0|hz"), "rank kept verbatim");
        assert!(t.is_flagged && t.is_in_today);
    }

    #[test]
    fn restore_child_alone_detaches_from_trashed_parent() {
        let mut tasks = vec![
            trashed(task("parent"), "b"),
            trashed(
                Task {
                    parent_id: Some("parent".into()),
                    ..task("child")
                },
                "b",
            ),
        ];
        let (_, notes) = restore_entities(
            &[],
            &mut [],
            &mut tasks,
            &[TrashEntity::Task("child".into())],
            NOW,
        );
        assert!(tasks[1].parent_id.is_none());
        assert!(tasks[0].is_trashed, "parent untouched");
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("top level"));
    }

    #[test]
    fn restore_checklist_row_alone_becomes_an_ordinary_task() {
        // IR-24: detached from its still-trashed template, a checklist row
        // keeping `isTemplate` would be a hidden orphan no list shows.
        let mut tasks = vec![
            trashed(
                Task {
                    is_template: true,
                    is_recurring: true,
                    ..task("series")
                },
                "b",
            ),
            trashed(
                Task {
                    parent_id: Some("series".into()),
                    is_template: true,
                    ..task("step")
                },
                "b",
            ),
        ];
        restore_entities(
            &[],
            &mut [],
            &mut tasks,
            &[TrashEntity::Task("step".into())],
            NOW,
        );
        assert!(tasks[1].parent_id.is_none());
        assert!(!tasks[1].is_template, "a visible ordinary task");
        assert!(
            tasks[0].is_template && tasks[0].is_trashed,
            "template untouched"
        );
    }

    #[test]
    fn restore_template_batch_keeps_its_checklist_rows() {
        let mut tasks = vec![
            trashed(
                Task {
                    is_template: true,
                    ..task("series")
                },
                "b",
            ),
            trashed(
                Task {
                    parent_id: Some("series".into()),
                    is_template: true,
                    ..task("step")
                },
                "b",
            ),
        ];
        restore_entities(
            &[],
            &mut [],
            &mut tasks,
            &[
                TrashEntity::Task("series".into()),
                TrashEntity::Task("step".into()),
            ],
            NOW,
        );
        assert_eq!(tasks[1].parent_id.as_deref(), Some("series"));
        assert!(tasks[1].is_template, "still the template's checklist row");
    }

    #[test]
    fn restore_task_alone_clears_trashed_project_but_keeps_area() {
        let mut projects = vec![Project {
            is_trashed: true,
            trashed_batch_id: Some("b".into()),
            ..project("p1", Some("a1"))
        }];
        let mut tasks = vec![trashed(
            Task {
                project_id: Some("p1".into()),
                area_id: Some("a1".into()),
                ..task("t1")
            },
            "b",
        )];
        let (_, notes) = restore_entities(
            &[area("a1")],
            &mut projects,
            &mut tasks,
            &[TrashEntity::Task("t1".into())],
            NOW,
        );
        assert!(tasks[0].project_id.is_none());
        assert_eq!(tasks[0].area_id.as_deref(), Some("a1"));
        assert!(projects[0].is_trashed);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("project"));
    }

    #[test]
    fn restoring_a_task_with_its_trashed_project_keeps_it_in_the_project_in_any_order() {
        let mut projects = vec![Project {
            is_trashed: true,
            trashed_batch_id: Some("b".into()),
            ..project("p1", Some("a1"))
        }];
        let mut tasks = vec![trashed(
            Task {
                project_id: Some("p1".into()),
                ..task("t1")
            },
            "b",
        )];
        // Task listed before its project: the project is still trashed when
        // the task is restored, but it is coming back in the same call.
        let (_, notes) = restore_entities(
            &[area("a1")],
            &mut projects,
            &mut tasks,
            &[
                TrashEntity::Task("t1".into()),
                TrashEntity::Project("p1".into()),
            ],
            NOW,
        );
        assert_eq!(tasks[0].project_id.as_deref(), Some("p1"));
        assert!(!projects[0].is_trashed);
        assert!(notes.is_empty(), "{notes:?}");
    }

    #[test]
    fn restore_project_with_missing_area_clears_area() {
        let mut projects = vec![Project {
            is_trashed: true,
            ..project("p1", Some("gone-area"))
        }];
        let (changes, notes) = restore_entities(
            &[area("other")],
            &mut projects,
            &mut [],
            &[TrashEntity::Project("p1".into())],
            NOW,
        );
        assert!(!projects[0].is_trashed);
        assert!(projects[0].area_id.is_none());
        assert_eq!(changes.updated_projects.len(), 1);
        assert_eq!(notes.len(), 1);
    }

    #[test]
    fn restore_batch_restores_every_member_with_no_corrections() {
        let mut projects = vec![Project {
            is_trashed: true,
            trashed_batch_id: Some("b".into()),
            ..project("p1", Some("a1"))
        }];
        let mut tasks = vec![
            trashed(
                Task {
                    project_id: Some("p1".into()),
                    ..task("t1")
                },
                "b",
            ),
            trashed(
                Task {
                    project_id: Some("p1".into()),
                    parent_id: Some("t1".into()),
                    ..task("t1-child")
                },
                "b",
            ),
            trashed(task("other-batch"), "z"),
        ];
        let (changes, notes) = restore_batch(&[area("a1")], &mut projects, &mut tasks, "b", NOW);
        assert!(notes.is_empty(), "whole batch restored together: {notes:?}");
        assert_eq!(changes.updated_projects.len(), 1);
        assert_eq!(changes.updated_tasks.len(), 2);
        assert!(!projects[0].is_trashed);
        assert!(!tasks[0].is_trashed && !tasks[1].is_trashed);
        assert_eq!(tasks[1].parent_id.as_deref(), Some("t1"));
        assert_eq!(tasks[0].project_id.as_deref(), Some("p1"));
        assert!(tasks[2].is_trashed, "other batch untouched");
    }

    #[test]
    fn trash_then_restore_never_touches_order() {
        let mut tasks = vec![
            Task {
                order: Some("0|a".into()),
                ..task("t1")
            },
            Task {
                order: Some("0|b".into()),
                ..task("t2")
            },
        ];
        trash_task(&mut tasks, "t1", "b", NOW);
        restore_entities(
            &[],
            &mut [],
            &mut tasks,
            &[TrashEntity::Task("t1".into())],
            NOW,
        );
        assert_eq!(tasks[0].order.as_deref(), Some("0|a"));
        assert_eq!(tasks[1].order.as_deref(), Some("0|b"));
    }
}
