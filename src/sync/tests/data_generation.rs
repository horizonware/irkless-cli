//! `X-Irkless-Data-Generation` (Parity hazard 9): a new value takes the rank
//! epoch's resync path — push pending, then a full snapshot that drops the
//! rows the server removed; the first value seen is only remembered.

use super::*;

const GHOST: &str = "55555555-5555-4555-8555-555555555555";
const AREA_GHOST: &str = "66666666-6666-4666-8666-666666666666";

fn area(id: &str) -> crate::models::Area {
    serde_json::from_value(serde_json::json!({"id": id, "name": "Irkless Tutorial"})).unwrap()
}

#[tokio::test]
async fn the_first_data_generation_is_remembered_without_a_resync() {
    let remote = Arc::new(MockRemote::default());
    *remote.data_generation.lock().unwrap() = Some(4);
    let (mut service, _tmp) = harness(remote.clone());
    let (tx, _rx) = mpsc::channel(4);

    service.sync_cycle(&tx).await;

    assert_eq!(service.data_generation, Some(4));
    assert_eq!(service.pending_generation, None);
    assert_eq!(*remote.full_fetches.lock().unwrap(), 0, "no resync");
    let state = service.store.lock().await.load_sync_state().unwrap();
    assert_eq!(state.data_generation, Some(4), "persisted");
}

#[tokio::test]
async fn an_unchanged_data_generation_does_nothing() {
    let remote = Arc::new(MockRemote::default());
    *remote.data_generation.lock().unwrap() = Some(4);
    let (mut service, _tmp) = harness(remote.clone());
    service.data_generation = Some(4);
    let (tx, _rx) = mpsc::channel(4);

    service.sync_cycle(&tx).await;
    service.sync_cycle(&tx).await;

    assert_eq!(*remote.full_fetches.lock().unwrap(), 0);
}

/// Tutorial removed on the web: its rows are gone from the server, and no
/// delta can say so.
#[tokio::test]
async fn a_new_data_generation_drops_removed_rows_and_keeps_unpushed_ones() {
    let remote = Arc::new(MockRemote::default());
    *remote.data_generation.lock().unwrap() = Some(5);
    *remote.rank_epoch.lock().unwrap() = Some('0');
    // The server after the removal: the user's own row, plus the one this
    // cycle pushes (it lands before the snapshot is taken).
    remote.full_snapshot.lock().unwrap().tasks =
        vec![task(TASK_ID, "Mine"), task(TASK_ID_2, "New here")];
    let (mut service, _tmp) = harness(remote.clone());
    service.data_generation = Some(4);
    service.rank_epoch = Some('0');
    {
        let store = service.store.lock().await;
        store
            .merge_snapshot(vec![task(TASK_ID, "Mine"), task(GHOST, "Tutorial task")])
            .unwrap();
        store.merge_snapshot(vec![area(AREA_GHOST)]).unwrap();
        // Unpushed: must reach the server before the snapshot lands.
        store.add_entity(task(TASK_ID_2, "New here")).unwrap();
    }
    let (tx, mut rx) = mpsc::channel(8);

    service.sync_cycle(&tx).await;

    assert!(
        remote
            .upserts
            .lock()
            .unwrap()
            .iter()
            .any(|(_, id, _)| id == TASK_ID_2),
        "pending change pushed first"
    );
    assert_eq!(*remote.full_fetches.lock().unwrap(), 1);
    assert!(
        store_task(&service, GHOST).await.is_none(),
        "ghost task gone"
    );
    assert!(store_task(&service, TASK_ID).await.is_some());
    assert!(
        store_task(&service, TASK_ID_2).await.is_some(),
        "pushed, kept"
    );
    let areas = service.store.lock().await.load_workspace().unwrap().areas;
    assert!(areas.iter().all(|a| a.id != AREA_GHOST), "ghost area gone");
    assert_eq!(service.data_generation, Some(5));
    assert_eq!(service.pending_generation, None);
    assert_eq!(service.rank_epoch, Some('0'), "epoch untouched");
    let state = service.store.lock().await.load_sync_state().unwrap();
    assert_eq!(state.data_generation, Some(5));
    let mut saw_update = false;
    while let Ok(event) = rx.try_recv() {
        saw_update |= matches!(event, SyncEvent::ServerDataUpdated);
    }
    assert!(saw_update, "TUI told to reload");
}

#[tokio::test]
async fn a_failed_push_defers_the_generation_resync() {
    let remote = Arc::new(MockRemote::default());
    *remote.data_generation.lock().unwrap() = Some(5);
    *remote.upsert_fails.lock().unwrap() = true;
    let (mut service, _tmp) = harness(remote.clone());
    service.data_generation = Some(4);
    service
        .store
        .lock()
        .await
        .add_entity(task(TASK_ID, "Pending"))
        .unwrap();
    let (tx, _rx) = mpsc::channel(8);

    service.sync_cycle(&tx).await;

    assert_eq!(
        *remote.full_fetches.lock().unwrap(),
        0,
        "no snapshot over it"
    );
    assert_eq!(service.data_generation, Some(4), "not advanced");
    assert_eq!(service.pending_generation, Some(5), "retried next poll");
    assert!(store_task(&service, TASK_ID).await.unwrap().needs_sync());

    *remote.upsert_fails.lock().unwrap() = false;
    service.sync_cycle(&tx).await;
    assert_eq!(*remote.full_fetches.lock().unwrap(), 1);
    assert_eq!(service.data_generation, Some(5));
}

#[tokio::test]
async fn the_generation_survives_a_restart() {
    let remote = Arc::new(MockRemote::default());
    *remote.data_generation.lock().unwrap() = Some(7);
    let (mut service, _tmp) = harness(remote.clone());
    let (tx, _rx) = mpsc::channel(4);
    service.sync_cycle(&tx).await;

    service.data_generation = None;
    service.load_state().await.unwrap();

    assert_eq!(service.data_generation, Some(7));
}
