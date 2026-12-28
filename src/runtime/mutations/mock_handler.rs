//! In-memory mock mutation handler.

use super::commit::settle;
use super::{
    Commit, HistoryRequest, MutationHandler, QuickAddRequest, build_header_task, collection_saved,
    create_task_commit, next_sort_order, quick_add_task,
};
use std::sync::Arc;

use crate::api::Client;
use crate::app::feedback::Feedback;
use crate::app::mutation_outcome::{
    HistoryStep, Landed, MutationContext, MutationOutcome, UiEffect, UndoRecord,
};
use crate::app::{self};
use crate::core::commands::{self, DeleteAreaMode, TagEditPatch, TrashEntity};
use crate::core::entity::EntityKind;
use crate::core::quick_add;
use crate::models::{Area, Project, Task};
use crate::undo::Direction;

/// Mock mutation handler — applies changes to local state only.
pub(crate) struct MockHandler;

#[async_trait::async_trait(?Send)]
impl MutationHandler for MockHandler {
    /// In memory, but by the store's rules: settle, record undo against the
    /// cached pre-image, apply.
    async fn commit(&self, ctx: &MutationContext, commit: Commit<'_>) -> MutationOutcome {
        let Commit {
            label,
            is_reorder,
            mut workspace,
            mut changes,
            mut rebuild_sidebar,
            record_undo,
        } = commit;
        if changes.is_empty() {
            return MutationOutcome::default();
        }
        let before = &ctx.workspace;
        let now = chrono::Utc::now();
        let typed = commands::typed_tag_ids(&changes);
        commands::save_typed_tags(&mut changes, &typed, &before.tags, &mut workspace.tags, now);
        rebuild_sidebar |= !typed.is_empty();
        for task in &mut workspace.tasks {
            let mut changed = changes.added_tasks.iter().chain(&changes.updated_tasks);
            if let Some(changed) = changed.find(|t| t.id == task.id) {
                task.tags.clone_from(&changed.tags);
            }
        }
        let now = now.to_rfc3339();
        let follow_ups = settle(&before.tasks, &mut workspace, &mut changes, &now);
        let ops = crate::undo::ops_from_changeset(before, &changes, is_reorder);
        MutationOutcome {
            landed: Some(Landed {
                workspace,
                rebuild_sidebar,
            }),
            undo: record_undo.then(|| UndoRecord {
                label: label.to_string(),
                ops,
            }),
            feedback: follow_ups.map(Feedback::Notice),
            ..MutationOutcome::default()
        }
    }

    async fn handle_create_task(&self, ctx: &MutationContext, new_task: Task) -> MutationOutcome {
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
        let mut outcome = landed_unrecorded(workspace, &changes);
        if outcome.landed.is_some() {
            outcome.effects.push(UiEffect::ForgetCollapsedArea(id));
        }
        outcome
    }

    fn image_client(&self) -> Option<&Arc<Client>> {
        None
    }

    async fn handle_reconcile_missing_attachment(
        &self,
        _ctx: &MutationContext,
        _missing: crate::core::attachments::MissingFile,
    ) -> MutationOutcome {
        MutationOutcome::default()
    }

    async fn handle_missing_attachment(
        &self,
        _ctx: &MutationContext,
        _parent: crate::core::attachments::AttachParent,
        _attachment: crate::models::Attachment,
    ) -> MutationOutcome {
        MutationOutcome::default()
    }

    async fn handle_save_attachment(
        &self,
        _ctx: &MutationContext,
        request: crate::app::attachments::save::SaveRequest,
    ) -> MutationOutcome {
        super::save_attachment::save(None, request)
            .await
            .unwrap_or_default()
    }

    async fn handle_upload_attachment(
        &self,
        _ctx: &MutationContext,
        _parent: crate::core::attachments::AttachParent,
        _path: std::path::PathBuf,
    ) -> MutationOutcome {
        // Mock mode has no server: refuse like an offline session.
        offline(Feedback::AttachmentsOffline)
    }

    async fn handle_delete_attachment(
        &self,
        _ctx: &MutationContext,
        _parent: crate::core::attachments::AttachParent,
        _attachment_id: String,
    ) -> MutationOutcome {
        offline(Feedback::AttachmentsOffline)
    }

    async fn handle_set_recurrence(
        &self,
        _ctx: &MutationContext,
        _write: crate::app::RecurrenceWrite,
    ) -> MutationOutcome {
        // Mock mode has no server: refuse like an offline session.
        MutationOutcome::notice(crate::core::recurrence::OFFLINE_TEXT)
    }

    async fn handle_stop_recurrence(
        &self,
        _ctx: &MutationContext,
        _template_id: String,
    ) -> MutationOutcome {
        MutationOutcome::notice(crate::core::recurrence::OFFLINE_TEXT)
    }

    async fn handle_fetch_template(
        &self,
        _ctx: &MutationContext,
        _instance_id: String,
    ) -> MutationOutcome {
        MutationOutcome::notice(crate::core::recurrence::OFFLINE_TEXT)
    }

    async fn handle_save_tag(
        &self,
        ctx: &MutationContext,
        id: Option<String>,
        patch: TagEditPatch,
    ) -> MutationOutcome {
        let mut workspace = ctx.workspace.clone();
        let now = chrono::Utc::now();
        let (label, changes) = match id {
            Some(id) => (
                "Edit tag",
                commands::edit_tag(&mut workspace.tags, &mut workspace.tasks, &id, patch, now),
            ),
            None => (
                "Create tag",
                commands::create_tag(
                    &mut workspace.tags,
                    uuid::Uuid::new_v4().to_string(),
                    patch,
                    now,
                ),
            ),
        };
        let commit = Commit::new(label, workspace, changes).rebuilding_sidebar();
        self.commit(ctx, commit).await
    }

    async fn handle_delete_tag(&self, ctx: &MutationContext, id: String) -> MutationOutcome {
        let mut workspace = ctx.workspace.clone();
        let changes = commands::delete_tag(
            &mut workspace.tags,
            &mut workspace.tasks,
            &id,
            chrono::Utc::now(),
        );
        let commit = Commit::new("Delete tag", workspace, changes).rebuilding_sidebar();
        self.commit(ctx, commit).await
    }

    async fn handle_quick_add(
        &self,
        ctx: &MutationContext,
        request: QuickAddRequest,
    ) -> MutationOutcome {
        let QuickAddRequest { state, orders } = request;
        // Indent → subtask, same classification as the store-backed handler.
        let parsed = quick_add::parse_lines(&state.lines);

        if parsed.is_empty() {
            return MutationOutcome::default();
        }

        let now = chrono::Utc::now().to_rfc3339();
        let mut workspace = ctx.workspace.clone();
        let mut ids: Vec<String> = Vec::with_capacity(parsed.len());
        for (i, line) in parsed.into_iter().enumerate() {
            let parent_id = line.parent.map(|p| ids[p].clone());
            let new_task = quick_add_task(
                line.title,
                orders.get(i).cloned(),
                &state.location,
                parent_id,
                ctx.focus_area.as_deref(),
                &now,
            );
            ids.push(new_task.id.clone());
            workspace.tasks.push(new_task);
        }
        landed(workspace, false)
    }

    async fn handle_save_collection(
        &self,
        ctx: &MutationContext,
        data: app::CollectionSaveData,
    ) -> MutationOutcome {
        let collection = match &data.editing_id {
            Some(id) => {
                let Some(mut collection) = ctx.collections.iter().find(|c| c.id == *id).cloned()
                else {
                    return MutationOutcome {
                        effects: vec![UiEffect::RebuildSidebar],
                        ..MutationOutcome::default()
                    };
                };
                collection.name = data.name;
                collection.match_logic = Some(data.match_logic);
                collection.filter_rules = Some(data.filter_rules);
                collection
            }
            None => crate::models::Collection {
                id: uuid::Uuid::new_v4().to_string(),
                name: data.name,
                icon: Some("folder".to_string()),
                filter_rules: Some(data.filter_rules),
                match_logic: Some(data.match_logic),
                sort_order: next_sort_order(&ctx.collections),
                created_at: None,
                updated_at: None,
            },
        };
        collection_saved(collection)
    }

    async fn handle_create_entity(
        &self,
        ctx: &MutationContext,
        pending: app::PendingCreateEntity,
    ) -> MutationOutcome {
        let mut workspace = ctx.workspace.clone();
        let rebuild_sidebar = match pending {
            app::PendingCreateEntity::Area { id, name, order } => {
                workspace.areas.push(Area {
                    id,
                    name,
                    notes: None,
                    order: Some(order),
                    created_at: None,
                    updated_at: None,
                    cue_color: None,
                });
                true
            }
            app::PendingCreateEntity::Project {
                id,
                name,
                order,
                area_id,
            } => {
                workspace.projects.push(Project {
                    id,
                    name,
                    area_id,
                    order: Some(order),
                    ..Default::default()
                });
                true
            }
            app::PendingCreateEntity::Header {
                id,
                title,
                order,
                project_id,
                area_id,
            } => {
                let now = chrono::Utc::now().to_rfc3339();
                let header = build_header_task(id, title, order, project_id, area_id, &now);
                workspace.tasks.push(header);
                false
            }
        };
        landed(workspace, rebuild_sidebar)
    }

    async fn handle_history(
        &self,
        ctx: &MutationContext,
        request: HistoryRequest,
    ) -> MutationOutcome {
        let HistoryRequest { dir, view, entry } = request;
        let mut workspace = ctx.workspace.clone();
        crate::undo::apply_to_workspace(&mut workspace, &entry, dir);
        let feedback = match dir {
            Direction::Undo => Feedback::Undone {
                label: entry.label,
                kept: 0,
                kept_tag: entry
                    .ops
                    .iter()
                    .filter_map(crate::undo::created_tag)
                    .any(|tag| workspace.tags.iter().any(|t| t.id == tag.id)),
            },
            Direction::Redo => Feedback::Redone(entry.label),
        };
        MutationOutcome {
            landed: Some(Landed {
                workspace,
                rebuild_sidebar: true,
            }),
            history: Some(HistoryStep { dir, view }),
            feedback: Some(feedback),
            ..MutationOutcome::default()
        }
    }

    async fn handle_permanent_delete(
        &self,
        ctx: &MutationContext,
        target: TrashEntity,
    ) -> MutationOutcome {
        let mut workspace = ctx.workspace.clone();
        let now = chrono::Utc::now().to_rfc3339();
        let Some(changes) = commands::delete_trashed(&mut workspace, &target, &now) else {
            return MutationOutcome {
                feedback: Some(Feedback::NotInTrash),
                ..MutationOutcome::default()
            };
        };
        // Like the store: nothing may resurrect a permanently deleted row, or
        // put a task back into it.
        let let_go = changes.updated_tasks.iter().map(|task| &task.id);
        let gone: Vec<(EntityKind, String)> = changes
            .deleted_task_ids
            .iter()
            .chain(let_go)
            .map(|id| (EntityKind::Tasks, id.clone()))
            .chain(
                changes
                    .deleted_project_ids
                    .iter()
                    .map(|id| (EntityKind::Projects, id.clone())),
            )
            .collect();
        let mut outcome = landed_unrecorded(workspace, &changes);
        if outcome.landed.is_some() {
            outcome.effects.push(UiEffect::ForgetUndo(gone));
            outcome.feedback = Some(Feedback::DeletedPermanently);
        }
        outcome
    }

    async fn handle_empty_trash(&self, ctx: &MutationContext) -> MutationOutcome {
        let mut workspace = ctx.workspace.clone();
        workspace.tasks.retain(|t| !t.is_trashed);
        workspace.projects.retain(|p| !p.is_trashed);
        landed(workspace, true)
    }
}

/// The mock's in-memory write with no undo entry: the workspace and a
/// sidebar rebuild when anything changed.
fn landed_unrecorded(
    workspace: crate::core::workspace::WorkspaceData,
    changes: &commands::ChangeSet,
) -> MutationOutcome {
    if changes.is_empty() {
        return MutationOutcome::default();
    }
    landed(workspace, true)
}

/// Nothing written; the offline refusal on the status line.
fn offline(feedback: Feedback) -> MutationOutcome {
    MutationOutcome {
        feedback: Some(feedback),
        ..MutationOutcome::default()
    }
}

/// The mock's in-memory write with no undo entry.
fn landed(
    workspace: crate::core::workspace::WorkspaceData,
    rebuild_sidebar: bool,
) -> MutationOutcome {
    MutationOutcome {
        landed: Some(Landed {
            workspace,
            rebuild_sidebar,
        }),
        ..MutationOutcome::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::models::Task;
    use tempfile::TempDir;

    fn app_with(tasks: Vec<Task>) -> (App, TempDir) {
        let tmp = TempDir::new().unwrap();
        let app = App::new(
            vec![],
            vec![],
            tasks,
            vec![],
            Some(tmp.path().to_path_buf()),
        );
        (app, tmp)
    }

    fn task(id: &str) -> Task {
        Task {
            id: id.to_string(),
            title: id.to_string(),
            is_in_inbox: true,
            ..Task::default()
        }
    }

    /// The mock commits through the same seam as the store, so a change it
    /// makes is undoable (it used to record nothing).
    #[tokio::test]
    async fn mock_commit_records_undo() {
        let (mut app, _tmp) = app_with(vec![task("t1")]);
        app.apply_outcome(
            MockHandler
                .handle_toggle_flag(&app.mutation_context(), "t1".into())
                .await,
        );
        assert!(app.data.tasks[0].is_flagged);

        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &MockHandler,
            crate::undo::Direction::Undo,
        )
        .await;
        assert!(!app.data.tasks[0].is_flagged);
        assert_eq!(app.undo.feedback.as_deref(), Some("Undo: Toggle flag"));
    }
}
