//! `SyncEvent::StoreCurrent` (`cli-auto-logbook`): sent only when a poll
//! confirmed the local store is current with the server — a matching `ETag`,
//! a clean delta merge or a completed resync. Never offline, on a locked
//! account, after a deferred resync, or without an `ETag`.

use super::*;

/// Run one cycle and report whether it said the store is current.
async fn cycle_says_current(service: &mut SyncService) -> bool {
    let (tx, mut rx) = mpsc::channel(8);
    service.sync_cycle(&tx).await;
    let mut current = false;
    while let Ok(event) = rx.try_recv() {
        current |= matches!(event, SyncEvent::StoreCurrent);
    }
    current
}

#[tokio::test]
async fn a_matching_etag_says_the_store_is_current() {
    let remote = Arc::new(MockRemote::default());
    *remote.etag.lock().unwrap() = Some("v1".to_string());
    let (mut service, _tmp) = harness(remote);
    service.last_etag = Some("v1".to_string());

    assert!(cycle_says_current(&mut service).await);
}

#[tokio::test]
async fn a_clean_delta_merge_says_the_store_is_current_after_the_reload() {
    let remote = Arc::new(MockRemote::default());
    *remote.etag.lock().unwrap() = Some("v2".to_string());
    *remote.sync_data.lock().unwrap() = SyncData {
        tasks: vec![task(TASK_ID, "From server")],
        ..Default::default()
    };
    let (mut service, _tmp) = harness(remote);
    service.last_etag = Some("v1".to_string());
    let (tx, mut rx) = mpsc::channel(8);

    service.sync_cycle(&tx).await;

    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    let reload = events
        .iter()
        .position(|e| matches!(e, SyncEvent::ServerDataUpdated));
    let current = events
        .iter()
        .position(|e| matches!(e, SyncEvent::StoreCurrent));
    assert!(reload.is_some() && current.is_some(), "{events:?}");
    assert!(reload < current, "reload first: {events:?}");
}

#[tokio::test]
async fn an_offline_poll_says_nothing() {
    let remote = Arc::new(MockRemote::default());
    *remote.etag.lock().unwrap() = Some("v1".to_string());
    *remote.status_offline.lock().unwrap() = true;
    let (mut service, _tmp) = harness(remote);
    service.last_etag = Some("v1".to_string());

    assert!(!cycle_says_current(&mut service).await);
}

#[tokio::test]
async fn a_locked_account_says_nothing() {
    let remote = Arc::new(MockRemote::default());
    *remote.etag.lock().unwrap() = Some("v1".to_string());
    *remote.status_payment_required.lock().unwrap() = true;
    let (mut service, _tmp) = harness(remote);
    service.last_etag = Some("v1".to_string());

    assert!(!cycle_says_current(&mut service).await);
}

#[tokio::test]
async fn no_etag_confirms_nothing() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) = harness(remote);
    service.last_etag = Some("v1".to_string());

    assert!(!cycle_says_current(&mut service).await);
}

#[tokio::test]
async fn a_deferred_resync_says_nothing_until_it_completes() {
    let remote = Arc::new(MockRemote::default());
    *remote.etag.lock().unwrap() = Some("v1".to_string());
    *remote.data_generation.lock().unwrap() = Some(5);
    *remote.upsert_fails.lock().unwrap() = true;
    let (mut service, _tmp) = harness(remote.clone());
    service.last_etag = Some("v1".to_string());
    service.data_generation = Some(4);
    service
        .store
        .lock()
        .await
        .add_entity(task(TASK_ID, "Pending"))
        .unwrap();

    assert!(!cycle_says_current(&mut service).await, "push failed");

    *remote.upsert_fails.lock().unwrap() = false;
    assert!(cycle_says_current(&mut service).await, "resync completed");
}

#[tokio::test]
async fn a_failed_delta_pull_says_nothing() {
    let remote = Arc::new(MockRemote::default());
    *remote.etag.lock().unwrap() = Some("v2".to_string());
    *remote.delta_offline.lock().unwrap() = true;
    let (mut service, _tmp) = harness(remote.clone());
    service.last_etag = Some("v1".to_string());

    assert!(!cycle_says_current(&mut service).await);

    *remote.delta_offline.lock().unwrap() = false;
    assert!(cycle_says_current(&mut service).await, "the retry merged");
}
