//! Store-backed multi-line quick add: one task per line (indented lines nest
//! under the preceding root), evenly ranked, joined to the current plan when
//! added in a plan view, all in one undo entry. The `MutationHandler` method
//! in `store_handler.rs` delegates here.

use super::super::{QuickAddRequest, quick_add_task};
use super::StoreHandler;
use crate::app::feedback::Feedback;
use crate::app::mutation_outcome::{Landed, MutationContext, MutationOutcome, UndoRecord};
use crate::core::commands::ChangeSet;
use crate::core::{plans, quick_add};
use crate::models::Plan;
use crate::undo::{EntitySnapshot, UndoOp};

impl StoreHandler {
    pub(super) async fn quick_add_batch(
        &self,
        ctx: &MutationContext,
        request: QuickAddRequest,
    ) -> MutationOutcome {
        let QuickAddRequest { state, orders } = request;
        let now = chrono::Utc::now().to_rfc3339();
        let location = &state.location;

        // Classify before trimming — leading whitespace marks a subtask of the
        // preceding root line, and `trim()` would destroy that information.
        let parsed = quick_add::parse_lines(&state.lines);

        if parsed.is_empty() {
            return MutationOutcome::default();
        }

        let total = parsed.len();
        let store = self.store.lock().await;
        let _held = match store.hold() {
            Ok(held) => held,
            Err(e) => return MutationOutcome::save_failed(&e),
        };
        let mut undo_ops: Vec<UndoOp> = Vec::new();
        let mut new_tasks = Vec::new();
        // Ids in parsed order, so a subtask can point at its root's uuid.
        let mut ids: Vec<String> = Vec::with_capacity(parsed.len());
        // A failed write stops the batch; the lines already on disk are kept
        // and recorded below (cache, undo, sync) so all three agree with the
        // store. Roots precede their subtasks, so no orphan can land.
        let mut write_error = None;
        for (i, line) in parsed.into_iter().enumerate() {
            let parent_id = line.parent.map(|p| ids[p].clone());
            let new_task = quick_add_task(
                line.title,
                orders.get(i).cloned(),
                location,
                parent_id,
                ctx.focus_area.as_deref(),
                &now,
            );
            ids.push(new_task.id.clone());
            if let Err(e) = Self::store_result(
                "add quick-add task locally",
                store.add_entity(new_task.clone()),
            ) {
                write_error = Some(e);
                break;
            }
            undo_ops.push(UndoOp::Create {
                after: EntitySnapshot::Task(Box::new(new_task.clone())),
            });
            new_tasks.push(new_task);
        }
        if new_tasks.is_empty() {
            return write_error.map_or_else(MutationOutcome::default, |e| {
                MutationOutcome::save_failed(&e)
            });
        }
        let mut workspace = ctx.workspace.clone();
        // Added in a plan view: they join the plan in the same undo entry.
        let ids: Vec<String> = new_tasks.iter().map(|t| t.id.clone()).collect();
        if let Some(plan) = &ctx.current_plan
            && plans::add_tasks(plan, &ids).is_some()
        {
            let mut before = plan.clone();
            match Self::store_result(
                "add quick-add tasks to plan",
                // To the stored plan: another process may have changed it.
                store.update_entity::<Plan>(&plan.id, |stored| {
                    before = stored.clone();
                    if let Some(next) = plans::add_tasks(stored, &ids) {
                        *stored = next;
                    }
                }),
            ) {
                Ok(None) => log::warn!("Plan {} is gone; the tasks aren't in it", plan.id),
                Ok(Some(after)) => {
                    undo_ops.push(UndoOp::Update {
                        before: EntitySnapshot::Plan(Box::new(before)),
                        after: EntitySnapshot::Plan(Box::new(after.clone())),
                    });
                    plans::apply_changes(
                        &mut workspace.plans,
                        &ChangeSet {
                            updated_plans: vec![after],
                            ..ChangeSet::default()
                        },
                    );
                }
                // The tasks stand on their own; only the plan link is lost.
                Err(e) => write_error = Some(e),
            }
        }
        let saved = new_tasks.len();
        workspace.tasks.extend(new_tasks);
        self.signal_change();
        let feedback = write_error.map(|e| {
            log::error!("{e:#}");
            Feedback::QuickAddPartial { saved, total }
        });
        MutationOutcome {
            landed: Some(Landed {
                workspace,
                rebuild_sidebar: false,
            }),
            undo: Some(UndoRecord {
                label: "Add tasks".to_string(),
                ops: undo_ops,
            }),
            feedback,
            ..MutationOutcome::default()
        }
    }
}
