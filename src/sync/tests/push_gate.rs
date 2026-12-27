//! The push gate (undo waits for it) and what a pass reports, whatever
//! started the pass and however it ends.

use super::*;
use crate::store::PushGate;
use std::sync::atomic::{AtomicUsize, Ordering};

const OTHER_ID: &str = "55555555-5555-4555-8555-555555555555";

/// A dirty task, and a remote that counts the upserts made with the gate up
/// and the row named in it.
async fn watched(remote: &Arc<MockRemote>) -> (SyncService, PushGate, Arc<AtomicUsize>, TempDir) {
    let (service, tmp) = harness(remote.clone());
    let gate = {
        let store = service.store.lock().await;
        store.add_entity(task(TASK_ID, "Pending")).unwrap();
        store.push_gate().clone()
    };
    let guarded = Arc::new(AtomicUsize::new(0));
    let (seen, watched_gate) = (guarded.clone(), gate.clone());
    *remote.during_upsert.lock().unwrap() = Some(Box::new(move || {
        assert!(watched_gate.is_up());
        assert!(watched_gate.has_taken(EntityKind::Tasks, TASK_ID));
        seen.fetch_add(1, Ordering::SeqCst);
    }));
    remote.upsert_statuses.lock().unwrap().insert(
        TASK_ID.to_string(),
        reqwest::StatusCode::SERVICE_UNAVAILABLE,
    );
    (service, gate, guarded, tmp)
}

fn pushes(rx: &mut mpsc::Receiver<SyncEvent>) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let SyncEvent::PushComplete {
            synced,
            failed,
            refused,
        } = event
        {
            out.push((synced, failed + refused.len()));
        }
    }
    out
}

/// No pass is told apart from another: the first one, the poll's retries
/// and a resync's push all run with the gate up, and all lower it.
#[tokio::test]
async fn the_gate_is_up_for_every_pass_and_down_after_it() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, gate, guarded, _tmp) = watched(&remote).await;
    let (tx, _rx) = mpsc::channel(32);

    assert!(!gate.is_up());
    for retry in 1..=3 {
        service.sync_cycle(&tx).await;
        assert_eq!(guarded.load(Ordering::SeqCst), retry);
        assert!(!gate.is_up());
    }

    *remote.data_generation.lock().unwrap() = Some(2);
    service.data_generation = Some(1);
    service.sync_cycle(&tx).await;
    assert_eq!(
        guarded.load(Ordering::SeqCst),
        5,
        "the cycle's push and the resync's"
    );
    assert!(!gate.is_up() && !gate.has_taken(EntityKind::Tasks, TASK_ID));
}

#[tokio::test]
async fn a_pass_reports_its_failures_and_their_end() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _gate, _guarded, _tmp) = watched(&remote).await;
    let (tx, mut rx) = mpsc::channel(32);

    service.sync_cycle(&tx).await;
    assert_eq!(pushes(&mut rx), [(0, 1)]);

    remote.upsert_statuses.lock().unwrap().clear();
    service.sync_cycle(&tx).await;
    assert_eq!(pushes(&mut rx), [(1, 0)]);

    service.sync_cycle(&tx).await;
    assert!(pushes(&mut rx).is_empty(), "nothing to do, nothing to say");
}

/// The row that failed is deleted before it was ever sent: nothing is left
/// to push, and the failure must not stay on the status line.
#[tokio::test]
async fn an_idle_pass_clears_an_earlier_failure() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _gate, _guarded, _tmp) = watched(&remote).await;
    let (tx, mut rx) = mpsc::channel(32);
    service
        .store
        .lock()
        .await
        .update_entity::<Task>(TASK_ID, |t| t.title = "x".repeat(300))
        .unwrap();
    service.sync_cycle(&tx).await;
    service
        .store
        .lock()
        .await
        .mark_deleted::<Task>(TASK_ID)
        .unwrap();

    service.sync_cycle(&tx).await;

    assert_eq!(pushes(&mut rx), [(0, 1), (0, 0)]);
}

#[tokio::test]
async fn rows_a_lapsed_account_holds_are_reported() {
    let remote = Arc::new(MockRemote::default());
    let (service, gate, _guarded, _tmp) = watched(&remote).await;
    let service = service.with_account(AccountStanding::ReadOnly { until: None });
    let (tx, mut rx) = mpsc::channel(8);

    service.push_changes(&tx).await.unwrap();

    assert_eq!(pushes(&mut rx), [(0, 1)]);
    assert!(!gate.is_up());
}

#[tokio::test]
async fn a_full_channel_never_blocks_a_pass_and_the_report_follows_later() {
    let remote = Arc::new(MockRemote::default());
    let (service, _gate, _guarded, _tmp) = watched(&remote).await;
    remote.upsert_statuses.lock().unwrap().clear();
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(SyncEvent::StoreCurrent).unwrap();

    service.push_changes(&tx).await.unwrap();
    assert!(pushes(&mut rx).is_empty());
    service.push_changes(&tx).await.unwrap();
    assert_eq!(pushes(&mut rx), [(0, 0)]);
}

/// A server that never answers can't keep the gate up: the pass gives the
/// request up, sends nothing more, and keeps every row.
#[tokio::test]
async fn a_stalled_request_ends_the_pass_with_every_row_kept() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, gate, _guarded, _tmp) = watched(&remote).await;
    service.request_timeout = std::time::Duration::from_millis(20);
    service
        .store
        .lock()
        .await
        .add_entity(task(OTHER_ID, "Next"))
        .unwrap();
    *remote.upsert_hangs.lock().unwrap() = true;
    let (tx, _rx) = mpsc::channel(8);

    let tally = service.push_changes(&tx).await.unwrap();

    assert_eq!(tally.outages, 1);
    assert_eq!(tally.failed, 2);
    assert_eq!(*remote.upsert_hung.lock().unwrap(), 1, "one wait, not two");
    assert!(!gate.is_up());
    let store = service.store.lock().await;
    assert_eq!(store.get_needing_sync::<Task>().unwrap().len(), 2);
}
