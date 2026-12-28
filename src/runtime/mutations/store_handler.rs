//! Store-backed mutation handler.

use anyhow::Context;
use std::sync::Arc;
use tokio::sync::{Mutex, mpsc};

use super::{Commit, HistoryRequest, MutationHandler, QuickAddRequest, create_task_commit};
use std::time::Duration;

use super::attachments::AttachmentApi;
use super::recurrence::RecurrenceApi;
use crate::api::Client;
#[cfg(test)]
use crate::app::App;
use crate::app::feedback::Feedback;
#[cfg(test)]
use crate::app::feedback::SAVE_FAILED;
use crate::app::mutation_outcome::{
    Deferred, HistoryStep, Landed, MutationContext, MutationOutcome, UiEffect,
};
use crate::app::{self, RecurrenceWrite};
use crate::core::attachments::AttachParent;
#[cfg(test)]
use crate::core::commands::{ChangeSet, TaskReorderPatch};
#[cfg(test)]
use crate::core::entity::EntityKind;
use crate::core::{
    commands::{self, DeleteAreaMode, TagEditPatch, TrashEntity},
    workspace::WorkspaceKinds,
};
#[cfg(test)]
use crate::models::{Area, Plan, Project, Tag};
use crate::models::{Attachment, Task};
use crate::store::Store;
use crate::sync;
use crate::undo::Direction;

#[cfg(test)]
mod area_cue_tests;
#[cfg(test)]
mod attachment_open_tests;
#[cfg(test)]
mod attachment_tests;
#[cfg(test)]
mod auto_logbook_tests;
#[cfg(test)]
mod bulk_tests;
#[cfg(test)]
mod completion_tests;
#[cfg(test)]
mod conversion_tests;
mod entities;
#[cfg(test)]
mod entity_tests;
#[cfg(test)]
mod follow_up_tests;
#[cfg(test)]
pub(super) mod handler_tests;
#[cfg(test)]
mod hierarchy_tests;
mod landing;
#[cfg(test)]
mod landing_tests;
#[cfg(test)]
mod plan_tests;
#[cfg(test)]
mod project_edits_tests;
mod quick_add_batch;
#[cfg(test)]
mod recurrence_tests;
mod replay;
#[cfg(test)]
mod stopped_tests;
mod tag_edits;
mod trash;
#[cfg(test)]
mod trash_tests;

/// Store-backed mutation handler — writes to local JSON, signals sync.
/// This is the primary handler for the local-first data flow.
pub(crate) struct StoreHandler {
    pub(crate) store: Arc<Mutex<Store>>,
    pub(crate) sync_cmd_tx: mpsc::Sender<sync::SyncCommand>,
    /// Remote client for operations that cannot be satisfied from local JSON.
    /// The sync service's too: one sign-in for the whole window.
    pub(crate) client: Option<Arc<Client>>,
}

impl StoreHandler {
    fn store_result<T>(operation: &str, result: anyhow::Result<T>) -> anyhow::Result<T> {
        result.with_context(|| format!("Failed to {operation}"))
    }

    fn log_store_result<T>(operation: &str, result: anyhow::Result<T>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(e) => {
                log::error!("Failed to {operation}: {e}");
                None
            }
        }
    }

    /// Wake the sync service without ever blocking the UI loop. Dropping on
    /// `Full` is safe: the queue then already holds an `EntityChanged` (the
    /// only other command, `Shutdown`, pushes too) and every cycle pushes all
    /// dirty rows, this write included. `Closed` means sync is off.
    pub(super) fn signal_change(&self) {
        let _ = self.sync_cmd_tx.try_send(sync::SyncCommand::EntityChanged);
    }

    // -- Undo/redo replay ---------------------------------------------------

    /// Replay an undo/redo entry under the sync-race guard: while a push
    /// that may include one of its rows runs, defer (the entry stays put) and
    /// retry after a cooldown; the push is asked to stop after its current
    /// row. Otherwise replay and reload. Check and replay
    /// share one store lock, so no pass can read the rows in between.
    ///
    /// A push in another process may never end (`WaitElsewhere`). Then the
    /// undo is given up: nothing changes, the entry stays, and it is never
    /// replayed past the gate.
    async fn run_history(&self, request: HistoryRequest) -> MutationOutcome {
        let HistoryRequest {
            dir,
            view,
            entry,
            may_wait_elsewhere,
            undone_tags,
        } = request;
        let store = self.store.lock().await;
        let _held = match store.hold() {
            Ok(held) => held,
            Err(e) => return MutationOutcome::save_failed(&e),
        };
        let gate = store.push_gate();
        let elsewhere = gate.is_up_elsewhere();
        if crate::undo::referenced_ids(&entry)
            .iter()
            .chain(&crate::undo::remade_ids(&entry, &undone_tags))
            .any(|(kind, id)| Self::push_may_include(&store, elsewhere, *kind, id))
        {
            if elsewhere && !may_wait_elsewhere {
                gate.thank();
                return MutationOutcome {
                    feedback: Some(Feedback::HistoryGivenUp {
                        undo: dir == Direction::Undo,
                        label: entry.label,
                    }),
                    effects: vec![UiEffect::DropNextHistory],
                    ..MutationOutcome::default()
                };
            }
            if elsewhere {
                gate.ask_elsewhere();
            } else {
                gate.ask();
            }
            return MutationOutcome {
                deferred: Some(Deferred {
                    retry_after: Duration::from_millis(300),
                    dir,
                    elsewhere,
                }),
                ..MutationOutcome::default()
            };
        }

        gate.thank();
        let replay = Self::replay(&store, &entry, dir, &undone_tags);
        // A partial replay changed the store too: show what landed.
        let workspace = Self::log_store_result("reload after undo", store.load_workspace());
        let feedback = match (dir, replay.ok) {
            (_, true) => Feedback::replayed(dir, entry.label, &replay.notes),
            (Direction::Undo, false) => Feedback::UndoFailed,
            (Direction::Redo, false) => Feedback::RedoFailed,
        };
        self.signal_change();
        MutationOutcome {
            landed: workspace.map(|workspace| Landed {
                workspace,
                rebuild_sidebar: true,
            }),
            history: replay.ok.then_some(HistoryStep {
                dir,
                view,
                undone_tags: replay.notes.undone_tags,
            }),
            feedback: Some(feedback),
            ..MutationOutcome::default()
        }
    }
}

#[async_trait::async_trait(?Send)]
impl MutationHandler for StoreHandler {
    /// The pre-image comes from the store (see `landing`), not `ctx`.
    async fn commit(&self, ctx: &MutationContext, commit: Commit<'_>) -> MutationOutcome {
        self.land(ctx, commit).await
    }

    /// The auto sweep judges and writes the STORE's rows under one lock, not
    /// `ctx` (App's cache may hold a row a pull has since changed: writing
    /// that stale copy back would overwrite another device's edit). No
    /// `settle`: logging changes no completion, so nothing may follow.
    async fn handle_auto_logbook(
        &self,
        _ctx: &MutationContext,
        days: u32,
        now: chrono::DateTime<chrono::Utc>,
    ) -> MutationOutcome {
        let written = {
            let store = self.store.lock().await;
            store
                .hold()
                .and_then(|held| Ok((held, store.load_workspace()?)))
                .context("Failed to load the store for the auto-logbook sweep")
                .and_then(|(_held, mut workspace)| {
                    let changes = commands::sweep_stale_logbook(
                        &mut workspace.tasks,
                        &mut workspace.projects,
                        now,
                        days,
                    );
                    if !changes.is_empty() {
                        Self::write_batch(&store, &changes)?;
                    }
                    Ok((workspace, changes))
                })
        };
        let (outcome, logged) = match written {
            Err(e) => (MutationOutcome::save_failed(&e), Vec::new()),
            Ok((_, changes)) if changes.is_empty() => (MutationOutcome::default(), Vec::new()),
            Ok((workspace, changes)) => {
                self.signal_change();
                let landed = MutationOutcome {
                    landed: Some(Landed {
                        workspace,
                        rebuild_sidebar: true,
                    }),
                    ..MutationOutcome::default()
                };
                (landed, super::handler::logged_ids(&changes))
            }
        };
        super::handler::finish_auto_logbook(outcome, logged, days)
    }

    /// A Today-slot selection flips `isActive` on the STORE's plans, not
    /// `ctx`'s: App's cache may predate a pull that changed a plan's members,
    /// and writing that stale copy back would drop them.
    async fn handle_write_plans(
        &self,
        ctx: &MutationContext,
        mut write: app::PlanWrite,
    ) -> MutationOutcome {
        let mut ctx = ctx.clone();
        if let Some(select) = &write.select {
            let stored = {
                let store = self.store.lock().await;
                store
                    .load_workspace_kinds(WorkspaceKinds {
                        tasks: false,
                        projects: false,
                        areas: false,
                        tags: false,
                        plans: true,
                    })
                    .context("Failed to load the store's plans for the Today slot")
            };
            match stored {
                Ok(stored) => {
                    write.changes =
                        crate::core::plans::select(&stored.plans, select.plan_id.as_deref());
                    // What the change was made from.
                    ctx.workspace.plans = stored.plans;
                }
                Err(e) => return MutationOutcome::save_failed(&e),
            }
        }
        super::handler::write_plans(self, &ctx, write).await
    }

    async fn handle_create_task(&self, ctx: &MutationContext, new_task: Task) -> MutationOutcome {
        // Through the ChangeSet path, so a subtask captured under a completed
        // parent re-opens it in the same undo entry.
        self.commit(ctx, create_task_commit(ctx, new_task)).await
    }

    async fn handle_delete_area(
        &self,
        ctx: &MutationContext,
        id: String,
        mode: DeleteAreaMode,
    ) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();
        let changes = commands::delete_area(
            &mut workspace.areas,
            &mut workspace.projects,
            &mut workspace.tasks,
            &id,
            mode,
            &now,
        );
        if changes.is_empty() {
            return MutationOutcome::default();
        }
        let commit = Commit::new("Delete area", workspace, changes).rebuilding_sidebar();
        let mut outcome = self.land_unmirrored(ctx, commit).await;
        if !outcome.is_failure() {
            outcome.effects.push(UiEffect::ForgetCollapsedArea(id));
        }
        outcome
    }

    fn image_client(&self) -> Option<&Arc<Client>> {
        self.client.as_ref()
    }

    async fn handle_reconcile_missing_attachment(
        &self,
        _ctx: &MutationContext,
        missing: crate::core::attachments::MissingFile,
    ) -> MutationOutcome {
        self.reconcile_missing_attachment(missing).await
    }

    async fn handle_missing_attachment(
        &self,
        _ctx: &MutationContext,
        parent: AttachParent,
        attachment: Attachment,
    ) -> MutationOutcome {
        let Some(client) = self.client.as_deref() else {
            return MutationOutcome::default();
        };
        self.reconcile_missing_attachment_with(client, parent, attachment)
            .await
    }

    async fn handle_save_attachment(
        &self,
        ctx: &MutationContext,
        request: crate::app::attachments::save::SaveRequest,
    ) -> MutationOutcome {
        let (parent, attachment) = (request.parent.clone(), request.attachment.clone());
        match super::save_attachment::save(self.client.as_deref(), request).await {
            Some(outcome) => outcome,
            None => {
                self.handle_missing_attachment(ctx, parent, attachment)
                    .await
            }
        }
    }

    async fn handle_upload_attachment(
        &self,
        _ctx: &MutationContext,
        parent: AttachParent,
        path: std::path::PathBuf,
    ) -> MutationOutcome {
        let api = self.client.as_deref().map(|c| c as &dyn AttachmentApi);
        self.upload_attachment_with(api, parent, path).await
    }

    async fn handle_delete_attachment(
        &self,
        ctx: &MutationContext,
        parent: AttachParent,
        attachment_id: String,
    ) -> MutationOutcome {
        let api = self.client.as_deref().map(|c| c as &dyn AttachmentApi);
        self.delete_attachment_with(ctx, api, parent, attachment_id)
            .await
    }

    async fn handle_set_recurrence(
        &self,
        _ctx: &MutationContext,
        write: RecurrenceWrite,
    ) -> MutationOutcome {
        let api = self.client.as_deref().map(|c| c as &dyn RecurrenceApi);
        self.set_recurrence_with(api, write).await
    }

    async fn handle_stop_recurrence(
        &self,
        _ctx: &MutationContext,
        template_id: String,
    ) -> MutationOutcome {
        let api = self.client.as_deref().map(|c| c as &dyn RecurrenceApi);
        self.stop_recurrence_with(api, template_id).await
    }

    async fn handle_fetch_template(
        &self,
        ctx: &MutationContext,
        instance_id: String,
    ) -> MutationOutcome {
        let api = self.client.as_deref().map(|c| c as &dyn RecurrenceApi);
        self.fetch_template_with(ctx, api, instance_id).await
    }

    async fn handle_save_tag(
        &self,
        ctx: &MutationContext,
        id: Option<String>,
        patch: TagEditPatch,
    ) -> MutationOutcome {
        self.save_tag(ctx, id, patch).await
    }

    async fn handle_delete_tag(&self, ctx: &MutationContext, id: String) -> MutationOutcome {
        self.delete_tag(ctx, id).await
    }

    async fn handle_quick_add(
        &self,
        ctx: &MutationContext,
        request: QuickAddRequest,
    ) -> MutationOutcome {
        self.quick_add_batch(ctx, request).await
    }

    async fn handle_create_entity(
        &self,
        ctx: &MutationContext,
        pending: app::PendingCreateEntity,
    ) -> MutationOutcome {
        self.create_entity(ctx, pending).await
    }

    async fn handle_save_collection(
        &self,
        ctx: &MutationContext,
        data: app::CollectionSaveData,
    ) -> MutationOutcome {
        self.save_collection(ctx, data).await
    }

    async fn handle_history(
        &self,
        _ctx: &MutationContext,
        request: HistoryRequest,
    ) -> MutationOutcome {
        self.run_history(request).await
    }

    async fn handle_permanent_delete(
        &self,
        ctx: &MutationContext,
        target: TrashEntity,
    ) -> MutationOutcome {
        self.permanent_delete(ctx, target).await
    }

    async fn handle_empty_trash(&self, ctx: &MutationContext) -> MutationOutcome {
        self.empty_trash(ctx).await
    }
}
