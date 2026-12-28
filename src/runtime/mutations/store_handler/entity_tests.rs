//! Store-handler tests for entity creation (areas, projects, headers, tags)
//! and collection saves.

use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use tokio::sync::{Mutex, mpsc};

use super::StoreHandler;
use crate::app::feedback::SAVE_FAILED;
use crate::app::{App, CollectionSaveData, PendingCreateEntity};
use crate::core::entity::EntityKind;
use crate::models::{Collection, TaskType};
use crate::sync::SyncCommand;
use crate::undo::{EntitySnapshot, UndoOp};

fn harness() -> (StoreHandler, App, TempDir, mpsc::Receiver<SyncCommand>) {
    let tmp = TempDir::new().unwrap();
    let store = crate::store::Store::new_at(tmp.path().to_path_buf()).unwrap();
    let (tx, rx) = mpsc::channel(16);
    let handler = StoreHandler {
        store: Arc::new(Mutex::new(store)),
        sync_cmd_tx: tx,
        client: None,
    };
    let app = App::new(
        vec![],
        vec![],
        vec![],
        vec![],
        Some(tmp.path().to_path_buf()),
    );
    (handler, app, tmp, rx)
}

fn needs_sync(h: &StoreHandler, kind: EntityKind, id: &str) -> bool {
    let store = h.store.try_lock().unwrap();
    StoreHandler::kind_needs_sync(&store, kind, id)
}

/// Make `<kind>.json` a directory so every store read/write of it fails.
fn break_store_file(tmp: &TempDir, kind: EntityKind) {
    std::fs::create_dir(tmp.path().join(format!("{}.json", kind.as_store_name()))).unwrap();
}

fn collection_data(editing_id: Option<&str>, name: &str) -> CollectionSaveData {
    CollectionSaveData {
        editing_id: editing_id.map(str::to_string),
        opened: None,
        name: name.to_string(),
        match_logic: "any".to_string(),
        filter_rules: json!({"rules": []}),
    }
}

fn stored_collections(h: &StoreHandler) -> Vec<Collection> {
    h.store.try_lock().unwrap().load_collections().unwrap()
}

#[tokio::test]
async fn create_area_persists_new_row_updates_cache_and_records_undo() {
    let (h, mut app, _tmp, mut rx) = harness();
    app.apply_outcome(
        h.create_entity(
            &app.mutation_context(),
            PendingCreateEntity::Area {
                id: "a1".to_string(),
                name: "Home".to_string(),
                order: "0|hz".to_string(),
            },
        )
        .await,
    );

    let areas = h.store.try_lock().unwrap().load_workspace().unwrap().areas;
    assert_eq!(areas.len(), 1);
    assert_eq!(areas[0].name, "Home");
    assert_eq!(areas[0].order.as_deref(), Some("0|hz"));
    assert!(areas[0].created_at.is_some() && areas[0].cue_color.is_none());
    assert!(needs_sync(&h, EntityKind::Areas, "a1"), "new row is pushed");

    assert_eq!(app.data.areas.len(), 1);
    assert_eq!(app.data.areas[0].id, "a1");
    assert!(matches!(rx.try_recv(), Ok(SyncCommand::EntityChanged)));

    let vk = app.current_view_key();
    let entry = app.undo.history.peek_undo(&vk).expect("undo entry");
    assert_eq!(entry.label, "Create area");
    assert!(matches!(
        entry.ops.as_slice(),
        [UndoOp::Create { after: EntitySnapshot::Area(a) }] if a.id == "a1"
    ));
}

#[tokio::test]
async fn create_area_then_undo_removes_it_from_store_and_cache() {
    let (h, mut app, _tmp, _rx) = harness();
    app.apply_outcome(
        h.create_entity(
            &app.mutation_context(),
            PendingCreateEntity::Area {
                id: "a1".to_string(),
                name: "Home".to_string(),
                order: "0|hz".to_string(),
            },
        )
        .await,
    );
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;

    assert!(app.data.areas.is_empty());
    let areas = h.store.try_lock().unwrap().load_workspace().unwrap().areas;
    assert!(areas.is_empty(), "undo of a create removes the row");
}

#[tokio::test]
async fn create_project_in_area_persists_defaults_and_records_undo() {
    let (h, mut app, _tmp, mut rx) = harness();
    app.apply_outcome(
        h.create_entity(
            &app.mutation_context(),
            PendingCreateEntity::Project {
                id: "p1".to_string(),
                name: "Launch".to_string(),
                order: "0|hz".to_string(),
                area_id: Some("a1".to_string()),
            },
        )
        .await,
    );

    let projects = h
        .store
        .try_lock()
        .unwrap()
        .load_workspace()
        .unwrap()
        .projects;
    assert_eq!(projects.len(), 1);
    let p = &projects[0];
    assert_eq!(p.name, "Launch");
    assert_eq!(p.area_id.as_deref(), Some("a1"));
    assert_eq!(p.order.as_deref(), Some("0|hz"));
    assert!(!p.is_completed && !p.is_trashed && !p.is_logged);
    assert!(p.attachments.is_empty() && p.description.is_none());
    assert!(needs_sync(&h, EntityKind::Projects, "p1"));

    assert_eq!(app.data.projects.len(), 1);
    assert!(matches!(rx.try_recv(), Ok(SyncCommand::EntityChanged)));
    let vk = app.current_view_key();
    let entry = app.undo.history.peek_undo(&vk).expect("undo entry");
    assert_eq!(entry.label, "Create project");
    assert!(matches!(
        entry.ops.as_slice(),
        [UndoOp::Create { after: EntitySnapshot::Project(p) }] if p.id == "p1"
    ));
}

#[tokio::test]
async fn create_project_without_area_is_an_area_less_project() {
    let (h, mut app, _tmp, _rx) = harness();
    app.apply_outcome(
        h.create_entity(
            &app.mutation_context(),
            PendingCreateEntity::Project {
                id: "p1".to_string(),
                name: "Loose".to_string(),
                order: "0|hz".to_string(),
                area_id: None,
            },
        )
        .await,
    );

    let projects = h
        .store
        .try_lock()
        .unwrap()
        .load_workspace()
        .unwrap()
        .projects;
    assert_eq!(projects.len(), 1);
    assert!(projects[0].area_id.is_none());
}

#[tokio::test]
async fn create_header_is_a_header_task_under_its_project() {
    let (h, mut app, _tmp, mut rx) = harness();
    app.apply_outcome(
        h.create_entity(
            &app.mutation_context(),
            PendingCreateEntity::Header {
                id: "h1".to_string(),
                title: "Phase 1".to_string(),
                order: "0|hz".to_string(),
                project_id: Some("p1".to_string()),
                area_id: None,
            },
        )
        .await,
    );

    let tasks = h.store.try_lock().unwrap().load_workspace().unwrap().tasks;
    assert_eq!(tasks.len(), 1);
    let t = &tasks[0];
    assert_eq!(t.title, "Phase 1");
    assert_eq!(t.task_type, Some(TaskType::Header));
    assert_eq!(t.project_id.as_deref(), Some("p1"));
    assert!(t.area_id.is_none() && t.parent_id.is_none());
    assert_eq!(t.order.as_deref(), Some("0|hz"));
    assert!(!t.is_completed);
    assert!(needs_sync(&h, EntityKind::Tasks, "h1"));

    assert_eq!(app.data.tasks.len(), 1);
    assert!(matches!(rx.try_recv(), Ok(SyncCommand::EntityChanged)));
    let vk = app.current_view_key();
    let entry = app.undo.history.peek_undo(&vk).expect("undo entry");
    assert_eq!(entry.label, "Create header");
    assert!(matches!(
        entry.ops.as_slice(),
        [UndoOp::Create { after: EntitySnapshot::Task(t) }] if t.id == "h1"
    ));
}

#[tokio::test]
async fn create_failure_leaves_cache_undo_and_sync_untouched() {
    for (kind, pending) in [
        (
            EntityKind::Areas,
            PendingCreateEntity::Area {
                id: "x".to_string(),
                name: "A".to_string(),
                order: "0|hz".to_string(),
            },
        ),
        (
            EntityKind::Projects,
            PendingCreateEntity::Project {
                id: "x".to_string(),
                name: "P".to_string(),
                order: "0|hz".to_string(),
                area_id: None,
            },
        ),
        (
            EntityKind::Tasks,
            PendingCreateEntity::Header {
                id: "x".to_string(),
                title: "H".to_string(),
                order: "0|hz".to_string(),
                project_id: None,
                area_id: None,
            },
        ),
    ] {
        let (h, mut app, tmp, mut rx) = harness();
        break_store_file(&tmp, kind);
        app.apply_outcome(h.create_entity(&app.mutation_context(), pending).await);

        assert!(app.data.areas.is_empty(), "{kind:?}");
        assert!(app.data.projects.is_empty(), "{kind:?}");
        assert!(app.data.tasks.is_empty(), "{kind:?}");
        let vk = app.current_view_key();
        assert!(app.undo.history.peek_undo(&vk).is_none(), "{kind:?}");
        assert!(rx.try_recv().is_err(), "{kind:?}: no sync signal");
        assert_eq!(app.undo.feedback.as_deref(), Some(SAVE_FAILED), "{kind:?}");
    }
}

#[tokio::test]
async fn save_collection_create_assigns_defaults_and_next_sort_order() {
    let (h, mut app, _tmp, mut rx) = harness();
    app.data.collections.push(Collection {
        id: "existing".to_string(),
        name: "Old".to_string(),
        sort_order: 7,
        ..Collection::default()
    });

    app.apply_outcome(
        h.save_collection(&app.mutation_context(), collection_data(None, "Fresh"))
            .await,
    );

    let stored = stored_collections(&h);
    assert_eq!(stored.len(), 1);
    let c = &stored[0];
    assert_eq!(c.name, "Fresh");
    assert_eq!(c.sort_order, 8, "one past the cached maximum");
    assert_eq!(c.icon.as_deref(), Some("folder"));
    assert_eq!(c.match_logic.as_deref(), Some("any"));
    assert_eq!(c.filter_rules, Some(json!({"rules": []})));
    assert!(!c.id.is_empty() && c.created_at.is_some());
    assert!(needs_sync(&h, EntityKind::Collections, &c.id));
    assert_eq!(app.data.collections.len(), 2);
    assert!(matches!(rx.try_recv(), Ok(SyncCommand::EntityChanged)));
}

#[tokio::test]
async fn save_collection_edit_of_unknown_id_is_dropped() {
    let (h, mut app, _tmp, mut rx) = harness();
    app.apply_outcome(
        h.save_collection(
            &app.mutation_context(),
            collection_data(Some("ghost"), "Nope"),
        )
        .await,
    );

    assert!(stored_collections(&h).is_empty(), "nothing created");
    assert!(app.data.collections.is_empty());
    assert!(rx.try_recv().is_err(), "no sync signal for a dropped edit");
}

#[tokio::test]
async fn save_collection_store_failure_leaves_cache_and_sync_untouched() {
    // Create path.
    let (h, mut app, tmp, mut rx) = harness();
    break_store_file(&tmp, EntityKind::Collections);
    app.apply_outcome(
        h.save_collection(&app.mutation_context(), collection_data(None, "Fresh"))
            .await,
    );
    assert!(app.data.collections.is_empty());
    assert!(rx.try_recv().is_err());
    assert_eq!(app.undo.feedback.as_deref(), Some(SAVE_FAILED));

    // Edit path.
    let (h, mut app, tmp, mut rx) = harness();
    app.data.collections.push(Collection {
        id: "c1".to_string(),
        name: "Before".to_string(),
        ..Collection::default()
    });
    break_store_file(&tmp, EntityKind::Collections);
    app.apply_outcome(
        h.save_collection(
            &app.mutation_context(),
            collection_data(Some("c1"), "After"),
        )
        .await,
    );
    assert_eq!(app.data.collections[0].name, "Before");
    assert!(rx.try_recv().is_err());
    assert_eq!(app.undo.feedback.as_deref(), Some(SAVE_FAILED));
}

#[tokio::test]
async fn a_collection_form_writes_only_what_was_changed_in_it() {
    let (h, app, _tmp, _rx) = harness();
    let row: Collection = serde_json::from_value(serde_json::json!({
        "id": "c1", "name": "Old", "matchLogic": "all", "sortOrder": 1,
        "filterRules": {"rules": []}
    }))
    .unwrap();
    let mut form = crate::app::CollectionFormState::from_collection(&row);
    let form = form.as_mut().unwrap();
    form.name = "New".into();
    let store = h.store.lock().await;
    let there = Collection {
        match_logic: Some("any".into()),
        ..row
    };
    store.merge_snapshot(vec![there]).unwrap();
    drop(store);
    let data = form.build_save_data().unwrap();
    h.save_collection(&app.mutation_context(), data).await;
    let saved = h.store.lock().await.load_collections().unwrap().remove(0);
    assert_eq!(saved.name, "New");
    assert_eq!(saved.match_logic.as_deref(), Some("any"));
}
