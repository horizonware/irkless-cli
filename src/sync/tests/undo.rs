//! Undo and redo between push passes: what is known about the server's copy
//! of a row survives them, so a delete always reaches the server.

use super::*;
use crate::app::{App, PendingMutation};
use crate::runtime::{StoreHandler, process_next_mutation};
use reqwest::StatusCode;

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

/// How a create can go unanswered although the server may have applied it.
#[derive(Debug, Clone, Copy)]
enum Unanswered {
    TimedOut,
    Dropped,
    ServerError,
    Crashed,
}

/// The create may be on the server: undoing it must delete it there, and a
/// pull that brings it before that delete went must not bring it back.
#[tokio::test]
async fn undoing_a_create_whose_push_was_not_answered_reaches_the_server() {
    use Unanswered::{Crashed, Dropped, ServerError, TimedOut};
    for how in [TimedOut, Dropped, ServerError, Crashed] {
        let remote = Arc::new(MockRemote::default());
        let (mut service, _tmp) = harness(remote.clone());
        let (handler, mut app) = ui(&service, vec![]);
        let created = quick_add(&mut app, &handler).await;
        let (tx, _rx) = mpsc::channel(32);
        match how {
            TimedOut => {
                service.request_timeout = std::time::Duration::from_millis(20);
                *remote.upsert_hangs.lock().unwrap() = true;
            }
            Dropped => *remote.upsert_fails.lock().unwrap() = true,
            ServerError => {
                let mut statuses = remote.upsert_statuses.lock().unwrap();
                statuses.insert(created.id.clone(), StatusCode::BAD_GATEWAY);
            }
            Crashed => *remote.upsert_hangs.lock().unwrap() = true,
        }
        if matches!(how, Crashed) {
            let cut_off = std::time::Duration::from_millis(20);
            let pass = tokio::time::timeout(cut_off, service.push_changes(&tx)).await;
            assert!(pass.is_err(), "still waiting when the app died");
        } else {
            service.push_changes(&tx).await.unwrap();
        }
        *remote.upsert_hangs.lock().unwrap() = false;
        *remote.upsert_fails.lock().unwrap() = false;

        act(&mut app, &handler, PendingMutation::Undo).await;
        assert!(app.data.tasks.is_empty(), "{how:?}");
        // The server applied it: a pull brings it first.
        {
            let store = service.store.lock().await;
            store.merge_delta(vec![created.clone()]).unwrap();
            assert!(store.load_workspace().unwrap().tasks.is_empty(), "{how:?}");
            store.merge_snapshot(vec![created.clone()]).unwrap();
            assert!(store.load_workspace().unwrap().tasks.is_empty(), "{how:?}");
        }
        service.push_changes(&tx).await.unwrap();

        assert_eq!(deleted(&remote), [created.id], "{how:?}");
        let store = service.store.lock().await;
        assert!(store.get_needing_sync::<Task>().unwrap().is_empty());
    }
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

/// Another device put a tag on a task after it was deleted here, and the
/// delete is undone before it was sent: the link is kept, through redo too.
#[tokio::test]
async fn undoing_a_tag_delete_keeps_a_link_pulled_meanwhile() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let store = service.store.clone();
    store.lock().await.merge_snapshot(vec![tag("E")]).unwrap();
    store
        .lock()
        .await
        .merge_snapshot(vec![task(TASK_ID, "T")])
        .unwrap();
    let (handler, mut app) = ui(&service, vec![tag("E")]);
    let tags = |app: &App| app.data.tasks[0].tags.len();
    act(
        &mut app,
        &handler,
        PendingMutation::DeleteTag(TAG_ID.into()),
    )
    .await;
    {
        let store = store.lock().await;
        let theirs = Task {
            tags: vec![tag("E")],
            ..task(TASK_ID, "T")
        };
        store.merge_delta(vec![theirs]).unwrap();
        store.strip_deleted_tags().unwrap();
        let tasks = store.load_workspace().unwrap().tasks;
        assert!(tasks[0].tags.is_empty(), "deleted here");
    }

    act(&mut app, &handler, PendingMutation::Undo).await;
    assert_eq!(tags(&app), 1);
    act(&mut app, &handler, PendingMutation::Redo).await;
    assert_eq!(tags(&app), 0);
    act(&mut app, &handler, PendingMutation::Undo).await;
    assert_eq!(tags(&app), 1);

    let (tx, _rx) = mpsc::channel(8);
    service.push_changes(&tx).await.unwrap();
    let upserts = remote.upserts.lock().unwrap();
    let sent = upserts.iter().find(|u| u.1 == TASK_ID).unwrap();
    let body = serde_json::to_value(&sent.2).unwrap();
    assert_eq!(body["tagIds"], serde_json::json!([TAG_ID]));
}

/// The trash is emptied while the push of a trashed row is on its way: that
/// push may have put the row back on the server, so it is deleted there.
#[tokio::test]
async fn a_row_emptied_from_the_trash_during_its_push_is_deleted_on_the_server() {
    let remote = Arc::new(MockRemote::default());
    let (service, tmp) = harness(remote.clone());
    {
        let store = service.store.lock().await;
        store
            .merge_snapshot(vec![task(TASK_ID, "Trashed")])
            .unwrap();
        store
            .update_entity::<Task>(TASK_ID, |t| t.is_trashed = true)
            .unwrap();
    }
    let dir = tmp.path().to_path_buf();
    *remote.during_upsert.lock().unwrap() = Some(Box::new(move || {
        let store = Store::new_at(dir.clone()).unwrap();
        store.remove_all_trashed().unwrap();
    }));
    let (tx, _rx) = mpsc::channel(8);

    service.push_changes(&tx).await.unwrap();
    assert!(deleted(&remote).is_empty());
    service.push_changes(&tx).await.unwrap();

    assert_eq!(deleted(&remote), [TASK_ID]);
}

/// The same, but the delete was sent before the undo.
#[tokio::test]
async fn undoing_a_tag_delete_that_was_sent_restores_a_link_pulled_before() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let store = service.store.clone();
    store.lock().await.merge_snapshot(vec![tag("E")]).unwrap();
    let (handler, mut app) = ui(&service, vec![tag("E")]);
    act(
        &mut app,
        &handler,
        PendingMutation::DeleteTag(TAG_ID.into()),
    )
    .await;
    {
        let store = store.lock().await;
        let theirs = Task {
            tags: vec![tag("E")],
            ..task(TASK_ID, "T")
        };
        store.merge_delta(vec![theirs]).unwrap();
        store.strip_deleted_tags().unwrap();
    }
    let (tx, _rx) = mpsc::channel(8);
    service.push_changes(&tx).await.unwrap();
    assert_eq!(deleted(&remote), [TAG_ID]);

    act(&mut app, &handler, PendingMutation::Undo).await;

    assert_eq!(app.data.tasks[0].tags[0].id, TAG_ID);
    service.push_changes(&tx).await.unwrap();
    let upserts = remote.upserts.lock().unwrap();
    let ids: Vec<&str> = upserts.iter().map(|u| u.1.as_str()).collect();
    assert_eq!(ids, [TAG_ID, TASK_ID], "the tag first");
    let body = serde_json::to_value(&upserts[1].2).unwrap();
    assert_eq!(body["tagIds"], serde_json::json!([TAG_ID]));
}

/// Another device put a tag deleted here on two tasks, then took it off one
/// again: undoing the delete gives it back to the other one only. That the
/// server drops the links with the tag, once the delete is sent, is no such
/// removal.
#[tokio::test]
async fn undoing_a_tag_delete_leaves_a_link_removed_elsewhere_alone() {
    const KEPT_ID: &str = "77777777-7777-4777-8777-777777777777";
    for (snapshot, sent) in [(false, false), (false, true), (true, false), (true, true)] {
        let remote = Arc::new(MockRemote::default());
        let (service, _tmp) = harness(remote.clone());
        let store = service.store.clone();
        store.lock().await.merge_snapshot(vec![tag("E")]).unwrap();
        let (handler, mut app) = ui(&service, vec![tag("E")]);
        act(
            &mut app,
            &handler,
            PendingMutation::DeleteTag(TAG_ID.into()),
        )
        .await;
        let tagged = |id: &str| Task {
            tags: vec![tag("E")],
            ..task(id, "T")
        };
        let pull = async |tasks: Vec<Task>, tags: Vec<Tag>| {
            let store = store.lock().await;
            if snapshot {
                let pulled = WorkspaceData {
                    tasks,
                    tags,
                    ..Default::default()
                };
                store.merge_workspace_from_server(pulled).unwrap();
            } else {
                store.merge_delta(tasks).unwrap();
                store.strip_deleted_tags().unwrap();
            }
        };
        pull(vec![tagged(TASK_ID), tagged(KEPT_ID)], vec![tag("E")]).await;
        pull(vec![task(TASK_ID, "T"), tagged(KEPT_ID)], vec![tag("E")]).await;
        if sent {
            let (tx, _rx) = mpsc::channel(8);
            service.push_changes(&tx).await.unwrap();
            assert_eq!(deleted(&remote), [TAG_ID]);
            pull(vec![task(TASK_ID, "T"), task(KEPT_ID, "T")], vec![]).await;
        }

        act(&mut app, &handler, PendingMutation::Undo).await;

        let mut linked = app.data.tasks.iter().filter(|t| !t.tags.is_empty());
        let case = format!("snapshot {snapshot}, sent {sent}");
        assert_eq!(
            linked.next().map(|t| t.id.as_str()),
            Some(KEPT_ID),
            "{case}"
        );
        assert!(linked.next().is_none(), "{case}");
    }
}
