//! Undo and redo put a task back as it was, but not with a tag that is gone:
//! the server would refuse the task, each time it is sent.

use super::new_tags::{THEIRS, act, capture, push, server_tag, stored, ui};
use super::*;
use crate::app::{App, PendingMutation};
use crate::core::workspace::WorkspaceData;
use crate::runtime::StoreHandler;

/// Two tasks that share a new tag, made in two lists, which each have their
/// own undo. The second list is shown.
async fn two_lists(app: &mut App, handler: &StoreHandler) {
    app.sidebar.index = 0;
    capture(app, handler, "Call Sam #calls").await;
    app.sidebar.index = 1;
    capture(app, handler, "Call Kim #calls").await;
}

async fn sent_all(service: &SyncService, remote: &MockRemote) {
    push(service).await;
    assert_eq!(*remote.rejected_attempts.lock().unwrap(), 0);
    let store = service.store.lock().await;
    assert!(store.get_needing_sync::<Task>().unwrap().is_empty());
}

#[tokio::test]
async fn redoing_one_of_two_tasks_makes_their_new_tag_again() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let (handler, mut app) = ui(&service);
    two_lists(&mut app, &handler).await;
    let tag = stored(&service).tags[0].id.clone();
    act(&mut app, &handler, PendingMutation::Undo).await;
    app.sidebar.index = 0;
    act(&mut app, &handler, PendingMutation::Undo).await;
    assert!(stored(&service).tags.is_empty());

    app.sidebar.index = 1;
    act(&mut app, &handler, PendingMutation::Redo).await;

    let data = stored(&service);
    assert_eq!(data.tasks[0].title, "Call Kim");
    assert_eq!(data.tasks[0].tags[0].id, tag);
    assert_eq!(data.tags[0].id, tag);
    assert_eq!(app.data.tags.len(), 1);
    sent_all(&service, &remote).await;

    app.sidebar.index = 0;
    act(&mut app, &handler, PendingMutation::Redo).await;
    let data = stored(&service);
    assert_eq!((data.tasks.len(), data.tags.len()), (2, 1));
    sent_all(&service, &remote).await;
}

/// The other window's undo took the tag away: this one can't tell that from
/// a delete, so the task comes back without it.
#[tokio::test]
async fn redo_after_another_windows_undo_leaves_the_tag_off() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let (handler, mut first) = ui(&service);
    capture(&mut first, &handler, "Call Sam #calls").await;
    let (handler, mut second) = ui(&service);
    capture(&mut second, &handler, "Call Kim #calls").await;
    act(&mut second, &handler, PendingMutation::Undo).await;
    act(&mut first, &handler, PendingMutation::Undo).await;

    act(&mut second, &handler, PendingMutation::Redo).await;

    let data = stored(&service);
    assert_eq!(data.tasks[0].title, "Call Kim");
    assert!(data.tasks[0].tags.is_empty() && data.tags.is_empty());
    assert!(second.undo.feedback.unwrap().contains("tag"));
    sent_all(&service, &remote).await;
}

#[tokio::test]
async fn redo_does_not_bring_back_a_tag_deleted_elsewhere() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let (handler, mut app) = ui(&service);
    capture(&mut app, &handler, "Call Sam #calls").await;
    push(&service).await;
    remote.upserts.lock().unwrap().clear();
    let store = service.store.lock().await;
    store
        .merge_workspace_from_server(WorkspaceData {
            tasks: store.load_workspace().unwrap().tasks,
            ..WorkspaceData::default()
        })
        .unwrap();
    drop(store);
    act(&mut app, &handler, PendingMutation::Undo).await;
    act(&mut app, &handler, PendingMutation::Redo).await;

    let data = stored(&service);
    assert_eq!(data.tasks.len(), 1);
    assert!(data.tasks[0].tags.is_empty() && data.tags.is_empty());
    sent_all(&service, &remote).await;
}

/// The tag to make again may be on its way in a pass, as a delete.
#[tokio::test]
async fn redo_waits_while_the_tag_it_makes_again_may_be_sent() {
    let (service, _tmp) = harness(Arc::new(MockRemote::default()));
    let (handler, mut app) = ui(&service);
    two_lists(&mut app, &handler).await;
    push(&service).await;
    act(&mut app, &handler, PendingMutation::Undo).await;
    push(&service).await;
    app.sidebar.index = 0;
    act(&mut app, &handler, PendingMutation::Undo).await;
    app.sidebar.index = 1;
    // Only the tag's delete is left to send.
    let store = service.store.lock().await;
    for row in store.get_needing_sync::<Task>().unwrap() {
        store.remove_entity::<Task>(&row.entity.id).unwrap();
    }
    let pass = store.push_gate().begin();
    drop(store);

    act(&mut app, &handler, PendingMutation::Redo).await;
    assert!(stored(&service).tasks.is_empty());

    drop(pass);
    act(&mut app, &handler, PendingMutation::Redo).await;
    let data = stored(&service);
    assert_eq!((data.tasks.len(), data.tags.len()), (1, 1));
}

/// Another device had the name first, so its tag took the new one's place
/// after the snapshot was taken.
#[tokio::test]
async fn undoing_a_later_edit_keeps_the_tag_that_took_over() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let (handler, mut app) = ui(&service);
    capture(&mut app, &handler, "Call Sam #calls").await;
    let data = stored(&service);
    let (task, tag) = (data.tasks[0].id.clone(), data.tags[0].id.clone());
    act(&mut app, &handler, PendingMutation::ToggleFlag(task)).await;
    remote.upsert_rejects.lock().unwrap().push(tag);
    remote.full_snapshot.lock().unwrap().tags = vec![server_tag(THEIRS, "Calls")];
    push(&service).await;
    remote.rejected_attempts.lock().unwrap().clone_from(&0);

    act(&mut app, &handler, PendingMutation::Undo).await;

    let data = stored(&service);
    assert!(!data.tasks[0].is_flagged);
    assert_eq!(data.tasks[0].tags[0].id, THEIRS);
    assert_eq!(data.tags.len(), 1);
    sent_all(&service, &remote).await;
}
