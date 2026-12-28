//! Landing a computed change in the store.
//!
//! The change was computed from this window's copy of the workspace, which
//! another process may have overtaken. So of an updated row only the fields
//! this window changed are written, over the row that is stored now, all in
//! one step under the data lock.
//!
//! The pre-image is read from the **store** too, not from `App`: some UI flows
//! (notably drag-reorder in `commit_task_drag`) change `App` before they queue
//! the mutation, so an app-derived "before" would already hold the new values.

use anyhow::Context;
use std::collections::HashMap;

use super::StoreHandler;
use crate::app::feedback::Feedback;
use crate::app::mutation_outcome::{Landed, MutationContext, MutationOutcome, UndoRecord};
use crate::core::commands::{self, ChangeSet, follow_parents};
use crate::core::workspace::{WorkspaceData, WorkspaceKinds};
use crate::models::{Area, Plan, Project, Tag, Task};
use crate::own_changes;
use crate::runtime::mutations::Commit;
use crate::runtime::mutations::commit::settle;
use crate::store::{HasId, Store, StoredEntity};
use crate::undo;

/// What was written.
struct Written {
    record: UndoRecord,
    /// What to tell the user besides.
    feedback: Option<Feedback>,
}

impl StoreHandler {
    /// Persist and signal sync — after the subtask completion mirror
    /// (`cli-subtasks` *Subtask Completion Mirror*): any parent touched by a
    /// subtask event in the changes follows its live subtasks, judged against
    /// the store's pre-image and written in the same `ChangeSet` (one undo
    /// entry, one push, parent last). The outcome carries what to show.
    pub(super) async fn land(&self, ctx: &MutationContext, commit: Commit<'_>) -> MutationOutcome {
        self.write(ctx, commit, true).await
    }

    /// [`land`](Self::land) without the completion mirror.
    pub(super) async fn land_unmirrored(
        &self,
        ctx: &MutationContext,
        commit: Commit<'_>,
    ) -> MutationOutcome {
        self.write(ctx, commit, false).await
    }

    async fn write(
        &self,
        ctx: &MutationContext,
        mut commit: Commit<'_>,
        mirror: bool,
    ) -> MutationOutcome {
        if commit.changes.is_empty() {
            return MutationOutcome::default();
        }
        let written = {
            let store = self.store.lock().await;
            write_own(&store, &ctx.workspace, &mut commit, mirror)
        };
        let Written { record, feedback } = match written {
            Ok(written) => written,
            Err(e) => return MutationOutcome::save_failed(&e),
        };
        self.signal_change();
        MutationOutcome {
            landed: Some(Landed {
                workspace: commit.workspace,
                rebuild_sidebar: commit.rebuild_sidebar,
            }),
            undo: (commit.record_undo && !record.ops.is_empty()).then_some(record),
            feedback,
            ..MutationOutcome::default()
        }
    }

    /// Low-level write of a `ChangeSet` to the store (no undo recording):
    /// all of it or, on any failure, none of it (`store::Batch`).
    /// Undo/redo replay must NOT call this — replay writes snapshots
    /// directly so it is never re-recorded.
    pub(super) fn write_batch(store: &Store, changes: &ChangeSet) -> anyhow::Result<()> {
        let mut batch = store.batch();

        for task in &changes.added_tasks {
            Self::store_result("add task locally", batch.add(task.clone()))?;
        }
        for task in &changes.updated_tasks {
            let next = task.clone();
            Self::store_result(
                "update task locally",
                batch.update::<Task>(&task.id, |stored| *stored = next),
            )?;
        }
        for id in &changes.deleted_task_ids {
            Self::store_result("mark task deleted locally", batch.mark_deleted::<Task>(id))?;
        }

        for project in &changes.added_projects {
            Self::store_result("add project locally", batch.add(project.clone()))?;
        }
        for project in &changes.updated_projects {
            let next = project.clone();
            Self::store_result(
                "update project locally",
                batch.update::<Project>(&project.id, |stored| *stored = next),
            )?;
        }
        for id in &changes.deleted_project_ids {
            Self::store_result(
                "mark project deleted locally",
                batch.mark_deleted::<Project>(id),
            )?;
        }

        for area in &changes.added_areas {
            Self::store_result("add area locally", batch.add(area.clone()))?;
        }
        for area in &changes.updated_areas {
            let next = area.clone();
            Self::store_result(
                "update area locally",
                batch.update::<Area>(&area.id, |stored| {
                    // The cue is web-owned: keep the stored one, never a
                    // possibly stale copy from `App`.
                    let cue_color = stored.cue_color.take();
                    *stored = next;
                    stored.cue_color = cue_color;
                }),
            )?;
        }
        for id in &changes.deleted_area_ids {
            Self::store_result("mark area deleted locally", batch.mark_deleted::<Area>(id))?;
        }

        for tag in &changes.added_tags {
            Self::store_result("add tag locally", batch.add(tag.clone()))?;
        }
        for tag in &changes.updated_tags {
            let next = tag.clone();
            Self::store_result(
                "update tag locally",
                batch.update::<Tag>(&tag.id, |stored| *stored = next),
            )?;
        }
        for id in &changes.deleted_tag_ids {
            Self::store_result("mark tag deleted locally", batch.mark_deleted::<Tag>(id))?;
        }

        for plan in &changes.added_plans {
            Self::store_result("add plan locally", batch.add(plan.clone()))?;
        }
        for plan in &changes.updated_plans {
            let next = plan.clone();
            Self::store_result(
                "update plan locally",
                batch.update::<Plan>(&plan.id, |stored| *stored = next),
            )?;
        }
        Self::store_result("save the change locally", batch.commit())
    }
}

/// Settle `commit` against the stored rows and write it; its rows and
/// workspace become what is stored then. `base`: the workspace it was made
/// from.
fn write_own(
    store: &Store,
    base: &WorkspaceData,
    commit: &mut Commit<'_>,
    mirror: bool,
) -> anyhow::Result<Written> {
    let _held = store.hold()?;
    // The completion mirror and on-complete read every task.
    let needed = undo::preimage_kinds(&commit.changes);
    let typed = commands::typed_tag_ids(&commit.changes);
    let kinds = WorkspaceKinds {
        tasks: mirror || needed.tasks,
        tags: needed.tags || !typed.is_empty(),
        plans: needed.plans || !commit.changes.added_plans.is_empty(),
        ..needed
    };
    let before = store
        .load_workspace_kinds(kinds)
        .context("Failed to load workspace before persisting mutation")?;
    let (workspace, changes) = (&mut commit.workspace, &mut commit.changes);
    // `App` has the new rank before the drop is queued (of the carried rows
    // too), so comparing with it doesn't show the rank as changed.
    let always: &[&str] = if commit.is_reorder { &["order"] } else { &[] };
    let mut gone = 0;
    macro_rules! own {
        ($updated:ident, $rows:ident) => {
            gone += over_stored(
                &mut changes.$updated,
                &mut workspace.$rows,
                &base.$rows,
                &before.$rows,
                always,
            )?
        };
    }
    own!(updated_tasks, tasks);
    own!(updated_projects, projects);
    own!(updated_areas, areas);
    own!(updated_tags, tags);
    own!(updated_plans, plans);
    one_active_plan(&before.plans, workspace, changes);
    let now = chrono::Utc::now();
    commands::save_typed_tags(changes, &typed, &before.tags, &mut workspace.tags, now);
    commit.rebuild_sidebar |= !typed.is_empty();
    let now = now.to_rfc3339();
    // With this change in them.
    let mut stored = before.tasks.clone();
    put_in(&mut stored, changes);
    follow_parents(&before.tasks, &mut stored, changes, &now);
    put_in(&mut workspace.tasks, changes);
    let mut feedback = None;
    if mirror {
        // Judged by the tasks as they are stored: the last open subtask may
        // have been completed elsewhere just now.
        let mut shown = std::mem::replace(&mut workspace.tasks, stored);
        feedback = settle(&before.tasks, workspace, changes, &now).map(Feedback::Notice);
        put_in(&mut shown, changes);
        workspace.tasks = shown;
    }
    if gone > 0 {
        let what = match gone {
            1 => "1 item was".to_string(),
            n => format!("{n} items were"),
        };
        feedback = Some(Feedback::Gone(format!(
            "{what} deleted meanwhile in another window or on another device, so not changed"
        )));
    }

    let ops = undo::ops_from_changeset(&before, changes, commit.is_reorder);
    StoreHandler::write_batch(store, changes)?;
    Ok(Written {
        record: UndoRecord {
            label: commit.label.to_string(),
            ops,
        },
        feedback,
    })
}

/// The plan made active here takes the slot of whichever is stored as active:
/// another window may have chosen that one meanwhile.
fn one_active_plan(stored: &[Plan], workspace: &mut WorkspaceData, changes: &mut ChangeSet) {
    let written = || changes.updated_plans.iter().chain(&changes.added_plans);
    if !written().any(|plan| plan.is_active) {
        return;
    }
    let others = stored
        .iter()
        .filter(|plan| plan.is_active && !written().any(|own| own.id == plan.id));
    let others: Vec<Plan> = others
        .map(|plan| Plan {
            is_active: false,
            ..plan.clone()
        })
        .collect();
    for plan in &others {
        if let Some(shown) = workspace.plans.iter_mut().find(|p| p.id == plan.id) {
            shown.clone_from(plan);
        }
    }
    changes.updated_plans.extend(others);
}

/// Make the `changes` to tasks in `tasks`.
fn put_in(tasks: &mut Vec<Task>, changes: &ChangeSet) {
    let all = || changes.updated_tasks.iter().chain(&changes.added_tasks);
    let mut written: HashMap<&str, &Task> = all().map(|t| (t.id(), t)).collect();
    for task in tasks.iter_mut() {
        if let Some(written) = written.remove(task.id()) {
            task.clone_from(written);
        }
    }
    tasks.extend(all().filter(|t| written.contains_key(t.id())).cloned());
    if !changes.deleted_task_ids.is_empty() {
        tasks.retain(|task| !changes.deleted_task_ids.contains(&task.id));
    }
}

/// Turn each of the `updated` rows into the `stored` one with this window's
/// changes, in `shown` too. Returns how many there are no longer; those are
/// taken out of both.
fn over_stored<T: StoredEntity>(
    updated: &mut Vec<T>,
    shown: &mut Vec<T>,
    base: &[T],
    stored: &[T],
    always: &[&str],
) -> anyhow::Result<usize> {
    if updated.is_empty() {
        return Ok(0);
    }
    let (base, stored) = (by_id(base), by_id(stored));
    let mut rows = Vec::with_capacity(updated.len());
    let mut gone = Vec::new();
    for mine in updated.drain(..) {
        let Some(stored) = stored.get(mine.id()) else {
            gone.push(mine.id().to_string());
            continue;
        };
        rows.push(match base.get(mine.id()) {
            Some(base) => own_changes::apply(*base, &mine, *stored, always)?,
            None => mine,
        });
    }
    let landed = by_id(&rows);
    for row in shown.iter_mut() {
        if let Some(landed) = landed.get(row.id()) {
            *row = (*landed).clone();
        }
    }
    if !gone.is_empty() {
        shown.retain(|row| !gone.iter().any(|id| id == row.id()));
    }
    *updated = rows;
    Ok(gone.len())
}

fn by_id<T: HasId>(rows: &[T]) -> HashMap<&str, &T> {
    rows.iter().map(|row| (row.id(), row)).collect()
}
