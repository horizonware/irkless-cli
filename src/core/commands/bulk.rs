//! Bulk actions on a multi-selection (openspec `add-cli-multi-select`). Each
//! action runs the single-row command over every target against one shared
//! workspace and merges the results: one `ChangeSet`, one undo entry, one push
//! batch. Mirrors, follow-ups, GTD exclusivity and rank rules stay those of
//! the single-row commands.
//!
//! Mixed selections follow one rule (design D4): complete and flag set the
//! state on every target when any lacks it, else clear it on all; a tag is
//! removed from all when all carry it, else added where missing.

use super::{
    ChangeSet, GtdFlag, LocationTarget, ParentCompletion, complete_parent, delete_header,
    move_task, needs_completion_choice, set_gtd_flag, toggle_completion, toggle_flag, trash_task,
    update_task_tags,
};
use crate::core::workspace::WorkspaceData;
use crate::models::{Tag, Task};

#[derive(Debug, Clone)]
pub(crate) enum BulkAction {
    /// Complete all (when any is open) or reopen all. `parents` answers the
    /// Parent Completion Choice once for every open parent in the batch.
    Complete {
        parents: Option<ParentCompletion>,
    },
    Flag,
    /// One trash gesture: one batch id.
    Trash {
        batch_id: String,
    },
    Move(LocationTarget),
    Gtd(GtdFlag),
    /// Each tag toggles uniformly across the targets, in one change.
    ToggleTags(Vec<Tag>),
}

impl BulkAction {
    /// Whether a target whose parent is also a target is left to its parent
    /// (design D5): the parent's move, status, trash or completion covers it.
    const fn parent_covers_children(&self) -> bool {
        matches!(
            self,
            Self::Complete { .. } | Self::Trash { .. } | Self::Move(_) | Self::Gtd(_)
        )
    }

    /// Headers take part only in a trash (where they are deleted outright).
    const fn includes_headers(&self) -> bool {
        matches!(self, Self::Trash { .. })
    }
}

/// The targets an action applies to, in the given (display) order.
fn effective_targets(tasks: &[Task], ids: &[String], action: &BulkAction) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(ids.len());
    for id in ids {
        let Some(task) = tasks.iter().find(|t| &t.id == id) else {
            continue;
        };
        if out.contains(id) || (task.is_header() && !action.includes_headers()) {
            continue;
        }
        if action.parent_covers_children()
            && task.parent_id.as_ref().is_some_and(|p| ids.contains(p))
        {
            continue;
        }
        out.push(id.clone());
    }
    out
}

/// Does completing this batch need the Parent Completion Choice? Only when
/// the batch completes (some target is open) and an open target has open
/// subtasks.
pub(crate) fn bulk_needs_completion_choice(tasks: &[Task], ids: &[String]) -> bool {
    let targets = effective_targets(tasks, ids, &BulkAction::Complete { parents: None });
    let open = |id: &String| tasks.iter().any(|t| &t.id == id && !t.is_completed);
    targets.iter().any(open) && targets.iter().any(|id| needs_completion_choice(tasks, id))
}

/// All targets carry `tag` → remove it from all; else add it where missing.
fn toggle_tag_uniformly(
    tasks: &mut [Task],
    targets: &[String],
    tag: &Tag,
    now: &str,
    changes: &mut ChangeSet,
) {
    let carries = |t: &Task| t.tags.iter().any(|x| x.id == tag.id);
    let removing = targets
        .iter()
        .all(|id| tasks.iter().any(|t| &t.id == id && carries(t)));
    for id in targets {
        let Some(task) = tasks.iter().find(|t| &t.id == id) else {
            continue;
        };
        let next: Vec<Tag> = if removing {
            task.tags
                .iter()
                .filter(|x| x.id != tag.id)
                .cloned()
                .collect()
        } else if carries(task) {
            continue;
        } else {
            task.tags.iter().cloned().chain([tag.clone()]).collect()
        };
        changes.merge(update_task_tags(tasks, id, next, now));
    }
}

/// Apply `action` to every target in `ids` (display order) as one change.
pub(crate) fn apply_bulk(
    ws: &mut WorkspaceData,
    ids: &[String],
    action: &BulkAction,
    now: &str,
    since: Option<chrono::NaiveDate>,
) -> ChangeSet {
    let targets = effective_targets(&ws.tasks, ids, action);
    let mut changes = ChangeSet::default();
    let has = |tasks: &[Task], id: &str, test: fn(&Task) -> bool| {
        tasks.iter().any(|t| t.id == id && test(t))
    };
    match action {
        BulkAction::Complete { parents } => {
            let completing = targets
                .iter()
                .any(|id| has(&ws.tasks, id, |t| !t.is_completed));
            for id in &targets {
                let done = has(&ws.tasks, id, |t| t.is_completed);
                if completing && done || !completing && !done {
                    continue;
                }
                let step = match parents {
                    Some(choice) if completing && needs_completion_choice(&ws.tasks, id) => {
                        complete_parent(&mut ws.tasks, id, choice, now)
                    }
                    // An open parent without an answer is not completed blind.
                    None if completing && needs_completion_choice(&ws.tasks, id) => continue,
                    _ => toggle_completion(&mut ws.tasks, id, now),
                };
                changes.merge(step);
            }
        }
        BulkAction::Flag => {
            let flagging = targets
                .iter()
                .any(|id| has(&ws.tasks, id, |t| !t.is_flagged));
            for id in &targets {
                if has(&ws.tasks, id, |t| t.is_flagged) != flagging {
                    changes.merge(toggle_flag(&mut ws.tasks, id, now));
                }
            }
        }
        BulkAction::Trash { batch_id } => {
            for id in &targets {
                if has(&ws.tasks, id, Task::is_header) {
                    changes.merge(delete_header(&mut ws.tasks, id));
                } else {
                    changes.merge(trash_task(&mut ws.tasks, id, batch_id, now));
                }
            }
        }
        BulkAction::Move(target) => {
            for id in &targets {
                changes.merge(move_task(
                    &ws.projects,
                    &mut ws.tasks,
                    id,
                    target,
                    now,
                    since,
                ));
            }
        }
        BulkAction::Gtd(flag) => {
            for id in &targets {
                changes.merge(set_gtd_flag(&mut ws.tasks, id, flag.clone(), now, since));
            }
        }
        BulkAction::ToggleTags(tags) => {
            for tag in tags {
                toggle_tag_uniformly(&mut ws.tasks, &targets, tag, now, &mut changes);
            }
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::commands::tests::{NOW, task};
    use crate::models::TaskType;

    fn ws(tasks: Vec<Task>) -> WorkspaceData {
        WorkspaceData {
            tasks,
            ..WorkspaceData::default()
        }
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    fn get<'a>(ws: &'a WorkspaceData, id: &str) -> &'a Task {
        ws.tasks.iter().find(|t| t.id == id).unwrap()
    }

    fn tag(id: &str) -> Tag {
        Tag {
            id: id.to_string(),
            name: id.to_string(),
            ..Tag::default()
        }
    }

    #[test]
    fn mixed_completion_completes_all() {
        let mut w = ws(vec![
            task("a"),
            Task {
                is_completed: true,
                ..task("b")
            },
        ]);
        let changes = apply_bulk(
            &mut w,
            &ids(&["a", "b"]),
            &BulkAction::Complete { parents: None },
            NOW,
            None,
        );
        assert!(get(&w, "a").is_completed && get(&w, "b").is_completed);
        assert_eq!(changes.updated_tasks.len(), 1, "the done one is untouched");
    }

    #[test]
    fn all_done_reopens_all() {
        let done = |id| Task {
            is_completed: true,
            ..task(id)
        };
        let mut w = ws(vec![done("a"), done("b")]);
        apply_bulk(
            &mut w,
            &ids(&["a", "b"]),
            &BulkAction::Complete { parents: None },
            NOW,
            None,
        );
        assert!(!get(&w, "a").is_completed && !get(&w, "b").is_completed);
    }

    #[test]
    fn open_parents_need_one_answer_for_the_batch() {
        let kid = |id: &str, parent: &str| Task {
            parent_id: Some(parent.to_string()),
            ..task(id)
        };
        let tasks = vec![task("p1"), kid("k1", "p1"), task("p2"), kid("k2", "p2")];
        assert!(bulk_needs_completion_choice(&tasks, &ids(&["p1", "p2"])));
        let mut w = ws(tasks.clone());
        let blind = apply_bulk(
            &mut w,
            &ids(&["p1", "p2"]),
            &BulkAction::Complete { parents: None },
            NOW,
            None,
        );
        assert!(blind.is_empty(), "never completes an open parent unasked");
        let mut w = ws(tasks);
        apply_bulk(
            &mut w,
            &ids(&["p1", "p2"]),
            &BulkAction::Complete {
                parents: Some(ParentCompletion::CompleteAll),
            },
            NOW,
            None,
        );
        assert!(
            ["p1", "k1", "p2", "k2"]
                .iter()
                .all(|id| get(&w, id).is_completed)
        );
    }

    #[test]
    fn mixed_flag_flags_all_and_all_flagged_unflags_all() {
        let mut w = ws(vec![
            task("a"),
            Task {
                is_flagged: true,
                ..task("b")
            },
        ]);
        apply_bulk(&mut w, &ids(&["a", "b"]), &BulkAction::Flag, NOW, None);
        assert!(get(&w, "a").is_flagged && get(&w, "b").is_flagged);
        apply_bulk(&mut w, &ids(&["a", "b"]), &BulkAction::Flag, NOW, None);
        assert!(!get(&w, "a").is_flagged && !get(&w, "b").is_flagged);
    }

    #[test]
    fn trash_uses_one_batch_and_deletes_headers() {
        let header = Task {
            task_type: Some(TaskType::Header),
            ..task("h")
        };
        let mut w = ws(vec![task("a"), task("b"), header]);
        let changes = apply_bulk(
            &mut w,
            &ids(&["a", "b", "h"]),
            &BulkAction::Trash {
                batch_id: "b1".to_string(),
            },
            NOW,
            None,
        );
        assert!(
            ["a", "b"]
                .iter()
                .all(|id| get(&w, id).trashed_batch_id.as_deref() == Some("b1"))
        );
        assert_eq!(changes.deleted_task_ids, ["h"]);
    }

    #[test]
    fn headers_are_skipped_by_everything_but_trash() {
        let header = Task {
            task_type: Some(TaskType::Header),
            ..task("h")
        };
        let mut w = ws(vec![header]);
        let changes = apply_bulk(&mut w, &ids(&["h"]), &BulkAction::Flag, NOW, None);
        assert!(changes.is_empty());
    }

    #[test]
    fn a_marked_subtask_moves_with_its_marked_parent() {
        let kid = Task {
            parent_id: Some("p".to_string()),
            ..task("k")
        };
        let mut w = ws(vec![task("p"), kid, task("solo")]);
        w.projects.push(crate::models::Project {
            id: "dest".to_string(),
            ..Default::default()
        });
        apply_bulk(
            &mut w,
            &ids(&["p", "k", "solo"]),
            &BulkAction::Move(LocationTarget::Project("dest".to_string())),
            NOW,
            None,
        );
        assert_eq!(get(&w, "k").parent_id.as_deref(), Some("p"), "still nested");
        assert!(
            ["p", "k", "solo"]
                .iter()
                .all(|id| get(&w, id).project_id.as_deref() == Some("dest"))
        );
    }

    #[test]
    fn inbox_on_a_marked_parent_and_subtask_keeps_the_subtask_nested() {
        // Alone, `m i` on a subtask detaches it; marked with its parent, the
        // parent's move covers it (design D5).
        let kid = Task {
            parent_id: Some("p".to_string()),
            ..task("k")
        };
        let mut w = ws(vec![task("p"), kid]);
        apply_bulk(
            &mut w,
            &ids(&["p", "k"]),
            &BulkAction::Gtd(GtdFlag::Inbox),
            NOW,
            None,
        );
        assert_eq!(get(&w, "k").parent_id.as_deref(), Some("p"));
        assert!(get(&w, "p").is_in_inbox);
    }

    #[test]
    fn gtd_sets_every_target() {
        let mut w = ws(vec![task("a"), task("b")]);
        apply_bulk(
            &mut w,
            &ids(&["a", "b"]),
            &BulkAction::Gtd(GtdFlag::Today),
            NOW,
            None,
        );
        assert!(get(&w, "a").is_in_today && get(&w, "b").is_in_today);
    }

    #[test]
    fn tag_toggle_is_uniform() {
        let tagged = Task {
            tags: vec![tag("home")],
            ..task("a")
        };
        let mut w = ws(vec![tagged, task("b")]);
        apply_bulk(
            &mut w,
            &ids(&["a", "b"]),
            &BulkAction::ToggleTags(vec![tag("home")]),
            NOW,
            None,
        );
        assert!(
            ["a", "b"]
                .iter()
                .all(|id| get(&w, id).tags.iter().filter(|t| t.id == "home").count() == 1)
        );
        apply_bulk(
            &mut w,
            &ids(&["a", "b"]),
            &BulkAction::ToggleTags(vec![tag("home")]),
            NOW,
            None,
        );
        assert!(["a", "b"].iter().all(|id| get(&w, id).tags.is_empty()));
    }
}
