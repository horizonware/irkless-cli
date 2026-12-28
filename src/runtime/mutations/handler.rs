//! The `MutationHandler` trait: one method per `PendingMutation`, with a
//! real (`StoreHandler`) and an in-memory (`MockHandler`) implementation.

use super::{Commit, HistoryRequest, QuickAddRequest, bulk_label, conversion_ids};
use std::sync::Arc;

use crate::api::Client;
use crate::app::feedback::Feedback;
use crate::app::mutation_outcome::{MutationContext, MutationOutcome, UiEffect};
use crate::app::{self, RecurrenceWrite};
use crate::core::attachments::AttachParent;
use crate::core::commands::LocationTarget;
use crate::core::commands::{
    self, AreaEditPatch, AreaReorderPatch, BulkAction, ChangeSet, DeleteAreaMode,
    DeleteProjectMode, FormEdit, GtdFlag, ParentCompletion, ProjectCompletion, ProjectEditPatch,
    ProjectReorderPatch, TagEditPatch, TaskReorderPatch, TrashEntity,
};
use crate::core::entity::EntityKind;
use crate::core::plans;
use crate::core::status_groups::GroupMove;
use crate::models::{Attachment, Tag, Task};

/// Trait for handling app mutations (API vs mock).
///
/// Each method receives the app state and applies the pending mutation
/// either by calling the API or by modifying local state directly.
#[async_trait::async_trait(?Send)]
pub(crate) trait MutationHandler {
    /// Land a computed change: the store persists it (undo, write, sync
    /// signal) and the mock applies it in memory — both after [`settle`].
    ///
    /// [`settle`]: super::commit::settle
    ///
    /// The outcome says what landed; a failed local write lands nothing and
    /// carries the save-failed feedback.
    async fn commit(&self, ctx: &MutationContext, commit: Commit<'_>) -> MutationOutcome;

    /// Save a task built App-side by `task_from_form`.
    async fn handle_create_task(&self, ctx: &MutationContext, task: Task) -> MutationOutcome;
    async fn handle_toggle_flag(&self, ctx: &MutationContext, id: String) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();
        let changes = commands::toggle_flag(&mut workspace.tasks, &id, &now);
        self.commit(ctx, Commit::new("Toggle flag", workspace, changes))
            .await
    }
    async fn handle_delete_area(
        &self,
        ctx: &MutationContext,
        id: String,
        mode: DeleteAreaMode,
    ) -> MutationOutcome;
    /// The client image previews download through; `None` = no previews.
    fn image_client(&self) -> Option<&Arc<Client>>;
    /// A file is missing on the server, which has said what it lists now.
    async fn handle_reconcile_missing_attachment(
        &self,
        ctx: &MutationContext,
        missing: crate::core::attachments::MissingFile,
    ) -> MutationOutcome;
    /// An open or a save 404'd: ask the server, then reconcile.
    async fn handle_missing_attachment(
        &self,
        ctx: &MutationContext,
        parent: AttachParent,
        attachment: Attachment,
    ) -> MutationOutcome;
    /// Save an attachment to a file: from the cache, else downloaded.
    async fn handle_save_attachment(
        &self,
        ctx: &MutationContext,
        request: crate::app::attachments::save::SaveRequest,
    ) -> MutationOutcome;
    /// Upload a file to a task / project: online-only, no undo entry.
    async fn handle_upload_attachment(
        &self,
        ctx: &MutationContext,
        parent: AttachParent,
        path: std::path::PathBuf,
    ) -> MutationOutcome;
    /// Hard-delete an attachment: online-only, no undo entry.
    async fn handle_delete_attachment(
        &self,
        ctx: &MutationContext,
        parent: AttachParent,
        attachment_id: String,
    ) -> MutationOutcome;
    /// Set / replace a repeat rule: online-only, no undo entry.
    async fn handle_set_recurrence(
        &self,
        ctx: &MutationContext,
        write: RecurrenceWrite,
    ) -> MutationOutcome;
    /// Stop a series, keeping its instances: online-only, no undo entry.
    async fn handle_stop_recurrence(
        &self,
        ctx: &MutationContext,
        template_id: String,
    ) -> MutationOutcome;
    /// Fetch an instance's template and open the editor on its rule.
    async fn handle_fetch_template(
        &self,
        ctx: &MutationContext,
        instance_id: String,
    ) -> MutationOutcome;
    /// Create (`id == None`) or edit a tag.
    async fn handle_save_tag(
        &self,
        ctx: &MutationContext,
        id: Option<String>,
        patch: TagEditPatch,
    ) -> MutationOutcome;
    async fn handle_delete_tag(&self, ctx: &MutationContext, id: String) -> MutationOutcome;
    async fn handle_quick_add(
        &self,
        ctx: &MutationContext,
        request: QuickAddRequest,
    ) -> MutationOutcome;
    async fn handle_create_entity(
        &self,
        ctx: &MutationContext,
        pending: app::PendingCreateEntity,
    ) -> MutationOutcome;
    /// Create or update a Collection from the collection form modal.
    async fn handle_save_collection(
        &self,
        ctx: &MutationContext,
        data: app::CollectionSaveData,
    ) -> MutationOutcome;
    /// Replay an undo/redo entry (resolved by dispatch). Only mutates the
    /// local store + taints for sync; `history` is set only when every
    /// write landed.
    async fn handle_history(
        &self,
        ctx: &MutationContext,
        request: HistoryRequest,
    ) -> MutationOutcome;
    /// Hard delete from inside Trash — tombstone + `DELETE`; **not** undoable.
    async fn handle_permanent_delete(
        &self,
        ctx: &MutationContext,
        target: TrashEntity,
    ) -> MutationOutcome;
    /// `DELETE /api/trash/empty`, then drop every trashed row locally without
    /// queueing per-row deletes; **not** undoable.
    async fn handle_empty_trash(&self, ctx: &MutationContext) -> MutationOutcome;

    async fn handle_toggle_completion(&self, ctx: &MutationContext, id: String) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();
        let changes = commands::toggle_completion(&mut workspace.tasks, &id, &now);
        self.commit(ctx, Commit::new("Toggle completion", workspace, changes))
            .await
    }
    /// Complete a parent with the outcome chosen in the completion modal
    /// for its open subtasks — one undo entry.
    async fn handle_complete_parent(
        &self,
        ctx: &MutationContext,
        id: String,
        choice: ParentCompletion,
    ) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();
        let changes = commands::complete_parent(&mut workspace.tasks, &id, &choice, &now);
        self.commit(ctx, Commit::new("Complete task", workspace, changes))
            .await
    }
    async fn handle_update_notes(
        &self,
        ctx: &MutationContext,
        id: String,
        notes: String,
    ) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();
        let changes = commands::update_notes(&mut workspace.tasks, &id, notes, &now);
        self.commit(ctx, Commit::new("Edit notes", workspace, changes))
            .await
    }
    async fn handle_update_task_tags(
        &self,
        ctx: &MutationContext,
        task_id: String,
        tags: Vec<Tag>,
    ) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();
        let changes = commands::update_task_tags(&mut workspace.tasks, &task_id, tags, &now);
        self.commit(ctx, Commit::new("Update tags", workspace, changes))
            .await
    }
    async fn handle_set_gtd_flag(
        &self,
        ctx: &MutationContext,
        task_id: String,
        flag: GtdFlag,
    ) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();
        let changes = commands::set_gtd_flag(&mut workspace.tasks, &task_id, flag, &now);
        self.commit(ctx, Commit::new("Set list", workspace, changes))
            .await
    }
    async fn handle_move_task(
        &self,
        ctx: &MutationContext,
        task_id: String,
        target: app::MoveTarget,
    ) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();
        let changes = commands::move_task(
            &workspace.projects,
            &mut workspace.tasks,
            &task_id,
            &target.location_target(),
            &now,
        );
        self.commit(ctx, Commit::new("Move task", workspace, changes))
            .await
    }
    async fn handle_edit_task(
        &self,
        ctx: &MutationContext,
        mut form: app::TaskFormState,
    ) -> MutationOutcome {
        let edit = FormEdit {
            saved: form.to_patch(),
            opened: form.opened.take().map(|opened| *opened),
        };
        let Some(task_id) = &form.editing_task_id else {
            return MutationOutcome::default();
        };
        let now = chrono::Utc::now().to_rfc3339();
        let patch = edit.onto(ctx.workspace.tasks.iter().find(|t| &t.id == task_id));
        let mut workspace = ctx.workspace.clone();
        let changes = commands::edit_task(&mut workspace.tasks, task_id, patch, &now);
        self.commit(ctx, Commit::new("Edit task", workspace, changes))
            .await
    }

    async fn handle_reorder_task(
        &self,
        ctx: &MutationContext,
        task_id: String,
        patch: TaskReorderPatch,
    ) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();
        let changes = commands::reorder_task(&mut workspace.tasks, &task_id, patch, &now);
        self.commit(ctx, Commit::new("Reorder", workspace, changes).reorder())
            .await
    }
    async fn handle_reorder_project(
        &self,
        ctx: &MutationContext,
        project_id: String,
        patch: ProjectReorderPatch,
    ) -> MutationOutcome {
        let mut workspace = ctx.workspace.clone();
        let changes = commands::reorder_project(
            &mut workspace.projects,
            &workspace.areas,
            &project_id,
            patch,
        );
        let commit = Commit::new("Reorder", workspace, changes)
            .reorder()
            .rebuilding_sidebar();
        self.commit(ctx, commit).await
    }
    async fn handle_reorder_area(
        &self,
        ctx: &MutationContext,
        area_id: String,
        patch: AreaReorderPatch,
    ) -> MutationOutcome {
        let mut workspace = ctx.workspace.clone();
        let changes = commands::reorder_area(&mut workspace.areas, &area_id, patch);
        let commit = Commit::new("Reorder", workspace, changes)
            .reorder()
            .rebuilding_sidebar();
        self.commit(ctx, commit).await
    }
    /// Move a task into another status group (status / defer date only);
    /// the cursor follows the task.
    async fn handle_move_to_status_group(
        &self,
        ctx: &MutationContext,
        id: String,
        target: GroupMove,
    ) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();
        let changes = commands::move_to_status_group(&mut workspace.tasks, &id, &target, &now);
        if changes.is_empty() {
            return MutationOutcome::default();
        }
        let feedback = Feedback::GroupMoved(target);
        let label = feedback.text();
        let mut outcome = self
            .commit(ctx, Commit::new(&label, workspace, changes))
            .await;
        if !outcome.is_failure() {
            outcome.effects.push(UiEffect::SelectTask(id));
            outcome.say(feedback);
        }
        outcome
    }
    async fn handle_mark_reviewed(
        &self,
        ctx: &MutationContext,
        project_id: String,
    ) -> MutationOutcome {
        let mut workspace = ctx.workspace.clone();
        let changes = commands::mark_project_reviewed(
            &mut workspace.projects,
            &project_id,
            chrono::Utc::now(),
        );
        let commit = Commit::new("Mark project reviewed", workspace, changes).rebuilding_sidebar();
        self.commit(ctx, commit).await
    }

    /// Move a task (and its subtree) to Trash — an ordinary update, undoable.
    async fn handle_trash_task(&self, ctx: &MutationContext, id: String) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let batch_id = uuid::Uuid::new_v4().to_string();
        let mut workspace = ctx.workspace.clone();
        let changes = commands::trash_task(&mut workspace.tasks, &id, &batch_id, &now);
        if changes.is_empty() {
            return MutationOutcome::default();
        }
        let tasks = changes.updated_tasks.len();
        let outcome = self
            .commit(ctx, Commit::new("Move to Trash", workspace, changes))
            .await;
        with_success(outcome, Feedback::Trashed { tasks, projects: 0 })
    }
    /// Move a project to Trash, cascading or relocating its tasks first.
    async fn handle_trash_project(
        &self,
        ctx: &MutationContext,
        id: String,
        mode: DeleteProjectMode,
    ) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let batch_id = uuid::Uuid::new_v4().to_string();
        let mut workspace = ctx.workspace.clone();
        let cascade = matches!(mode, DeleteProjectMode::Cascade);
        let changes = commands::trash_project(
            &mut workspace.projects,
            &mut workspace.tasks,
            &id,
            mode,
            &batch_id,
            &now,
        );
        if changes.is_empty() {
            return MutationOutcome::default();
        }
        let tasks = if cascade {
            changes.updated_tasks.len()
        } else {
            0
        };
        let commit = Commit::new("Move project to Trash", workspace, changes).rebuilding_sidebar();
        let outcome = self.commit(ctx, commit).await;
        with_success(outcome, Feedback::Trashed { tasks, projects: 1 })
    }
    /// Restore trashed rows (single row or an explicit set), undoable.
    async fn handle_restore(
        &self,
        ctx: &MutationContext,
        targets: Vec<TrashEntity>,
    ) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();
        let (changes, notes) = commands::restore_entities(
            &workspace.areas,
            &mut workspace.projects,
            &mut workspace.tasks,
            &targets,
            &now,
        );
        self.commit_restore(ctx, workspace, changes, notes).await
    }
    /// Restore every row carrying a batch id, undoable as one entry.
    async fn handle_restore_batch(
        &self,
        ctx: &MutationContext,
        batch_id: String,
    ) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();
        let (changes, notes) = commands::restore_batch(
            &workspace.areas,
            &mut workspace.projects,
            &mut workspace.tasks,
            &batch_id,
            &now,
        );
        self.commit_restore(ctx, workspace, changes, notes).await
    }

    /// Land a restore: one undo entry, the counts plus each cascade
    /// correction on the status line.
    async fn commit_restore(
        &self,
        ctx: &MutationContext,
        workspace: crate::core::workspace::WorkspaceData,
        changes: ChangeSet,
        notes: Vec<String>,
    ) -> MutationOutcome {
        if changes.is_empty() {
            return MutationOutcome::default();
        }
        let count = changes.updated_tasks.len() + changes.updated_projects.len();
        let commit = Commit::new("Restore from Trash", workspace, changes).rebuilding_sidebar();
        let outcome = self.commit(ctx, commit).await;
        with_success(outcome, Feedback::Restored { count, notes })
    }
    /// Delete a header row outright (no Trash, no confirm) — an ordinary
    /// undoable delete, pushed as `DELETE /tasks/{id}`.
    async fn handle_delete_header(&self, ctx: &MutationContext, id: String) -> MutationOutcome {
        let mut workspace = ctx.workspace.clone();
        let changes = commands::delete_header(&mut workspace.tasks, &id);
        if changes.is_empty() {
            return MutationOutcome::default();
        }
        let outcome = self
            .commit(ctx, Commit::new("Delete header", workspace, changes))
            .await;
        with_success(outcome, Feedback::HeaderDeleted)
    }

    async fn handle_edit_project(
        &self,
        ctx: &MutationContext,
        id: String,
        patch: ProjectEditPatch,
    ) -> MutationOutcome {
        let mut workspace = ctx.workspace.clone();
        let changes = commands::edit_project(
            &mut workspace.projects,
            &workspace.areas,
            &id,
            patch,
            chrono::Utc::now(),
        );
        let commit = Commit::new("Edit project", workspace, changes).rebuilding_sidebar();
        self.commit(ctx, commit).await
    }
    async fn handle_edit_area(
        &self,
        ctx: &MutationContext,
        id: String,
        patch: AreaEditPatch,
    ) -> MutationOutcome {
        let mut workspace = ctx.workspace.clone();
        let changes = commands::edit_area(&mut workspace.areas, &id, patch, chrono::Utc::now());
        let commit = Commit::new("Edit area", workspace, changes).rebuilding_sidebar();
        self.commit(ctx, commit).await
    }
    async fn handle_complete_project(
        &self,
        ctx: &MutationContext,
        id: String,
        choice: Option<ProjectCompletion>,
    ) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();
        let changes = commands::complete_project(
            &mut workspace.projects,
            &mut workspace.tasks,
            &id,
            choice,
            &now,
        );
        let commit = Commit::new("Complete project", workspace, changes).rebuilding_sidebar();
        self.commit(ctx, commit).await
    }
    async fn handle_reopen_project(&self, ctx: &MutationContext, id: String) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();
        let changes = commands::reopen_project(&mut workspace.projects, &id, &now);
        let commit = Commit::new("Reopen project", workspace, changes).rebuilding_sidebar();
        self.commit(ctx, commit).await
    }
    async fn handle_bulk(
        &self,
        ctx: &MutationContext,
        action: BulkAction,
        ids: Vec<String>,
    ) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();
        let changes = commands::apply_bulk(&mut workspace, &ids, &action, &now);
        let label = bulk_label(&action, ids.len());
        let commit = Commit::new(&label, workspace, changes).rebuilding_sidebar();
        let mut outcome = self.commit(ctx, commit).await;
        if !outcome.is_failure() {
            outcome.effects.push(UiEffect::ClearMarks);
        }
        outcome
    }
    /// Persist whole plans (`cli-plans`): one undo entry (unless the write
    /// opts out), pushed by sync. The mock lands `write.changes` as computed
    /// against `ctx`; the store re-derives a slot selection first.
    async fn handle_write_plans(
        &self,
        ctx: &MutationContext,
        write: app::PlanWrite,
    ) -> MutationOutcome {
        write_plans(self, ctx, write).await
    }
    async fn handle_cleanup_logbook(&self, ctx: &MutationContext) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();
        let changes = commands::sweep_logbook(&mut workspace.tasks, &mut workspace.projects, &now);
        let commit = Commit::new("Clean up logbook", workspace, changes).rebuilding_sidebar();
        self.commit(ctx, commit).await
    }
    /// Auto-move to Logbook (`cli-auto-logbook`): log what completed more
    /// than `days` before `now`. No undo entry and nothing on the status
    /// line; a failed write is logged once for the run.
    async fn handle_auto_logbook(
        &self,
        ctx: &MutationContext,
        days: u32,
        now: chrono::DateTime<chrono::Utc>,
    ) -> MutationOutcome {
        let mut workspace = ctx.workspace.clone();
        let changes =
            commands::sweep_stale_logbook(&mut workspace.tasks, &mut workspace.projects, now, days);
        let logged = logged_ids(&changes);
        let commit = Commit::new("Auto-move to Logbook", workspace, changes)
            .rebuilding_sidebar()
            .unrecorded();
        let outcome = self.commit(ctx, commit).await;
        finish_auto_logbook(outcome, logged, days)
    }
    async fn handle_uncomplete_logbook(
        &self,
        ctx: &MutationContext,
        task_id: String,
    ) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();
        let changes = commands::uncomplete_logbook(&mut workspace.tasks, &task_id, &now);
        let commit = Commit::new("Uncomplete task", workspace, changes).rebuilding_sidebar();
        self.commit(ctx, commit).await
    }

    /// Task → new project. One undo entry, one push batch; a refusal writes
    /// nothing and says why.
    async fn handle_promote_task(
        &self,
        ctx: &MutationContext,
        id: String,
        area_id: Option<String>,
    ) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let ids = conversion_ids();
        let mut workspace = ctx.workspace.clone();
        match commands::promote_task(&mut workspace, &id, area_id, &ids, &now) {
            Ok(changes) => {
                let commit =
                    Commit::new("Convert to project", workspace, changes).rebuilding_sidebar();
                let outcome = self.commit(ctx, commit).await;
                with_success(outcome, Feedback::ConvertedToProject)
            }
            Err(refusal) => MutationOutcome::notice(refusal.reason()),
        }
    }
    /// Project → new task at `target`; same contract as promote.
    async fn handle_demote_project(
        &self,
        ctx: &MutationContext,
        id: String,
        target: LocationTarget,
    ) -> MutationOutcome {
        let now = chrono::Utc::now().to_rfc3339();
        let ids = conversion_ids();
        let mut workspace = ctx.workspace.clone();
        match commands::demote_project(&mut workspace, &id, &target, &ids, &now) {
            Ok(changes) => {
                let commit =
                    Commit::new("Convert to task", workspace, changes).rebuilding_sidebar();
                let outcome = self.commit(ctx, commit).await;
                with_success(outcome, Feedback::ConvertedToTask)
            }
            Err(refusal) => MutationOutcome::notice(refusal.reason()),
        }
    }
}

/// `outcome` with `feedback` on the status line, unless its write failed
/// (then the save-failed words stay).
fn with_success(mut outcome: MutationOutcome, feedback: Feedback) -> MutationOutcome {
    if !outcome.is_failure() {
        outcome.say(feedback);
    }
    outcome
}

/// The rows an auto-logbook change logs, sorted (both handlers agree).
pub(super) fn logged_ids(changes: &ChangeSet) -> Vec<(EntityKind, String)> {
    let mut ids: Vec<(EntityKind, String)> = changes
        .updated_tasks
        .iter()
        .map(|t| (EntityKind::Tasks, t.id.clone()))
        .chain(
            changes
                .updated_projects
                .iter()
                .map(|p| (EntityKind::Projects, p.id.clone())),
        )
        .collect();
    ids.sort_by(|a, b| (a.0.as_store_name(), &a.1).cmp(&(b.0.as_store_name(), &b.1)));
    ids
}

/// Land a plan write: `write.changes` over `ctx`'s plans, its undo entry
/// only when `write.record_undo`, its status line only once it landed.
pub(super) async fn write_plans<H: MutationHandler + ?Sized>(
    handler: &H,
    ctx: &MutationContext,
    write: app::PlanWrite,
) -> MutationOutcome {
    let mut outcome = if write.changes.is_empty() {
        MutationOutcome::default()
    } else {
        let mut workspace = ctx.workspace.clone();
        plans::apply_changes(&mut workspace.plans, &write.changes);
        let commit = Commit::new(&write.label, workspace, write.changes).rebuilding_sidebar();
        let commit = if write.record_undo {
            commit
        } else {
            commit.unrecorded()
        };
        handler.commit(ctx, commit).await
    };
    // The write's own words only when it landed (a failure says so).
    if !outcome.is_failure()
        && let Some(text) = write.feedback
    {
        outcome.say(Feedback::Notice(text));
    }
    outcome
}

/// The auto-logbook outcome, whichever handler wrote it: no undo entry,
/// nothing on the status line (a failure is logged once), and every undo /
/// redo entry touching a logged row forgotten. Those hold pre-sweep
/// snapshots; replaying one would write `isLogged = false` back and push it.
pub(super) fn finish_auto_logbook(
    mut outcome: MutationOutcome,
    logged: Vec<(EntityKind, String)>,
    days: u32,
) -> MutationOutcome {
    let count = logged.len();
    if outcome.is_failure() {
        log::warn!("[auto-logbook] Could not move the completed items to the Logbook this run");
    } else if outcome.landed.is_some() {
        log::info!("[auto-logbook] Moved {count} item(s) completed over {days} day(s) ago");
        outcome.effects.push(UiEffect::ForgetUndo(logged));
    }
    outcome.undo = None;
    outcome.feedback = None;
    outcome
}
