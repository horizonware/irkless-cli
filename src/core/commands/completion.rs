//! Completion writes (`cli-subtasks` *Subtask Completion Mirror* and *Parent
//! Completion Choice*; web `task-completion.ts`, `useCompleteTasks.ts`).
//! Split out of `commands.rs` (size budget).
//!
//! - `toggle_completion` flips one row. A subtask event is mirrored onto its
//!   parent afterwards by `apply_completion_mirror`, which the runtime runs
//!   on every persisted `ChangeSet` against the store's pre-image — so every
//!   subtask writer (toggle, capture, nest, detach, trash, restore, delete,
//!   edit) gets the mirror in the same `ChangeSet`: one undo, one push.
//! - `complete_parent` is the parent-side cascade chosen in the completion
//!   modal. Its outcome is already decided, so it runs no mirror (the loop
//!   guard); the runtime's mirror pass over it finds nothing to change.
//! - Write order is push order (`SyncMetadata::write_seq`). The server
//!   cascades completion to every child still attached when a parent's
//!   `isCompleted: true` arrives, and stamps its own `completedAt`. Moved-out
//!   and trashed subtasks are therefore written **before** the parent. For
//!   "complete all" the parent is written **first**: the server's cascade then
//!   stamps the children in the parent's own flush, so the Logbook's cascade
//!   marker (`completedAt` equal to the parent's) survives the round trip.

use super::ChangeSet;
use super::trash::trash_task;
use crate::core::gtd::{self, GtdStatus};
use crate::core::rank::sets::rank_rows;
use crate::core::rank::{Slot, compare_by_rank, service};
use crate::core::subtasks::{completion_mirror, live_subtasks};
use crate::models::Task;

/// The outcome picked in the parent completion modal (`Esc` writes nothing,
/// so it has no variant).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ParentCompletion {
    /// Complete every open subtask with the parent's exact `completed_at`.
    CompleteAll,
    /// Detach the open subtasks to the top level with this status (the one a
    /// task created in the current view gets), after the parent's block.
    MoveOpenOut(GtdStatus),
    /// Move the open subtasks to Trash under one batch id.
    TrashOpen { batch_id: String },
}

fn set_completed(task: &mut Task, done: bool, now: &str) {
    task.is_completed = done;
    task.completed_at = done.then(|| now.to_string());
    task.updated_at = Some(now.to_string());
}

pub(crate) fn toggle_completion(tasks: &mut [Task], task_id: &str, now: &str) -> ChangeSet {
    let mut changes = ChangeSet::default();
    if let Some(task) = tasks.iter_mut().find(|t| t.id == task_id) {
        let done = !task.is_completed;
        set_completed(task, done, now);
        changes.updated_task(task);
    }
    changes
}

/// Does completing `task_id` need the parent completion choice first? True
/// for an open task with at least one open live subtask.
pub(crate) fn needs_completion_choice(tasks: &[Task], task_id: &str) -> bool {
    tasks.iter().any(|t| t.id == task_id && !t.is_completed)
        && live_subtasks(tasks, task_id).any(|t| !t.is_completed)
}

/// The open live subtasks of `parent_id`, in display order.
fn open_subtask_ids(tasks: &[Task], parent_id: &str) -> Vec<String> {
    let mut open: Vec<&Task> = live_subtasks(tasks, parent_id)
        .filter(|t| !t.is_completed)
        .collect();
    open.sort_by(compare_by_rank);
    open.into_iter().map(|t| t.id.clone()).collect()
}

/// Complete an open parent with the chosen outcome for its open subtasks, as
/// one `ChangeSet` (see the module doc for the write order). Completed
/// subtasks stay under the parent and log with it. No-op on an unknown or
/// already completed parent.
pub(crate) fn complete_parent(
    tasks: &mut [Task],
    parent_id: &str,
    choice: &ParentCompletion,
    now: &str,
) -> ChangeSet {
    let mut changes = ChangeSet::default();
    if !tasks.iter().any(|t| t.id == parent_id && !t.is_completed) {
        return changes;
    }
    let open = open_subtask_ids(tasks, parent_id);
    let complete_parent = |tasks: &mut [Task], changes: &mut ChangeSet| {
        if let Some(parent) = tasks.iter_mut().find(|t| t.id == parent_id) {
            set_completed(parent, true, now);
            changes.record_task(parent);
        }
    };
    match choice {
        ParentCompletion::CompleteAll => {
            complete_parent(tasks, &mut changes);
            for task in tasks.iter_mut().filter(|t| open.contains(&t.id)) {
                // `now` is the parent's `completed_at`, byte for byte.
                set_completed(task, true, now);
                changes.record_task(task);
            }
        }
        ParentCompletion::MoveOpenOut(status) => {
            let rows = rank_rows(tasks.iter());
            let slot = Slot::Root {
                before_id: Some(parent_id.to_string()),
                after_id: None,
            };
            let ranks = service::ranks_for_slot(&rows, &slot, open.len(), &open);
            for (id, rank) in open.iter().zip(ranks) {
                if let Some(task) = tasks.iter_mut().find(|t| &t.id == id) {
                    task.parent_id = None;
                    gtd::apply_status(task, *status);
                    task.order = Some(rank);
                    task.updated_at = Some(now.to_string());
                    changes.record_task(task);
                }
            }
            complete_parent(tasks, &mut changes);
        }
        ParentCompletion::TrashOpen { batch_id } => {
            for id in &open {
                changes.merge(trash_task(tasks, id, batch_id, now));
            }
            complete_parent(tasks, &mut changes);
        }
    }
    changes
}

/// Parents whose completion may have to follow a subtask event in
/// `changes`: a subtask created, deleted, moved between parents (nest,
/// detach), completed / re-opened, or trashed / restored — plus a task
/// switched from `independent` back to mirror, which re-evaluates itself.
/// `before` is the pre-image of the write.
fn mirror_candidates(before: &[Task], changes: &ChangeSet) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    let mut add = |id: Option<&String>| {
        if let Some(id) = id
            && !ids.contains(id)
        {
            ids.push(id.clone());
        }
    };
    let find = |id: &str| before.iter().find(|t| t.id == id);
    for task in &changes.added_tasks {
        add(task.parent_id.as_ref());
    }
    for task in &changes.updated_tasks {
        let Some(old) = find(&task.id) else {
            add(task.parent_id.as_ref());
            continue;
        };
        if old.parent_id != task.parent_id {
            add(old.parent_id.as_ref());
            add(task.parent_id.as_ref());
        } else if old.is_completed != task.is_completed || old.is_trashed != task.is_trashed {
            add(task.parent_id.as_ref());
        }
        if old.is_completion_independent() && !task.is_completion_independent() {
            add(Some(&task.id));
        }
    }
    for id in &changes.deleted_task_ids {
        add(find(id).and_then(|old| old.parent_id.as_ref()));
    }
    ids
}

/// The mirror post-step: every parent touched by a subtask event in
/// `changes` follows its live subtasks (`completion_mirror`). `tasks` is the
/// post-write task set the `ChangeSet` was built on; each parent write is
/// appended **after** the subtask writes, so they reach the server first.
pub(crate) fn apply_completion_mirror(
    before: &[Task],
    tasks: &mut [Task],
    changes: &mut ChangeSet,
    now: &str,
) {
    for parent_id in mirror_candidates(before, changes) {
        let Some(done) = completion_mirror(tasks, &parent_id) else {
            continue;
        };
        if let Some(parent) = tasks.iter_mut().find(|t| t.id == parent_id) {
            set_completed(parent, done, now);
            changes.record_task_last(parent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::commands::tests::task;
    use crate::core::commands::{GtdFlag, set_gtd_flag, trash_task};

    const NOW: &str = "2026-09-14T12:00:00Z";

    fn child(id: &str, parent: &str, order: &str, done: bool) -> Task {
        Task {
            parent_id: Some(parent.to_string()),
            order: Some(order.to_string()),
            is_completed: done,
            project_id: Some("proj".to_string()),
            ..task(id)
        }
    }

    /// Parent `p` (rank `0|h`) with children `a`, `b` (open unless listed
    /// in `done`) and a later root `r`.
    fn family(done: &[&str]) -> Vec<Task> {
        vec![
            Task {
                order: Some("0|h".to_string()),
                project_id: Some("proj".to_string()),
                ..task("p")
            },
            child("a", "p", "0|i", done.contains(&"a")),
            child("b", "p", "0|j", done.contains(&"b")),
            Task {
                order: Some("0|t".to_string()),
                ..task("r")
            },
        ]
    }

    fn get<'a>(tasks: &'a [Task], id: &str) -> &'a Task {
        tasks.iter().find(|t| t.id == id).unwrap()
    }

    /// Run a builder the way the runtime does: build on a copy, then mirror.
    fn run(tasks: &mut Vec<Task>, build: impl FnOnce(&mut Vec<Task>) -> ChangeSet) -> ChangeSet {
        let before = tasks.clone();
        let mut changes = build(tasks);
        apply_completion_mirror(&before, tasks, &mut changes, NOW);
        changes
    }

    fn ids(changes: &ChangeSet) -> Vec<&str> {
        changes
            .updated_tasks
            .iter()
            .map(|t| t.id.as_str())
            .collect()
    }

    #[test]
    fn completing_the_last_open_subtask_completes_the_parent_after_it() {
        let mut tasks = family(&["a"]);
        let changes = run(&mut tasks, |t| toggle_completion(t, "b", NOW));
        assert!(get(&tasks, "p").is_completed);
        assert_eq!(get(&tasks, "p").completed_at.as_deref(), Some(NOW));
        assert_eq!(ids(&changes), ["b", "p"], "subtask first, then its parent");
    }

    #[test]
    fn an_open_sibling_keeps_the_parent_open() {
        let mut tasks = family(&[]);
        let changes = run(&mut tasks, |t| toggle_completion(t, "a", NOW));
        assert!(!get(&tasks, "p").is_completed);
        assert_eq!(ids(&changes), ["a"]);
    }

    #[test]
    fn reopening_a_subtask_reopens_the_parent_and_clears_its_time() {
        let mut tasks = family(&["a", "b"]);
        tasks[0].is_completed = true;
        tasks[0].completed_at = Some("2026-09-01T00:00:00Z".to_string());
        run(&mut tasks, |t| toggle_completion(t, "a", NOW));
        assert!(!get(&tasks, "p").is_completed);
        assert_eq!(get(&tasks, "p").completed_at, None);
    }

    #[test]
    fn removing_the_last_open_subtask_completes_the_parent() {
        // Trash, detach (Inbox) and delete each remove the only open child
        // while a completed sibling remains.
        let mut trashed = family(&["a"]);
        run(&mut trashed, |t| trash_task(t, "b", "batch", NOW));
        assert!(get(&trashed, "p").is_completed, "trash");

        let mut detached = family(&["a"]);
        run(&mut detached, |t| {
            set_gtd_flag(t, "b", GtdFlag::Inbox, NOW, None)
        });
        assert!(get(&detached, "p").is_completed, "detach");

        let mut deleted = family(&["a"]);
        run(&mut deleted, |t| super::super::delete_task(t, "b"));
        assert!(get(&deleted, "p").is_completed, "delete");
    }

    #[test]
    fn an_incomplete_subtask_arriving_reopens_the_parent() {
        let mut tasks = family(&["a", "b"]);
        tasks[0].is_completed = true;
        let arriving = child("new", "p", "0|k", false);
        run(&mut tasks, |t| {
            t.push(arriving.clone());
            ChangeSet {
                added_tasks: vec![arriving],
                ..ChangeSet::default()
            }
        });
        assert!(!get(&tasks, "p").is_completed);
    }

    #[test]
    fn removing_the_last_remaining_subtask_keeps_the_parents_state() {
        let mut tasks = family(&[]);
        tasks.retain(|t| t.id != "b");
        run(&mut tasks, |t| {
            set_gtd_flag(t, "a", GtdFlag::Inbox, NOW, None)
        });
        assert!(
            !get(&tasks, "p").is_completed,
            "no live children: state kept"
        );
    }

    #[test]
    fn uncompleting_a_parent_leaves_its_subtasks() {
        let mut tasks = family(&["a", "b"]);
        tasks[0].is_completed = true;
        let changes = run(&mut tasks, |t| toggle_completion(t, "p", NOW));
        assert!(
            !get(&tasks, "p").is_completed,
            "K3: the user's override holds"
        );
        assert!(get(&tasks, "a").is_completed && get(&tasks, "b").is_completed);
        assert_eq!(ids(&changes), ["p"]);
    }

    #[test]
    fn an_independent_parent_ignores_subtask_events() {
        let mut tasks = family(&["a"]);
        tasks[0].options = Some(serde_json::json!({"subtaskCompletion": "independent"}));
        run(&mut tasks, |t| toggle_completion(t, "b", NOW));
        assert!(!get(&tasks, "p").is_completed);
    }

    #[test]
    fn a_logged_parent_is_never_mirrored() {
        let mut tasks = family(&["a", "b"]);
        tasks[0].is_completed = true;
        tasks[0].is_logged = true;
        run(&mut tasks, |t| toggle_completion(t, "a", NOW));
        assert!(get(&tasks, "p").is_completed);
    }

    #[test]
    fn switching_back_to_mirror_re_evaluates_the_parent() {
        let mut tasks = family(&["a", "b"]);
        tasks[0].options = Some(serde_json::json!({"subtaskCompletion": "independent"}));
        let changes = run(&mut tasks, |t| {
            let p = t.iter_mut().find(|t| t.id == "p").unwrap();
            p.set_completion_independent(false);
            let mut changes = ChangeSet::default();
            changes.updated_task(p);
            changes
        });
        assert!(get(&tasks, "p").is_completed);
        assert_eq!(ids(&changes), ["p"], "one entry for the parent");
    }

    #[test]
    fn needs_a_choice_only_for_an_open_parent_with_open_subtasks() {
        assert!(needs_completion_choice(&family(&["a"]), "p"));
        assert!(!needs_completion_choice(&family(&["a", "b"]), "p"));
        assert!(!needs_completion_choice(&family(&[]), "a"), "a subtask");
        let mut done = family(&[]);
        done[0].is_completed = true;
        assert!(
            !needs_completion_choice(&done, "p"),
            "un-completing never asks"
        );
        let mut trashed = family(&["a"]);
        trashed[2].is_trashed = true;
        assert!(
            !needs_completion_choice(&trashed, "p"),
            "trashed children ignored"
        );
    }

    #[test]
    fn complete_all_gives_the_children_the_parents_exact_time_parent_first() {
        let mut tasks = family(&["a"]);
        tasks[1].completed_at = Some("2026-09-01T00:00:00Z".to_string());
        let changes = run(&mut tasks, |t| {
            complete_parent(t, "p", &ParentCompletion::CompleteAll, NOW)
        });
        assert!(get(&tasks, "p").is_completed && get(&tasks, "b").is_completed);
        assert_eq!(get(&tasks, "b").completed_at, get(&tasks, "p").completed_at);
        assert_eq!(
            get(&tasks, "a").completed_at.as_deref(),
            Some("2026-09-01T00:00:00Z"),
            "an already completed child keeps its own time"
        );
        assert_eq!(ids(&changes), ["p", "b"]);
    }

    #[test]
    fn move_open_out_detaches_after_the_block_then_completes_the_parent() {
        let mut tasks = family(&["a"]);
        tasks.push(child("c", "p", "0|k", false));
        let changes = run(&mut tasks, |t| {
            complete_parent(
                t,
                "p",
                &ParentCompletion::MoveOpenOut(GtdStatus::Anytime),
                NOW,
            )
        });
        assert_eq!(
            ids(&changes),
            ["b", "c", "p"],
            "moved subtasks before the parent"
        );
        let (a, b, c) = (get(&tasks, "a"), get(&tasks, "b"), get(&tasks, "c"));
        assert_eq!(a.parent_id.as_deref(), Some("p"), "completed child stays");
        for moved in [b, c] {
            assert_eq!(moved.parent_id, None);
            assert!(!moved.is_completed && moved.is_anytime);
            assert_eq!(moved.project_id.as_deref(), Some("proj"), "container kept");
        }
        let rank = |t: &Task| t.order.clone().unwrap();
        assert!(
            rank(a) < rank(b) && rank(b) < rank(c),
            "after the block, order kept"
        );
        assert!(rank(c) < rank(get(&tasks, "r")));
        assert!(get(&tasks, "p").is_completed);
    }

    #[test]
    fn trash_open_trashes_under_one_batch_then_completes_the_parent() {
        let mut tasks = family(&["a"]);
        tasks.push(child("c", "p", "0|k", false));
        let choice = ParentCompletion::TrashOpen {
            batch_id: "batch-1".to_string(),
        };
        let changes = run(&mut tasks, |t| complete_parent(t, "p", &choice, NOW));
        assert_eq!(ids(&changes), ["b", "c", "p"]);
        for id in ["b", "c"] {
            let t = get(&tasks, id);
            assert!(t.is_trashed && !t.is_completed);
            assert_eq!(t.trashed_batch_id.as_deref(), Some("batch-1"));
        }
        assert!(!get(&tasks, "a").is_trashed);
        assert!(get(&tasks, "p").is_completed);
    }

    #[test]
    fn an_independent_parent_still_cascades() {
        let mut tasks = family(&[]);
        tasks[0].options = Some(serde_json::json!({"subtaskCompletion": "independent"}));
        run(&mut tasks, |t| {
            complete_parent(t, "p", &ParentCompletion::CompleteAll, NOW)
        });
        assert!(tasks.iter().all(|t| t.id == "r" || t.is_completed));
    }

    #[test]
    fn complete_parent_is_a_no_op_on_a_completed_parent() {
        let mut tasks = family(&[]);
        tasks[0].is_completed = true;
        let changes = complete_parent(&mut tasks, "p", &ParentCompletion::CompleteAll, NOW);
        assert!(changes.is_empty());
    }
}
