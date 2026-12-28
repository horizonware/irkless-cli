//! Store-backed Trash handlers: trash, restore, permanent delete, Empty
//! Trash, and the header delete that bypasses Trash. Split out of
//! `store_handler.rs` (over its size budget); the `MutationHandler` trait
//! methods there delegate here.

use super::StoreHandler;
use crate::app::feedback::Feedback;
use crate::app::mutation_outcome::{Landed, MutationContext, MutationOutcome, UiEffect};
use crate::core::commands::{self, ChangeSet, TrashEntity};
use crate::core::entity::EntityKind;
use crate::core::workspace::WorkspaceData;
use crate::store::Store;

impl StoreHandler {
    /// Judged by the rows as they are stored, not by `ctx`: another process
    /// may have restored the item, or given the project other tasks. There is
    /// no way back from this.
    pub(super) async fn permanent_delete(
        &self,
        _ctx: &MutationContext,
        target: TrashEntity,
    ) -> MutationOutcome {
        let deleted = {
            let store = self.store.lock().await;
            delete_stored(&store, &target)
        };
        let (workspace, changes) = match deleted {
            Ok(Some(deleted)) => deleted,
            Ok(None) => {
                return MutationOutcome {
                    feedback: Some(Feedback::NotInTrash),
                    ..MutationOutcome::default()
                };
            }
            Err(e) => return MutationOutcome::save_failed(&e),
        };
        self.signal_change();
        // No undo entry, and no older entry may resurrect the row either:
        // the server's DELETE is irreversible (spec). Nor may one put a task
        // back into the deleted project.
        let let_go = changes.updated_tasks.into_iter().map(|task| task.id);
        let tasks = changes.deleted_task_ids.into_iter().chain(let_go);
        let projects = changes.deleted_project_ids.into_iter();
        let gone = tasks
            .map(|id| (EntityKind::Tasks, id))
            .chain(projects.map(|id| (EntityKind::Projects, id)))
            .collect();
        MutationOutcome {
            landed: Some(Landed {
                workspace,
                rebuild_sidebar: true,
            }),
            feedback: Some(Feedback::DeletedPermanently),
            effects: vec![UiEffect::ForgetUndo(gone)],
            ..MutationOutcome::default()
        }
    }

    pub(super) async fn empty_trash(&self, ctx: &MutationContext) -> MutationOutcome {
        let Some(client) = &self.client else {
            return MutationOutcome {
                feedback: Some(Feedback::EmptyTrashOffline),
                ..MutationOutcome::default()
            };
        };
        let mut gone = trashed_rows(&ctx.workspace);
        if let Err(e) = client.empty_trash().await {
            log::error!("Empty trash failed: {e:#}");
            return MutationOutcome {
                feedback: Some(Feedback::EmptyTrashFailed),
                ..MutationOutcome::default()
            };
        }
        // Server already removed the rows; drop them locally with no
        // per-row DELETE and no undo entry — and forget any older entry that
        // could PUT one of them back.
        let (removed, workspace) = {
            let store = self.store.lock().await;
            let _held = store.hold();
            // Another window may have moved more there.
            if let Some(stored) = Self::log_store_result("read the trash", store.load_workspace()) {
                gone.extend(trashed_rows(&stored));
            }
            let removed = Self::log_store_result("empty trash locally", store.remove_all_trashed())
                .unwrap_or(gone.len());
            {
                let reloaded = store.load_workspace();
                (
                    removed,
                    Self::log_store_result("reload the trash", reloaded),
                )
            }
        };
        MutationOutcome {
            landed: workspace.map(|workspace| Landed {
                workspace,
                rebuild_sidebar: true,
            }),
            feedback: Some(Feedback::TrashEmptied(removed)),
            effects: vec![UiEffect::ForgetUndo(gone)],
            ..MutationOutcome::default()
        }
    }
}

fn trashed_rows(workspace: &WorkspaceData) -> Vec<(EntityKind, String)> {
    let tasks = workspace.tasks.iter().filter(|t| t.is_trashed);
    let projects = workspace.projects.iter().filter(|p| p.is_trashed);
    tasks
        .map(|t| (EntityKind::Tasks, t.id.clone()))
        .chain(projects.map(|p| (EntityKind::Projects, p.id.clone())))
        .collect()
}

/// Delete `target` and give what is left and what went. `None`: it isn't in
/// the Trash.
fn delete_stored(
    store: &Store,
    target: &TrashEntity,
) -> anyhow::Result<Option<(WorkspaceData, ChangeSet)>> {
    let _held = store.hold()?;
    let mut workspace = store.load_workspace()?;
    let now = chrono::Utc::now().to_rfc3339();
    let Some(changes) = commands::delete_trashed(&mut workspace, target, &now) else {
        return Ok(None);
    };
    StoreHandler::write_batch(store, &changes)?;
    Ok(Some((workspace, changes)))
}

#[cfg(test)]
mod tests {
    use super::super::handler_tests::{harness, store_task, task_needs_sync};
    use super::*;
    use crate::app::App;
    use crate::models::{Task, TaskType};
    use crate::runtime::mutations::MutationHandler;
    use crate::sync;

    #[tokio::test]
    async fn trash_then_undo_restores_and_redo_retrashes() {
        let (h, mut app, _tmp, mut rx) = harness();
        app.apply_outcome(
            h.handle_trash_task(&app.mutation_context(), "t1".to_string())
                .await,
        );

        let t = store_task(&h).expect("trashed row stays in the store");
        assert!(t.is_trashed);
        assert!(t.trashed_at.is_some(), "provisional stamp");
        assert!(t.trashed_batch_id.is_some(), "batch id generated");
        assert!(task_needs_sync(&h), "queued as an update");
        assert!(app.data.tasks.is_empty(), "gone from the live cache");
        assert_eq!(app.data.trashed_tasks.len(), 1);
        assert!(matches!(
            rx.try_recv(),
            Ok(sync::SyncCommand::EntityChanged)
        ));
        assert_eq!(app.undo.feedback.as_deref(), Some("Moved 1 task to Trash"));

        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &h,
            crate::undo::Direction::Undo,
        )
        .await;
        let t = store_task(&h).unwrap();
        assert!(!t.is_trashed, "undo of a trash is the restore");
        assert!(t.trashed_at.is_none() && t.trashed_batch_id.is_none());
        assert_eq!(app.data.tasks.len(), 1);
        assert!(app.data.trashed_tasks.is_empty());
        assert_eq!(app.undo.feedback.as_deref(), Some("Undo: Move to Trash"));

        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &h,
            crate::undo::Direction::Redo,
        )
        .await;
        assert!(store_task(&h).unwrap().is_trashed, "redo re-trashes");
        assert!(task_needs_sync(&h), "replay taints for sync");
    }

    #[tokio::test]
    async fn restore_clears_trash_fields_and_is_one_undo_step() {
        let (h, mut app, _tmp, _rx) = harness();
        app.apply_outcome(
            h.handle_trash_task(&app.mutation_context(), "t1".to_string())
                .await,
        );
        app.apply_outcome(
            h.handle_restore(
                &app.mutation_context(),
                vec![TrashEntity::Task("t1".to_string())],
            )
            .await,
        );

        let t = store_task(&h).unwrap();
        assert!(!t.is_trashed && t.trashed_batch_id.is_none());
        assert_eq!(app.data.tasks.len(), 1);
        assert_eq!(app.undo.feedback.as_deref(), Some("Restored 1 item"));

        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &h,
            crate::undo::Direction::Undo,
        )
        .await;
        assert!(
            store_task(&h).unwrap().is_trashed,
            "undo of a restore re-trashes"
        );
    }

    /// A permanent delete whose local write failed deleted nothing: it says
    /// so, and older undo entries for the row survive.
    #[tokio::test]
    async fn a_failed_permanent_delete_says_so_and_keeps_undo() {
        let (h, mut app, tmp, _rx) = harness();
        app.apply_outcome(
            h.handle_trash_task(&app.mutation_context(), "t1".to_string())
                .await,
        );
        std::fs::write(tmp.path().join("tasks.blocked"), "").unwrap();

        app.apply_outcome(
            h.handle_permanent_delete(&app.mutation_context(), TrashEntity::Task("t1".to_string()))
                .await,
        );

        assert_eq!(
            app.undo.feedback.as_deref(),
            Some(crate::app::feedback::SAVE_FAILED)
        );
        assert_eq!(app.data.trashed_tasks.len(), 1, "nothing was deleted");
        let view = app.undo.history.resolve_undo_view(&app.current_view_key());
        assert!(view.is_some(), "the trash entry is still undoable");
    }

    #[tokio::test]
    async fn permanent_delete_tombstones_and_records_no_undo_entry() {
        let (h, mut app, _tmp, _rx) = harness();
        // An unrelated entry that must survive.
        app.apply_outcome(
            h.handle_toggle_flag(&app.mutation_context(), "t1".to_string())
                .await,
        );
        app.apply_outcome(
            h.handle_toggle_flag(&app.mutation_context(), "t1".to_string())
                .await,
        );
        app.apply_outcome(
            h.handle_trash_task(&app.mutation_context(), "t1".to_string())
                .await,
        );

        app.apply_outcome(
            h.handle_permanent_delete(&app.mutation_context(), TrashEntity::Task("t1".to_string()))
                .await,
        );
        assert!(
            store_task(&h).is_none(),
            "tombstoned (filtered from the workspace)"
        );
        assert!(task_needs_sync(&h), "a DELETE is queued for the next sync");
        assert!(app.data.trashed_tasks.is_empty());
        assert_eq!(app.undo.feedback.as_deref(), Some("Deleted permanently"));

        // No entry was recorded for the delete, and the earlier entries that
        // reference the row are gone too — undo can never resurrect it.
        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &h,
            crate::undo::Direction::Undo,
        )
        .await;
        assert_eq!(app.undo.feedback.as_deref(), Some("Nothing to undo"));
        assert!(store_task(&h).is_none(), "nothing resurrected");
    }

    #[tokio::test]
    async fn empty_trash_offline_refuses_without_touching_the_store() {
        let (h, mut app, _tmp, _rx) = harness();
        app.apply_outcome(
            h.handle_trash_task(&app.mutation_context(), "t1".to_string())
                .await,
        );

        app.apply_outcome(h.handle_empty_trash(&app.mutation_context()).await);

        assert!(store_task(&h).unwrap().is_trashed, "still in the store");
        assert_eq!(app.data.trashed_tasks.len(), 1);
        assert_eq!(
            app.undo.feedback.as_deref(),
            Some("Empty Trash needs a connection")
        );
    }

    /// Turn the harness's seeded `t1` into a header, in store and app alike.
    async fn make_t1_a_header(h: &StoreHandler, app: &mut App) {
        let store = h.store.lock().await;
        store
            .update_entity::<Task>("t1", |t| {
                t.task_type = Some(TaskType::Header);
            })
            .unwrap();
        store.mark_synced::<Task>("t1").unwrap();
        app.data.tasks[0].task_type = Some(TaskType::Header);
    }

    #[tokio::test]
    async fn header_delete_tombstones_and_undo_before_push_brings_it_back() {
        let (h, mut app, _tmp, _rx) = harness();
        make_t1_a_header(&h, &mut app).await;

        app.apply_outcome(
            h.handle_delete_header(&app.mutation_context(), "t1".to_string())
                .await,
        );
        assert!(store_task(&h).is_none(), "tombstoned, not trashed");
        assert!(task_needs_sync(&h), "a DELETE is queued");
        assert!(app.data.tasks.is_empty());
        assert!(app.data.trashed_tasks.is_empty(), "never in Trash");
        assert_eq!(
            app.undo.feedback.as_deref(),
            Some("Header deleted — Ctrl+Z to undo")
        );

        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &h,
            crate::undo::Direction::Undo,
        )
        .await;
        let t = store_task(&h).expect("undo cancels the pending DELETE");
        assert!(t.is_header() && !t.is_trashed);
        assert!(task_needs_sync(&h), "re-pushed as an upsert");
        assert_eq!(app.data.tasks.len(), 1);
    }

    #[tokio::test]
    async fn header_undo_after_the_delete_was_pushed_recreates_by_upsert() {
        let (h, mut app, _tmp, _rx) = harness();
        make_t1_a_header(&h, &mut app).await;
        app.apply_outcome(
            h.handle_delete_header(&app.mutation_context(), "t1".to_string())
                .await,
        );
        // The push landed: the sync layer drops the tombstone.
        h.store.lock().await.remove_entity::<Task>("t1").unwrap();

        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &h,
            crate::undo::Direction::Undo,
        )
        .await;
        let t = store_task(&h).expect("re-created");
        assert!(t.is_header());
        assert!(task_needs_sync(&h), "PUT re-creates the purged id");
    }

    #[tokio::test]
    async fn header_delete_refuses_a_task() {
        let (h, mut app, _tmp, _rx) = harness();
        app.apply_outcome(
            h.handle_delete_header(&app.mutation_context(), "t1".to_string())
                .await,
        );
        assert!(store_task(&h).is_some(), "a task never bypasses Trash");
        assert!(app.undo.feedback.is_none());
    }
}
