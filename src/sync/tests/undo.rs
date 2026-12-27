//! Undo and redo between push passes: what is known about the server's copy
//! of a row survives them, so a delete always reaches the server.

use super::*;
use crate::app::{App, PendingMutation};
use crate::runtime::{StoreHandler, process_next_mutation};

const TAG_ID: &str = "22222222-2222-4222-8222-222222222222";

fn tag(name: &str) -> Tag {
    Tag {
        id: TAG_ID.to_string(),
        name: name.to_string(),
        ..Default::default()
    }
}

fn ui(service: &SyncService, tags: Vec<Tag>) -> (StoreHandler, App) {
    let (tx, _rx) = mpsc::channel(64);
    let handler = StoreHandler {
        store: service.store.clone(),
        sync_cmd_tx: tx,
        client: None,
    };
    (handler, App::new(vec![], vec![], vec![], tags, None))
}

async fn act(app: &mut App, handler: &StoreHandler, mutation: PendingMutation) {
    app.undo.cooldown_until = None;
    app.enqueue_mutation(mutation);
    process_next_mutation(app, handler).await;
}

/// Create a task through the quick-add; returns it.
async fn quick_add(app: &mut App, handler: &StoreHandler) -> Task {
    let form = crate::app::QuickAddState {
        lines: vec!["New one".to_string()],
        cursor_line: 0,
        cursor_col: 0,
        location: Some(crate::app::SidebarItem::Inbox),
        active_field: crate::app::QuickAddField::Text,
        show_location_picker: false,
        location_search: String::new(),
        location_filtered: vec![],
        location_selected: 0,
    };
    act(app, handler, PendingMutation::QuickAdd(form)).await;
    app.data.tasks[0].clone()
}

fn deleted(remote: &MockRemote) -> Vec<String> {
    let deletes = remote.deletes.lock().unwrap();
    deletes.iter().map(|(_, id)| id.clone()).collect()
}

#[tokio::test]
async fn redoing_a_delete_offline_still_reaches_the_server() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    service
        .store
        .lock()
        .await
        .merge_snapshot(vec![tag("Errands")])
        .unwrap();
    let (handler, mut app) = ui(&service, vec![tag("Errands")]);

    act(
        &mut app,
        &handler,
        PendingMutation::DeleteTag(TAG_ID.into()),
    )
    .await;
    act(&mut app, &handler, PendingMutation::Undo).await;
    act(&mut app, &handler, PendingMutation::Redo).await;

    assert!(app.data.tags.is_empty());
    let (tx, _rx) = mpsc::channel(8);
    service.push_changes(&tx).await.unwrap();
    assert_eq!(deleted(&remote), [TAG_ID]);
}

#[tokio::test]
async fn undoing_an_edit_then_the_creation_deletes_the_synced_task() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let (handler, mut app) = ui(&service, vec![]);
    let id = quick_add(&mut app, &handler).await.id;
    let (tx, _rx) = mpsc::channel(8);
    service.push_changes(&tx).await.unwrap();

    act(&mut app, &handler, PendingMutation::ToggleFlag(id.clone())).await;
    act(&mut app, &handler, PendingMutation::Undo).await;
    act(&mut app, &handler, PendingMutation::Undo).await;

    assert!(app.data.tasks.is_empty());
    service.push_changes(&tx).await.unwrap();
    assert_eq!(deleted(&remote), [id]);
}

/// Nothing was sent, so there is nothing to delete.
#[tokio::test]
async fn undoing_a_create_that_was_never_sent_stays_local() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let (handler, mut app) = ui(&service, vec![]);
    quick_add(&mut app, &handler).await;
    act(&mut app, &handler, PendingMutation::Undo).await;

    let (tx, _rx) = mpsc::channel(8);
    service.push_changes(&tx).await.unwrap();

    assert!(deleted(&remote).is_empty());
    assert!(remote.upserts.lock().unwrap().is_empty());
}
