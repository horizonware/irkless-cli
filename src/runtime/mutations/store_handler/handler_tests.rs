//! Store-backed handler tests: quick-add parsing and nesting, project
//! review, undo/redo and persistence-failure behaviour, reorder undo, and
//! collection save. Split out of `store_handler.rs` (over its size budget).

use super::*;
use crate::models::Collection;
use crate::store::Store;
use std::fs;
use tempfile::TempDir;
use tokio::sync::mpsc;

fn task(id: &str, title: &str) -> Task {
    Task {
        id: id.to_string(),
        title: title.to_string(),
        is_in_inbox: true,
        ..Default::default()
    }
}

fn project(id: &str) -> Project {
    Project {
        id: id.to_string(),
        name: id.to_string(),
        ..Default::default()
    }
}

/// Build a `StoreHandler` over a temp store seeded with one synced task,
/// plus an App holding that task.
pub(in crate::runtime::mutations) fn harness() -> (
    StoreHandler,
    App,
    TempDir,
    mpsc::Receiver<sync::SyncCommand>,
) {
    let tmp = TempDir::new().unwrap();
    let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
    store.merge_snapshot(vec![task("t1", "Original")]).unwrap();
    let (tx, rx) = mpsc::channel(16);
    let handler = StoreHandler {
        store: Arc::new(Mutex::new(store)),
        sync_cmd_tx: tx,
        client: None,
    };
    let app = App::new(
        vec![],
        vec![],
        vec![task("t1", "Original")],
        vec![],
        Some(tmp.path().to_path_buf()),
    );
    (handler, app, tmp, rx)
}

pub(super) fn store_task(h: &StoreHandler) -> Option<Task> {
    let store = h.store.try_lock().unwrap();
    store
        .load_workspace()
        .unwrap()
        .tasks
        .into_iter()
        .find(|t| t.id == "t1")
}

pub(super) fn task_needs_sync(h: &StoreHandler) -> bool {
    let store = h.store.try_lock().unwrap();
    StoreHandler::kind_needs_sync(&store, EntityKind::Tasks, "t1")
}

fn quick_add_state(lines: &[&str], location: Option<app::SidebarItem>) -> app::QuickAddState {
    app::QuickAddState {
        lines: lines.iter().map(|l| (*l).to_string()).collect(),
        cursor_line: 0,
        cursor_col: 0,
        location,
        active_field: app::QuickAddField::Text,
        show_location_picker: false,
        location_search: String::new(),
        location_filtered: vec![],
        location_selected: 0,
    }
}

#[tokio::test]
async fn a_change_whose_second_file_fails_writes_nothing_and_records_nothing() {
    let (h, mut app, tmp, mut rx) = harness();
    let tasks_before = fs::read_to_string(tmp.path().join("tasks.json")).unwrap();
    // Tasks are written before projects; this makes the
    // projects half of the change fail after the tasks half staged.
    fs::write(tmp.path().join("projects.blocked"), "").unwrap();
    let changes = ChangeSet {
        added_tasks: vec![task("t2", "Two")],
        updated_tasks: vec![task("t1", "Edited")],
        added_projects: vec![project("p1")],
        ..ChangeSet::default()
    };

    let workspace = app.data.full_workspace();
    let outcome = h
        .land(
            &app.mutation_context(),
            Commit::new("Test", workspace, changes),
        )
        .await;
    let saved = !outcome.is_failure();
    app.apply_outcome(outcome);

    assert!(!saved);
    assert_eq!(
        fs::read_to_string(tmp.path().join("tasks.json")).unwrap(),
        tasks_before,
        "the tasks half did not land on its own"
    );
    assert!(!tmp.path().join("projects.json").exists());
    let vk = app.current_view_key();
    assert!(
        app.undo.history.peek_undo(&vk).is_none(),
        "no undo for a change that never landed"
    );
    assert!(rx.try_recv().is_err(), "no sync signal");
    assert_eq!(app.undo.feedback.as_deref(), Some(SAVE_FAILED));
}

#[tokio::test]
async fn quick_add_that_saves_nothing_says_so_and_records_nothing() {
    let (h, mut app, tmp, mut rx) = harness();
    let tasks_file = tmp.path().join("tasks.json");
    fs::remove_file(&tasks_file).unwrap();
    fs::create_dir(&tasks_file).unwrap();

    app.apply_outcome(
        h.handle_quick_add(
            &app.mutation_context(),
            crate::runtime::mutations::QuickAddRequest::place(
                &app,
                quick_add_state(&["one", "two"], Some(app::SidebarItem::Today)),
            ),
        )
        .await,
    );

    assert_eq!(app.data.tasks.len(), 1, "only the seeded task");
    let vk = app.current_view_key();
    assert!(app.undo.history.peek_undo(&vk).is_none());
    assert!(rx.try_recv().is_err(), "no sync signal");
    assert_eq!(app.undo.feedback.as_deref(), Some(SAVE_FAILED));
}

#[tokio::test]
async fn quick_add_indented_lines_become_subtasks() {
    let (h, mut app, _tmp, _rx) = harness();

    app.apply_outcome(
        h.handle_quick_add(
            &app.mutation_context(),
            crate::runtime::mutations::QuickAddRequest::place(
                &app,
                quick_add_state(
                    &["Plan trip", "  Book flights", "\tPack bags", "Water plants"],
                    Some(app::SidebarItem::Today),
                ),
            ),
        )
        .await,
    );

    let stored = h.store.lock().await.load_workspace().unwrap().tasks;
    let by_title = |title: &str| {
        stored
            .iter()
            .find(|t| t.title == title)
            .unwrap_or_else(|| panic!("{title} not stored"))
            .clone()
    };

    let root = by_title("Plan trip");
    let flights = by_title("Book flights");
    let bags = by_title("Pack bags");
    let plants = by_title("Water plants");

    assert_eq!(root.parent_id, None);
    assert_eq!(plants.parent_id, None, "later root is not nested");
    assert_eq!(flights.parent_id.as_deref(), Some(root.id.as_str()));
    assert_eq!(
        bags.parent_id.as_deref(),
        Some(root.id.as_str()),
        "tab indent nests under the same root"
    );

    // New subtasks inherit (no own flags); roots take the view's status.
    assert!(root.is_in_today && plants.is_in_today);
    for sub in [&flights, &bags] {
        assert!(!sub.is_in_today && !sub.is_in_inbox && !sub.is_anytime);
    }

    // Sibling order follows input order via the bulk LexoRank ranks.
    let children = crate::core::subtasks::subtasks_of(&stored, &root.id);
    let titles: Vec<&str> = children.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, vec!["Book flights", "Pack bags"]);
}

#[tokio::test]
async fn quick_add_indented_first_line_becomes_a_root() {
    let (h, mut app, _tmp, _rx) = harness();

    app.apply_outcome(
        h.handle_quick_add(
            &app.mutation_context(),
            crate::runtime::mutations::QuickAddRequest::place(
                &app,
                quick_add_state(&["  Orphan", "  Follower"], Some(app::SidebarItem::Inbox)),
            ),
        )
        .await,
    );

    let stored = h.store.lock().await.load_workspace().unwrap().tasks;
    let orphan = stored.iter().find(|t| t.title == "Orphan").unwrap();
    let follower = stored.iter().find(|t| t.title == "Follower").unwrap();

    assert_eq!(orphan.parent_id, None);
    assert!(orphan.is_in_inbox);
    assert_eq!(follower.parent_id.as_deref(), Some(orphan.id.as_str()));
}

#[tokio::test]
async fn offline_handler_marks_project_reviewed_without_remote_client() {
    let tmp = TempDir::new().unwrap();
    let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
    store.merge_snapshot(vec![project("p1")]).unwrap();
    let (tx, mut rx) = mpsc::channel(16);
    let h = StoreHandler {
        store: Arc::new(Mutex::new(store)),
        sync_cmd_tx: tx,
        client: None,
    };
    let mut app = App::new(
        vec![],
        vec![project("p1")],
        vec![],
        vec![],
        Some(tmp.path().to_path_buf()),
    );

    app.apply_outcome(
        h.handle_mark_reviewed(&app.mutation_context(), "p1".to_string())
            .await,
    );

    assert!(app.data.projects[0].last_reviewed_at.is_some());
    let stored = h.store.lock().await.load_workspace().unwrap();
    assert!(stored.projects[0].last_reviewed_at.is_some());
    assert!(matches!(
        rx.try_recv(),
        Ok(sync::SyncCommand::EntityChanged)
    ));
}

#[tokio::test]
async fn complete_then_undo_restores_and_taints() {
    let (h, mut app, _tmp, _rx) = harness();
    app.apply_outcome(
        h.handle_toggle_completion(&app.mutation_context(), "t1".to_string())
            .await,
    );
    assert!(store_task(&h).unwrap().is_completed, "completed in store");

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    let t = store_task(&h).unwrap();
    assert!(!t.is_completed, "undo reverts completion");
    assert!(task_needs_sync(&h), "undo taints for sync");
    assert_eq!(
        app.undo.feedback.as_deref(),
        Some("Undo: Toggle completion")
    );

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Redo)
        .await;
    assert!(store_task(&h).unwrap().is_completed, "redo re-applies");
}

#[tokio::test]
async fn persistence_failure_does_not_apply_mutation_to_app_or_signal_sync() {
    let (h, mut app, tmp, mut rx) = harness();
    fs::write(tmp.path().join("tasks.json"), "{not valid json").unwrap();

    app.apply_outcome(
        h.handle_toggle_completion(&app.mutation_context(), "t1".to_string())
            .await,
    );

    assert!(
        !app.data.tasks[0].is_completed,
        "app state should remain unchanged when persistence fails"
    );
    assert!(
        rx.try_recv().is_err(),
        "failed persistence should not signal sync"
    );
}

#[tokio::test]
async fn reorder_then_undo_restores_order_even_with_optimistic_app() {
    let tmp = TempDir::new().unwrap();
    let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
    let mut t1 = task("t1", "First");
    t1.order = Some("0|a".to_string());
    store.merge_snapshot(vec![t1]).unwrap();
    let (tx, _rx) = mpsc::channel(16);
    let h = StoreHandler {
        store: Arc::new(Mutex::new(store)),
        sync_cmd_tx: tx,
        client: None,
    };
    let mut app_t1 = task("t1", "First");
    app_t1.order = Some("0|a".to_string());
    let mut app = App::new(
        vec![],
        vec![],
        vec![app_t1],
        vec![],
        Some(tmp.path().to_path_buf()),
    );

    // Simulate the UI optimistically mutating app BEFORE the handler runs
    // (exactly what commit_task_drag does).
    if let Some(t) = app.data.tasks.iter_mut().find(|t| t.id == "t1") {
        t.order = Some("0|z".to_string());
    }
    app.apply_outcome(
        h.handle_reorder_task(
            &app.mutation_context(),
            "t1".to_string(),
            TaskReorderPatch {
                order: "0|z".to_string(),
                project_id: None,
                area_id: None,
                parent: None,
                restore_status: None,
                carried: vec![],
            },
        )
        .await,
    );
    assert_eq!(store_task(&h).unwrap().order.as_deref(), Some("0|z"));

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert_eq!(
        store_task(&h).unwrap().order.as_deref(),
        Some("0|a"),
        "undo must restore the pre-reorder LexoRank despite optimistic app mutation"
    );
}

/// Spec scenario "Moving a parent": one undo restores the parent AND
/// every carried subtask.
#[tokio::test]
async fn parent_move_with_carried_subtasks_is_one_undo_step() {
    let tmp = TempDir::new().unwrap();
    let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
    let ranked = |id: &str, order: &str, parent: Option<&str>| {
        let mut t = task(id, id);
        t.order = Some(order.to_string());
        t.parent_id = parent.map(str::to_string);
        t
    };
    let rows = vec![
        ranked("p", "0|m", None),
        ranked("c1", "0|mi", Some("p")),
        ranked("c2", "0|mr", Some("p")),
    ];
    store.merge_snapshot(rows.clone()).unwrap();
    let (tx, _rx) = mpsc::channel(16);
    let h = StoreHandler {
        store: Arc::new(Mutex::new(store)),
        sync_cmd_tx: tx,
        client: None,
    };
    let mut app = App::new(vec![], vec![], rows, vec![], Some(tmp.path().to_path_buf()));
    let order_of = |h: &StoreHandler, id: &str| {
        let store = h.store.try_lock().unwrap();
        store
            .load_workspace()
            .unwrap()
            .tasks
            .into_iter()
            .find(|t| t.id == id)
            .and_then(|t| t.order)
            .unwrap()
    };

    app.apply_outcome(
        h.handle_reorder_task(
            &app.mutation_context(),
            "p".to_string(),
            TaskReorderPatch {
                order: "0|b".to_string(),
                project_id: None,
                area_id: None,
                parent: None,
                restore_status: None,
                carried: vec![
                    ("c1".to_string(), "0|bi".to_string()),
                    ("c2".to_string(), "0|br".to_string()),
                ],
            },
        )
        .await,
    );
    assert_eq!(order_of(&h, "p"), "0|b");
    assert_eq!(order_of(&h, "c1"), "0|bi");
    assert_eq!(order_of(&h, "c2"), "0|br");
    let c1 = app.data.tasks.iter().find(|t| t.id == "c1").unwrap();
    assert_eq!(
        c1.parent_id.as_deref(),
        Some("p"),
        "carried rows keep their parent"
    );

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert_eq!(order_of(&h, "p"), "0|m");
    assert_eq!(order_of(&h, "c1"), "0|mi");
    assert_eq!(order_of(&h, "c2"), "0|mr");
}

/// Spec "CLI Rank Write Guard": a patch rank equal to another row's is
/// re-resolved before it is stored.
#[tokio::test]
async fn reorder_patch_rank_passes_the_write_guard() {
    let tmp = TempDir::new().unwrap();
    let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
    let ranked = |id: &str, order: &str| {
        let mut t = task(id, id);
        t.order = Some(order.to_string());
        t
    };
    let rows = vec![ranked("a", "0|m"), ranked("b", "0|t"), ranked("x", "0|z")];
    store.merge_snapshot(rows.clone()).unwrap();
    let (tx, _rx) = mpsc::channel(16);
    let h = StoreHandler {
        store: Arc::new(Mutex::new(store)),
        sync_cmd_tx: tx,
        client: None,
    };
    let mut app = App::new(vec![], vec![], rows, vec![], Some(tmp.path().to_path_buf()));

    app.apply_outcome(
        h.handle_reorder_task(
            &app.mutation_context(),
            "x".to_string(),
            TaskReorderPatch {
                order: "0|m0".to_string(), // == a's rank in value
                project_id: None,
                area_id: None,
                parent: None,
                restore_status: None,
                carried: vec![],
            },
        )
        .await,
    );

    let x = app.data.tasks.iter().find(|t| t.id == "x").unwrap();
    let rank = x.order.as_deref().unwrap();
    let cmp = |a: &str, b: &str| crate::core::rank::key::compare_ranks(a, b).unwrap();
    assert!(
        cmp(rank, "0|m").is_gt() && cmp(rank, "0|t").is_lt(),
        "{rank}"
    );
}

#[tokio::test]
async fn empty_stack_reports_nothing_to_undo() {
    let (h, mut app, _tmp, _rx) = harness();
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert_eq!(app.undo.feedback.as_deref(), Some("Nothing to undo"));
}

#[tokio::test]
async fn undo_without_a_sync_service_does_not_wedge_the_queue() {
    // The offline wedge: a dirty entity always "needs sync", so a guard that
    // read only that would defer the undo for ever, requeued at the FRONT,
    // and every later mutation would starve.
    let (h, mut app, _tmp, _rx) = harness();
    app.apply_outcome(
        h.handle_toggle_completion(&app.mutation_context(), "t1".to_string())
            .await,
    );

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;

    assert!(
        !app.has_pending_mutations(),
        "undo must not requeue itself with no sync service to unblock it"
    );
    assert!(
        !store_task(&h).unwrap().is_completed,
        "undo applied instead of deferring"
    );
}

#[tokio::test]
async fn undo_is_deferred_while_a_push_runs_then_proceeds() {
    let (h, mut app, _tmp, _rx) = harness();
    app.apply_outcome(
        h.handle_toggle_completion(&app.mutation_context(), "t1".to_string())
            .await,
    );
    // A push pass runs over the still-dirty task.
    let pass = h.store.lock().await.push_gate().begin().unwrap();

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert!(app.has_pending_mutations(), "blocked undo stays pending");
    assert!(app.undo.cooldown_until.is_some(), "retry waits a cooldown");
    let vk = app.current_view_key();
    assert!(
        app.undo.history.peek_undo(&vk).is_some(),
        "entry not popped"
    );
    assert!(
        app.undo.history.peek_redo(&vk).is_none(),
        "redo stack untouched"
    );
    assert!(
        store_task(&h).unwrap().is_completed,
        "no replay while blocked"
    );

    // Pass over: skip the cooldown, retry.
    drop(pass);
    app.undo.cooldown_until = None;
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert!(
        !store_task(&h).unwrap().is_completed,
        "undo proceeds after push"
    );
}

#[tokio::test]
async fn save_collection_creates_dirty_store_entry_and_updates_app() {
    let (h, mut app, _tmp, mut rx) = harness();

    app.apply_outcome(
        h.handle_save_collection(
            &app.mutation_context(),
            app::CollectionSaveData {
                editing_id: None,
                opened: None,
                name: "Focus".to_string(),
                match_logic: "any".to_string(),
                filter_rules: serde_json::json!({"rules": [
                    {"field": "flagged", "operator": "equals", "value": true}
                ]}),
            },
        )
        .await,
    );

    assert_eq!(app.data.collections.len(), 1);
    let created = &app.data.collections[0];
    assert_eq!(created.name, "Focus");
    assert_eq!(created.match_logic.as_deref(), Some("any"));
    assert_eq!(created.icon.as_deref(), Some("folder"));
    assert_eq!(created.sort_order, 1);

    let store = h.store.lock().await;
    let dirty: Vec<crate::store::WithSync<Collection>> = store.get_needing_sync().unwrap();
    assert_eq!(dirty.len(), 1, "new collection is queued for push");
    drop(store);
    assert!(rx.try_recv().is_ok(), "sync change signalled");
}

#[tokio::test]
async fn save_collection_edit_updates_store_and_preserves_icon_and_order() {
    let (h, mut app, _tmp, mut rx) = harness();
    let existing: Collection = serde_json::from_value(serde_json::json!({
        "id": "c1",
        "name": "Old name",
        "icon": "star",
        "matchLogic": "all",
        "sortOrder": 5,
        "filterRules": {"rules": []}
    }))
    .unwrap();
    {
        let store = h.store.lock().await;
        store.merge_snapshot(vec![existing.clone()]).unwrap();
    }
    app.data.collections = vec![existing];

    app.apply_outcome(
        h.handle_save_collection(
            &app.mutation_context(),
            app::CollectionSaveData {
                editing_id: Some("c1".to_string()),
                opened: None,
                name: "New name".to_string(),
                match_logic: "any".to_string(),
                filter_rules: serde_json::json!({"rules": [
                    {"field": "logged", "operator": "equals", "value": false}
                ]}),
            },
        )
        .await,
    );

    let edited = &app.data.collections[0];
    assert_eq!(edited.name, "New name");
    assert_eq!(edited.match_logic.as_deref(), Some("any"));
    assert_eq!(edited.icon.as_deref(), Some("star"), "icon untouched");
    assert_eq!(edited.sort_order, 5, "sortOrder preserved");

    let store = h.store.lock().await;
    let dirty: Vec<crate::store::WithSync<Collection>> = store.get_needing_sync().unwrap();
    assert_eq!(dirty.len(), 1, "edited collection is queued for push");
    assert_eq!(dirty[0].entity.name, "New name");
    drop(store);
    assert!(rx.try_recv().is_ok(), "sync change signalled");
}

#[tokio::test]
async fn signal_change_never_blocks_on_a_full_sync_queue() {
    let (tx, mut rx) = mpsc::channel(1);
    let tmp = TempDir::new().unwrap();
    let h = StoreHandler {
        store: Arc::new(Mutex::new(Store::new_at(tmp.path().to_path_buf()).unwrap())),
        sync_cmd_tx: tx,
        client: None,
    };

    h.signal_change();
    h.signal_change(); // queue full: dropped, not awaited

    assert!(matches!(
        rx.try_recv(),
        Ok(sync::SyncCommand::EntityChanged)
    ));
    assert!(rx.try_recv().is_err(), "the overflow signal is dropped");
}

/// A push that keeps failing: the undo of the dirty row waits only while a
/// pass runs, so the edit behind it (and a quit) is never held up for good.
#[tokio::test]
async fn an_undo_after_a_failed_push_does_not_block_later_edits() {
    use crate::app::PendingMutation;
    use crate::runtime::mutations::process_next_mutation;
    let (h, mut app, _tmp, _rx) = harness();
    app.enqueue_mutation(PendingMutation::ToggleCompletion("t1".to_string()));
    assert!(process_next_mutation(&mut app, &h).await);

    // The pass fails: the row stays dirty.
    let pass = h.store.lock().await.push_gate().begin().unwrap();
    app.enqueue_mutation(PendingMutation::Undo);
    app.enqueue_mutation(PendingMutation::ToggleFlag("t1".to_string()));
    process_next_mutation(&mut app, &h).await;
    assert!(
        store_task(&h).unwrap().is_completed,
        "no replay under a push"
    );
    drop(pass);

    app.undo.cooldown_until = None;
    process_next_mutation(&mut app, &h).await;
    process_next_mutation(&mut app, &h).await;

    let row = store_task(&h).unwrap();
    assert!(!row.is_completed, "undone");
    assert!(row.is_flagged, "and the later edit landed");
    assert!(
        !app.has_pending_mutations(),
        "a quit has nothing to wait for"
    );
}

/// A row deleted while its first push runs is out of the store, so nothing
/// there says it is dirty; the pass still names it, and undo still waits.
#[tokio::test]
async fn undoing_the_delete_of_a_row_being_pushed_waits() {
    let (h, mut app, _tmp, _rx) = harness();
    let tag = Tag {
        id: "g1".to_string(),
        name: "Calls".to_string(),
        ..Default::default()
    };
    app.data.tags = vec![tag.clone()];
    let pass = {
        let store = h.store.lock().await;
        store.add_entity(tag).unwrap();
        let pass = store.push_gate().begin().unwrap();
        pass.take(EntityKind::Tags, std::iter::once("g1".to_string()));
        pass
    };
    app.apply_outcome(
        h.handle_delete_tag(&app.mutation_context(), "g1".to_string())
            .await,
    );
    assert!(app.data.tags.is_empty());

    let undo = crate::undo::Direction::Undo;
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, undo).await;
    assert!(app.data.tags.is_empty(), "no replay under the push");
    assert!(app.has_pending_mutations());

    drop(pass);
    app.undo.cooldown_until = None;
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, undo).await;
    assert_eq!(app.data.tags.len(), 1);
}
