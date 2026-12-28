//! Store-backed tag create / edit / delete (openspec
//! `add-cli-tag-management`). One call = one `ChangeSet` = one undo entry,
//! including the embedded `Task.tags` patches and children-to-root.

use super::StoreHandler;
use crate::app::feedback::Feedback;
use crate::app::mutation_outcome::{MutationContext, MutationOutcome};
use crate::core::commands::{self, ChangeSet, TagEditPatch};
use crate::runtime::mutations::Commit;

impl StoreHandler {
    /// `id == None` creates the tag.
    pub(super) async fn save_tag(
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
        let commit = Commit::new(label, workspace, changes.clone()).rebuilding_sidebar();
        let outcome = self.land(ctx, commit).await;
        self.with_store_copies(outcome, &changes).await
    }

    pub(super) async fn delete_tag(&self, ctx: &MutationContext, id: String) -> MutationOutcome {
        let mut workspace = ctx.workspace.clone();
        let changes = commands::delete_tag(
            &mut workspace.tags,
            &mut workspace.tasks,
            &id,
            chrono::Utc::now(),
        );
        let commit = Commit::new("Delete tag", workspace, changes.clone()).rebuilding_sidebar();
        let outcome = self.land(ctx, commit).await;
        self.with_store_copies(outcome, &changes).await
    }

    /// After the tag itself saved, bring the embedded copies in the store's
    /// tasks in line; a failure there says so on the status line.
    async fn with_store_copies(
        &self,
        mut outcome: MutationOutcome,
        changes: &ChangeSet,
    ) -> MutationOutcome {
        if !outcome.is_failure() && !self.refresh_store_copies(changes).await {
            outcome.feedback = Some(Feedback::TagCopiesFailed);
        }
        outcome
    }

    /// Brings the embedded tag copies in the STORE's tasks in line with a
    /// tag change, without dirtying any task (task PUTs are whole-row writes
    /// that could overwrite newer web edits; the server already updates its
    /// own links). The app cache gets the command's in-memory patch. Returns
    /// whether every copy was written.
    async fn refresh_store_copies(&self, changes: &ChangeSet) -> bool {
        if changes.is_empty() {
            return true;
        }
        let store = self.store.lock().await;
        let mut ok = true;
        for id in &changes.deleted_tag_ids {
            ok &= Self::log_store_result("strip deleted tag copies", store.strip_embedded_tag(id))
                .is_some();
        }
        ok &= Self::log_store_result(
            "refresh tag copies",
            store.refresh_embedded_tags(&changes.updated_tags),
        )
        .is_some();
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::super::handler_tests::harness;
    use super::super::*;
    use crate::sync::payload::task_to_api_json;

    fn tag(id: &str, name: &str, parent: Option<&str>) -> Tag {
        Tag {
            id: id.to_string(),
            name: name.to_string(),
            parent_id: parent.map(str::to_string),
            ..Tag::default()
        }
    }

    fn stored(h: &StoreHandler) -> crate::core::workspace::WorkspaceData {
        h.store.try_lock().unwrap().load_workspace().unwrap()
    }

    /// Tags home > garden, plus "errands"; "t1" carries home, garden and
    /// errands. Seeded in the store (synced) and in `App`.
    fn seed(h: &StoreHandler, app: &mut App) {
        let tags = vec![
            tag("home", "Home", None),
            tag("garden", "Garden", Some("home")),
            tag("errands", "errands", None),
        ];
        let mut t1 = app.data.tasks[0].clone();
        t1.tags = tags.clone();
        {
            let store = h.store.try_lock().unwrap();
            store.merge_snapshot(tags.clone()).unwrap();
            store.merge_snapshot(vec![t1.clone()]).unwrap();
        }
        app.data.tags = tags;
        app.data.tasks = vec![t1];
    }

    fn patch(t: &Tag) -> TagEditPatch {
        TagEditPatch {
            name: t.name.clone(),
            custom_color: t.custom_color.clone(),
            parent_id: t.parent_id.clone(),
        }
    }

    #[tokio::test]
    async fn rename_updates_tag_and_embedded_copy_and_one_undo_restores_both() {
        let (h, mut app, _tmp, _rx) = harness();
        seed(&h, &mut app);
        let mut p = patch(&app.data.tags[2]);
        p.name = "Errands".to_string();
        app.apply_outcome(
            h.save_tag(&app.mutation_context(), Some("errands".to_string()), p)
                .await,
        );

        let ws = stored(&h);
        assert!(ws.tags.iter().any(|t| t.name == "Errands"));
        let task = ws.tasks.iter().find(|t| t.id == "t1").unwrap();
        assert!(task.tags.iter().any(|t| t.name == "Errands"));
        assert!(app.data.tasks[0].tags.iter().any(|t| t.name == "Errands"));

        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &h,
            crate::undo::Direction::Undo,
        )
        .await;
        let ws = stored(&h);
        assert!(ws.tags.iter().any(|t| t.name == "errands"));
        let task = ws.tasks.iter().find(|t| t.id == "t1").unwrap();
        assert!(task.tags.iter().any(|t| t.name == "errands"));
        assert!(!task.tags.iter().any(|t| t.name == "Errands"));
        assert!(app.data.tags.iter().any(|t| t.name == "errands"));
        assert!(
            app.data.tasks[0].tags.iter().any(|t| t.name == "errands"),
            "one undo restores the embedded copy too"
        );
    }

    #[tokio::test]
    async fn recolour_then_redo_replays_the_edit() {
        let (h, mut app, _tmp, _rx) = harness();
        seed(&h, &mut app);
        let mut p = patch(&app.data.tags[0]);
        p.custom_color = Some("#3B82F6".to_string());
        app.apply_outcome(
            h.save_tag(&app.mutation_context(), Some("home".to_string()), p)
                .await,
        );
        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &h,
            crate::undo::Direction::Undo,
        )
        .await;
        assert_eq!(
            stored(&h)
                .tags
                .iter()
                .find(|t| t.id == "home")
                .unwrap()
                .custom_color,
            None
        );
        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &h,
            crate::undo::Direction::Redo,
        )
        .await;
        let ws = stored(&h);
        assert_eq!(
            ws.tags
                .iter()
                .find(|t| t.id == "home")
                .unwrap()
                .custom_color
                .as_deref(),
            Some("#3B82F6")
        );
        let task = ws.tasks.iter().find(|t| t.id == "t1").unwrap();
        assert_eq!(
            task.tags
                .iter()
                .find(|t| t.id == "home")
                .unwrap()
                .custom_color
                .as_deref(),
            Some("#3B82F6")
        );
    }

    #[tokio::test]
    async fn delete_roots_children_and_one_undo_restores_tag_children_and_links() {
        let (h, mut app, _tmp, _rx) = harness();
        seed(&h, &mut app);
        app.apply_outcome(
            h.delete_tag(&app.mutation_context(), "home".to_string())
                .await,
        );

        let ws = stored(&h);
        assert!(ws.tags.iter().all(|t| t.id != "home"));
        let garden = ws.tags.iter().find(|t| t.id == "garden").unwrap();
        assert_eq!(garden.parent_id, None);
        let task = ws.tasks.iter().find(|t| t.id == "t1").unwrap();
        assert!(task.tags.iter().all(|t| t.id != "home"));
        let body = serde_json::to_value(task_to_api_json(task)).unwrap();
        assert_eq!(body["tagIds"].as_array().unwrap().len(), 2);
        assert!(app.data.tags.iter().all(|t| t.id != "home"));

        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &h,
            crate::undo::Direction::Undo,
        )
        .await;
        let ws = stored(&h);
        assert!(ws.tags.iter().any(|t| t.id == "home"));
        let garden = ws.tags.iter().find(|t| t.id == "garden").unwrap();
        assert_eq!(garden.parent_id.as_deref(), Some("home"));
        let task = ws.tasks.iter().find(|t| t.id == "t1").unwrap();
        let ids: Vec<&str> = task.tags.iter().map(|t| t.id.as_str()).collect();
        assert!(ids.contains(&"home") && ids.contains(&"garden"));
        let g = task.tags.iter().find(|t| t.id == "garden").unwrap();
        assert_eq!(g.parent_id.as_deref(), Some("home"));
        // The restored tag and task are marked for push.
        assert!(StoreHandler::kind_needs_sync(
            &h.store.try_lock().unwrap(),
            EntityKind::Tasks,
            "t1"
        ));
    }

    #[tokio::test]
    async fn create_adds_a_tag_and_undo_removes_it() {
        let (h, mut app, _tmp, _rx) = harness();
        seed(&h, &mut app);
        let p = TagEditPatch {
            name: "Kitchen".to_string(),
            custom_color: None,
            parent_id: Some("home".to_string()),
        };
        app.apply_outcome(h.save_tag(&app.mutation_context(), None, p).await);
        let ws = stored(&h);
        let kitchen = ws.tags.iter().find(|t| t.name == "Kitchen").unwrap();
        assert_eq!(kitchen.parent_id.as_deref(), Some("home"));
        assert!(app.data.tags.iter().any(|t| t.name == "Kitchen"));

        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &h,
            crate::undo::Direction::Undo,
        )
        .await;
        assert!(stored(&h).tags.iter().all(|t| t.name != "Kitchen"));
    }

    #[tokio::test]
    async fn a_refused_save_writes_nothing() {
        let (h, mut app, _tmp, _rx) = harness();
        seed(&h, &mut app);
        let mut p = patch(&app.data.tags[0]);
        p.name = "ERRANDS".to_string();
        app.apply_outcome(
            h.save_tag(&app.mutation_context(), Some("home".to_string()), p)
                .await,
        );
        assert!(stored(&h).tags.iter().any(|t| t.name == "Home"));
        assert!(!StoreHandler::kind_needs_sync(
            &h.store.try_lock().unwrap(),
            EntityKind::Tags,
            "home"
        ));
    }

    use crate::core::sync_metadata::SyncState;

    /// Adds a synced task "t3" that carries no tag.
    fn seed_bystander(h: &StoreHandler, app: &mut App) {
        let t3 = Task {
            id: "t3".to_string(),
            title: "Bystander".to_string(),
            ..Task::default()
        };
        h.store
            .try_lock()
            .unwrap()
            .merge_snapshot(vec![app.data.tasks[0].clone(), t3.clone()])
            .unwrap();
        app.data.tasks.push(t3);
    }

    fn task_state(h: &StoreHandler, id: &str) -> SyncState {
        h.store
            .try_lock()
            .unwrap()
            .sync_state_of::<Task>(id)
            .unwrap()
            .unwrap()
    }

    #[tokio::test]
    async fn rename_leaves_carrying_tasks_synced_while_their_copies_change() {
        let (h, mut app, _tmp, _rx) = harness();
        seed(&h, &mut app);
        let mut p = patch(&app.data.tags[2]);
        p.name = "Errands".to_string();
        app.apply_outcome(
            h.save_tag(&app.mutation_context(), Some("errands".to_string()), p)
                .await,
        );

        assert_eq!(task_state(&h, "t1"), SyncState::Synced);
        let task = stored(&h).tasks.into_iter().find(|t| t.id == "t1").unwrap();
        assert!(task.tags.iter().any(|t| t.name == "Errands"));
        assert!(app.data.tasks[0].tags.iter().any(|t| t.name == "Errands"));
        assert!(StoreHandler::kind_needs_sync(
            &h.store.try_lock().unwrap(),
            EntityKind::Tags,
            "errands"
        ));
    }

    #[tokio::test]
    async fn delete_leaves_carrying_tasks_synced_with_the_link_stripped() {
        let (h, mut app, _tmp, _rx) = harness();
        seed(&h, &mut app);
        app.apply_outcome(
            h.delete_tag(&app.mutation_context(), "home".to_string())
                .await,
        );

        assert_eq!(task_state(&h, "t1"), SyncState::Synced);
        let task = stored(&h).tasks.into_iter().find(|t| t.id == "t1").unwrap();
        assert!(task.tags.iter().all(|t| t.id != "home"));
        let garden = task.tags.iter().find(|t| t.id == "garden").unwrap();
        assert_eq!(garden.parent_id, None, "orphaned child copy refreshed");
        assert!(app.data.tasks[0].tags.iter().all(|t| t.id != "home"));
    }

    #[tokio::test]
    async fn undo_of_delete_restores_links_and_dirties_only_the_carriers() {
        let (h, mut app, _tmp, _rx) = harness();
        seed(&h, &mut app);
        seed_bystander(&h, &mut app);
        app.apply_outcome(
            h.delete_tag(&app.mutation_context(), "home".to_string())
                .await,
        );
        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &h,
            crate::undo::Direction::Undo,
        )
        .await;

        let ws = stored(&h);
        let t1 = ws.tasks.iter().find(|t| t.id == "t1").unwrap();
        assert!(t1.tags.iter().any(|t| t.id == "home"));
        assert_eq!(task_state(&h, "t1"), SyncState::Updated, "t1 is pushed");
        assert_eq!(
            task_state(&h, "t3"),
            SyncState::Synced,
            "bystander untouched"
        );
        assert!(
            app.data
                .tasks
                .iter()
                .find(|t| t.id == "t1")
                .unwrap()
                .tags
                .iter()
                .any(|t| t.id == "home")
        );

        // Redo strips again, quietly.
        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &h,
            crate::undo::Direction::Redo,
        )
        .await;
        let t1 = stored(&h).tasks.into_iter().find(|t| t.id == "t1").unwrap();
        assert!(t1.tags.iter().all(|t| t.id != "home"));
        assert!(
            app.data
                .tasks
                .iter()
                .find(|t| t.id == "t1")
                .unwrap()
                .tags
                .iter()
                .all(|t| t.id != "home")
        );
    }

    #[tokio::test]
    async fn undo_and_redo_of_a_rename_keep_tasks_synced_with_matching_copies() {
        let (h, mut app, _tmp, _rx) = harness();
        seed(&h, &mut app);
        let mut p = patch(&app.data.tags[2]);
        p.name = "Errands".to_string();
        app.apply_outcome(
            h.save_tag(&app.mutation_context(), Some("errands".to_string()), p)
                .await,
        );

        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &h,
            crate::undo::Direction::Undo,
        )
        .await;
        assert_eq!(task_state(&h, "t1"), SyncState::Synced);
        let t1 = stored(&h).tasks.into_iter().find(|t| t.id == "t1").unwrap();
        assert!(t1.tags.iter().any(|t| t.name == "errands"));
        assert!(app.data.tasks[0].tags.iter().any(|t| t.name == "errands"));

        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &h,
            crate::undo::Direction::Redo,
        )
        .await;
        assert_eq!(task_state(&h, "t1"), SyncState::Synced);
        let t1 = stored(&h).tasks.into_iter().find(|t| t.id == "t1").unwrap();
        assert!(t1.tags.iter().any(|t| t.name == "Errands"));
        assert!(app.data.tasks[0].tags.iter().any(|t| t.name == "Errands"));
    }

    const TAGS: u8 = 0;
    const TASKS: u8 = 1;

    /// Read one kind while another kind's file is broken.
    fn only(kind: u8) -> crate::core::workspace::WorkspaceKinds {
        crate::core::workspace::WorkspaceKinds {
            tasks: kind == TASKS,
            projects: false,
            areas: false,
            tags: kind == TAGS,
            plans: false,
        }
    }

    /// Block writes of one kind while its file stays readable.
    fn break_store_writes(tmp: &tempfile::TempDir, kind: EntityKind) {
        let name = format!("{}.blocked", kind.as_store_name());
        std::fs::write(tmp.path().join(name), "").unwrap();
    }

    #[tokio::test]
    async fn an_undo_whose_write_fails_says_so_instead_of_claiming_success() {
        let (h, mut app, tmp, _rx) = harness();
        seed(&h, &mut app);
        let mut p = patch(&app.data.tags[0]);
        p.custom_color = Some("#3B82F6".to_string());
        app.apply_outcome(
            h.save_tag(&app.mutation_context(), Some("home".to_string()), p)
                .await,
        );
        break_store_writes(&tmp, EntityKind::Tags);
        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &h,
            crate::undo::Direction::Undo,
        )
        .await;
        assert_eq!(
            app.undo.feedback.as_deref(),
            Some(crate::app::feedback::UNDO_FAILED)
        );
        // `cli-undo-redo` *Failed replay keeps the entry*: still undoable.
        let view = app.current_view_key();
        assert_eq!(
            app.undo.history.peek_undo(&view).map(|e| e.label.as_str()),
            Some("Edit tag")
        );
        assert!(app.undo.history.peek_redo(&view).is_none());
    }

    #[tokio::test]
    async fn a_redo_whose_write_fails_says_so_instead_of_claiming_success() {
        let (h, mut app, tmp, _rx) = harness();
        seed(&h, &mut app);
        let mut p = patch(&app.data.tags[0]);
        p.custom_color = Some("#3B82F6".to_string());
        app.apply_outcome(
            h.save_tag(&app.mutation_context(), Some("home".to_string()), p)
                .await,
        );
        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &h,
            crate::undo::Direction::Undo,
        )
        .await;
        break_store_writes(&tmp, EntityKind::Tags);
        crate::runtime::mutations::dispatch::run_history(
            &mut app,
            &h,
            crate::undo::Direction::Redo,
        )
        .await;
        assert_eq!(
            app.undo.feedback.as_deref(),
            Some(crate::app::feedback::REDO_FAILED)
        );
        let view = app.current_view_key();
        assert!(
            app.undo.history.peek_redo(&view).is_some(),
            "the failed redo stays redoable"
        );
    }

    #[tokio::test]
    async fn a_tag_saved_but_whose_task_copies_fail_says_so() {
        let (h, mut app, tmp, _rx) = harness();
        seed(&h, &mut app);
        let mut p = patch(&app.data.tags[2]);
        p.name = "Errands".to_string();
        break_store_writes(&tmp, EntityKind::Tasks);
        app.apply_outcome(
            h.save_tag(&app.mutation_context(), Some("errands".to_string()), p)
                .await,
        );
        let store = h.store.try_lock().unwrap();
        let tags = store.load_workspace_kinds(only(TAGS)).unwrap().tags;
        assert!(
            tags.iter().any(|t| t.name == "Errands"),
            "the tag itself saved"
        );
        drop(store);
        assert_eq!(
            app.undo.feedback.as_deref(),
            Some(crate::app::feedback::TAG_COPIES_FAILED)
        );
    }

    #[tokio::test]
    async fn a_tag_save_that_fails_leaves_the_task_copies_alone() {
        let (h, mut app, tmp, _rx) = harness();
        seed(&h, &mut app);
        let mut p = patch(&app.data.tags[2]);
        p.name = "Errands".to_string();
        break_store_writes(&tmp, EntityKind::Tags);
        app.apply_outcome(
            h.save_tag(&app.mutation_context(), Some("errands".to_string()), p)
                .await,
        );
        let store = h.store.try_lock().unwrap();
        let tasks = store.load_workspace_kinds(only(TASKS)).unwrap().tasks;
        let t1 = tasks.iter().find(|t| t.id == "t1").unwrap();
        assert!(
            t1.tags.iter().any(|t| t.name == "errands"),
            "copy unchanged"
        );
        drop(store);
        assert_eq!(app.undo.feedback.as_deref(), Some(SAVE_FAILED));
    }
}
