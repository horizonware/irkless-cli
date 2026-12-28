//! Store-backed mutation handler.

use anyhow::Context;
use std::sync::Arc;
use tokio::sync::{Mutex, mpsc};

use super::commit::settle;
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
    Deferred, HistoryStep, Landed, MutationContext, MutationOutcome, UiEffect, UndoRecord,
};
use crate::app::{self, RecurrenceWrite};
use crate::core::attachments::AttachParent;
#[cfg(test)]
use crate::core::commands::TaskReorderPatch;
#[cfg(test)]
use crate::core::entity::EntityKind;
use crate::core::{
    commands::{self, ChangeSet, DeleteAreaMode, TagEditPatch, TrashEntity},
    workspace::WorkspaceKinds,
};
use crate::models::{Area, Attachment, Plan, Project, Tag, Task};
use crate::store::Store;
use crate::sync;
use crate::undo::{self, Direction};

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

    /// Persist a `ChangeSet` to the local store and record one undo entry for
    /// the whole logical action (so a cascade delete or bulk cleanup is a
    /// single undo step).
    ///
    /// The pre-image is read from the **store**, not from `app`: some UI flows
    /// (notably drag-reorder in `commit_task_drag`) optimistically mutate
    /// `app` before queuing the mutation, so an app-derived "before" would
    /// already hold the new values. The store is still the pre-write source
    /// of truth here (writes happen in `write_changes`, below).
    async fn persist_changes(
        &self,
        label: &str,
        is_reorder: bool,
        changes: &ChangeSet,
    ) -> anyhow::Result<UndoRecord> {
        let before = self.load_before(undo::preimage_kinds(changes)).await?;
        self.write_recorded(label, is_reorder, &before, changes)
            .await
    }

    /// The store's pre-image, limited to the entity kinds the caller reads.
    async fn load_before(
        &self,
        kinds: WorkspaceKinds,
    ) -> anyhow::Result<crate::core::workspace::WorkspaceData> {
        let store = self.store.lock().await;
        store
            .load_workspace_kinds(kinds)
            .context("Failed to load workspace before persisting mutation")
    }

    /// Write `changes` and return their undo record. A failed write
    /// returns no record, so nothing that didn't land can be undone.
    async fn write_recorded(
        &self,
        label: &str,
        is_reorder: bool,
        before: &crate::core::workspace::WorkspaceData,
        changes: &ChangeSet,
    ) -> anyhow::Result<UndoRecord> {
        let ops = undo::ops_from_changeset(before, changes, is_reorder);
        self.write_changes(changes).await?;
        Ok(UndoRecord {
            label: label.to_string(),
            ops,
        })
    }

    /// Persist and signal sync — after the subtask completion mirror
    /// (`cli-subtasks` *Subtask Completion Mirror*): any parent touched by a
    /// subtask event in `changes` follows its live subtasks, judged against
    /// the store's pre-image and written in the same `ChangeSet` (one undo
    /// entry, one push, parent last). The outcome carries what to show.
    async fn land(
        &self,
        label: &str,
        is_reorder: bool,
        mut workspace: crate::core::workspace::WorkspaceData,
        changes: &ChangeSet,
        rebuild_sidebar: bool,
    ) -> MutationOutcome {
        if changes.is_empty() {
            return MutationOutcome::default();
        }
        // The completion mirror and on-complete read every task.
        let kinds = WorkspaceKinds {
            tasks: true,
            ..undo::preimage_kinds(changes)
        };
        let before = match self.load_before(kinds).await {
            Ok(before) => before,
            Err(e) => return MutationOutcome::save_failed(&e),
        };
        let mut changes = changes.clone();
        let now = chrono::Utc::now().to_rfc3339();
        let follow_ups = settle(&before.tasks, &mut workspace, &mut changes, &now);
        let record = match self
            .write_recorded(label, is_reorder, &before, &changes)
            .await
        {
            Ok(record) => record,
            Err(e) => return MutationOutcome::save_failed(&e),
        };
        self.signal_change();
        MutationOutcome {
            landed: Some(Landed {
                workspace,
                rebuild_sidebar,
            }),
            undo: Some(record),
            feedback: follow_ups.map(Feedback::Notice),
            ..MutationOutcome::default()
        }
    }

    /// `land` without the undo entry or the completion mirror — for
    /// permanent deletes, which must not be resurrectable once the server
    /// has removed the row.
    async fn land_unrecorded(
        &self,
        workspace: crate::core::workspace::WorkspaceData,
        changes: &ChangeSet,
        rebuild_sidebar: bool,
    ) -> MutationOutcome {
        if changes.is_empty() {
            return MutationOutcome::default();
        }
        if let Err(e) = self.write_changes(changes).await {
            return MutationOutcome::save_failed(&e);
        }
        self.signal_change();
        MutationOutcome {
            landed: Some(Landed {
                workspace,
                rebuild_sidebar,
            }),
            ..MutationOutcome::default()
        }
    }

    /// Low-level write of a `ChangeSet` to the store (no undo recording):
    /// all of it or, on any failure, none of it (`store::Batch`).
    /// Undo/redo replay must NOT call this — replay writes snapshots
    /// directly so it is never re-recorded.
    async fn write_changes(&self, changes: &ChangeSet) -> anyhow::Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        let store = self.store.lock().await;
        Self::write_batch(&store, changes)
    }

    /// [`write_changes`](Self::write_changes) on an already-locked store, for
    /// a read-compute-write that must not let a sync merge in between.
    fn write_batch(store: &crate::store::Store, changes: &ChangeSet) -> anyhow::Result<()> {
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

    // -- Undo/redo replay ---------------------------------------------------

    /// Replay an undo/redo entry under the sync-race guard: while a push
    /// that may include one of its rows runs, defer (the entry stays put) and
    /// retry after a cooldown; the push is asked to stop after its current
    /// row. Otherwise replay and reload. Check and replay
    /// share one store lock, so no pass can read the rows in between.
    async fn run_history(&self, request: HistoryRequest) -> MutationOutcome {
        let HistoryRequest { dir, view, entry } = request;
        let store = self.store.lock().await;
        if crate::undo::referenced_ids(&entry)
            .iter()
            .any(|(kind, id)| Self::push_may_include(&store, *kind, id))
        {
            store.push_gate().ask();
            return MutationOutcome {
                deferred: Some(Deferred {
                    retry_after: Duration::from_millis(300),
                    dir,
                }),
                ..MutationOutcome::default()
            };
        }

        store.push_gate().thank();
        let replay = Self::replay(&store, &entry, dir);
        // A partial replay changed the store too: show what landed.
        let workspace = Self::log_store_result("reload after undo", store.load_workspace());
        drop(store);
        let feedback = match (dir, replay.ok) {
            (Direction::Undo, true) => Feedback::Undone {
                label: entry.label,
                kept: replay.kept.len(),
            },
            (Direction::Redo, true) => Feedback::Redone(entry.label),
            (Direction::Undo, false) => Feedback::UndoFailed,
            (Direction::Redo, false) => Feedback::RedoFailed,
        };
        self.signal_change();
        MutationOutcome {
            landed: workspace.map(|workspace| Landed {
                workspace,
                rebuild_sidebar: true,
            }),
            history: replay.ok.then_some(HistoryStep { dir, view }),
            feedback: Some(feedback),
            ..MutationOutcome::default()
        }
    }
}

#[async_trait::async_trait(?Send)]
impl MutationHandler for StoreHandler {
    /// The pre-image comes from the store (see `persist_changes`), not `ctx`.
    async fn commit(&self, _ctx: &MutationContext, commit: Commit<'_>) -> MutationOutcome {
        let mut outcome = self
            .land(
                commit.label,
                commit.is_reorder,
                commit.workspace,
                &commit.changes,
                commit.rebuild_sidebar,
            )
            .await;
        if !commit.record_undo {
            outcome.undo = None;
        }
        outcome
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
                .load_workspace()
                .context("Failed to load the store for the auto-logbook sweep")
                .and_then(|mut workspace| {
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
                }
                Err(e) => return MutationOutcome::save_failed(&e),
            }
        }
        super::handler::write_plans(self, ctx, write).await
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
        let record = match self.persist_changes("Delete area", false, &changes).await {
            Ok(record) => record,
            Err(e) => return MutationOutcome::save_failed(&e),
        };
        self.signal_change();
        MutationOutcome {
            landed: Some(Landed {
                workspace,
                rebuild_sidebar: true,
            }),
            undo: Some(record),
            effects: vec![UiEffect::ForgetCollapsedArea(id)],
            ..MutationOutcome::default()
        }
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
