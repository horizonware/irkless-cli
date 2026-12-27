//! `STORE_SHAPE`: rows cached by a build that dropped fields this one keeps
//! (`occurrenceDate`, a rule's `exdates` / `stoppedAt`) take one full-snapshot
//! resync, since a delta pull never resends an unchanged row. An online
//! launch's full fetch already marks the cache current (`launch.rs`
//! `cache_full_snapshot`); this path covers a launch whose fetch was refused
//! (a locked account) or whose merge failed.

use super::*;
use crate::core::sync_metadata::{PersistentSyncState, STORE_SHAPE};

async fn write_state(service: &SyncService, state: &PersistentSyncState) {
    service.store.lock().await.save_sync_state(state).unwrap();
}

#[tokio::test]
async fn a_state_from_before_the_marker_resyncs_once() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) = harness(remote.clone());
    write_state(
        &service,
        &PersistentSyncState {
            last_sync_time: Some("2026-12-01T00:00:00Z".to_string()),
            ..Default::default()
        },
    )
    .await;
    service.load_state().await.unwrap();
    let (tx, _rx) = mpsc::channel(8);

    service.sync_cycle(&tx).await;
    assert_eq!(*remote.full_fetches.lock().unwrap(), 1, "one full snapshot");
    let state = service.store.lock().await.load_sync_state().unwrap();
    assert_eq!(state.store_shape, STORE_SHAPE, "persisted");

    service.sync_cycle(&tx).await;
    assert_eq!(*remote.full_fetches.lock().unwrap(), 1, "not again");
}

#[tokio::test]
async fn a_current_state_does_not_resync() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) = harness(remote.clone());
    write_state(
        &service,
        &PersistentSyncState {
            last_sync_time: Some("2026-12-01T00:00:00Z".to_string()),
            store_shape: STORE_SHAPE,
            ..Default::default()
        },
    )
    .await;
    service.load_state().await.unwrap();
    let (tx, _rx) = mpsc::channel(8);

    service.sync_cycle(&tx).await;

    assert_eq!(*remote.full_fetches.lock().unwrap(), 0);
}

/// The server refuses a delta from 1970, so a store without a cursor (its
/// start-up merge failed) starts from the full snapshot.
#[tokio::test]
async fn a_store_without_a_cursor_takes_the_full_snapshot() {
    let remote = Arc::new(MockRemote::default());
    remote.full_snapshot.lock().unwrap().server_time = Some("2026-12-27T00:00:00Z".to_string());
    let (mut service, _tmp) = harness(remote.clone());
    service.load_state().await.unwrap();
    let (tx, _rx) = mpsc::channel(8);

    service.sync_cycle(&tx).await;
    service.sync_cycle(&tx).await;

    assert_eq!(*remote.full_fetches.lock().unwrap(), 1);
    assert!(remote.fetch_since.lock().unwrap().is_empty());
    assert_eq!(
        service.last_sync_time.as_deref(),
        Some("2026-12-27T00:00:00Z")
    );
}

#[tokio::test]
async fn a_failed_push_defers_the_shape_resync_but_not_the_pull() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) = harness(remote.clone());
    service.store_shape = 0;
    *remote.upsert_fails.lock().unwrap() = true;
    *remote.etag.lock().unwrap() = Some("server-v2".to_string());
    service
        .store
        .lock()
        .await
        .add_entity(task(TASK_ID, "Pending"))
        .unwrap();
    let (tx, _rx) = mpsc::channel(8);

    service.sync_cycle(&tx).await;

    assert_eq!(*remote.full_fetches.lock().unwrap(), 0, "deferred");
    assert_eq!(service.store_shape, 0, "still pending");
    assert_eq!(
        remote.fetch_since.lock().unwrap().len(),
        1,
        "the delta pull still runs, so a held resync never stops pulls"
    );

    *remote.upsert_fails.lock().unwrap() = false;
    service.sync_cycle(&tx).await;
    assert_eq!(
        *remote.full_fetches.lock().unwrap(),
        1,
        "lands once the push does"
    );
    assert_eq!(service.store_shape, STORE_SHAPE);
}
