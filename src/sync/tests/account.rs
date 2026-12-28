//! The 402 gate (`billing-entitlement-guide`): never retried, nothing
//! discarded; read-only keeps pulling, locked pauses sync; the billing
//! summary turns it back on (see `sync/account.rs`).

use super::*;
use crate::core::account::AccountStanding;

const TASK_B: &str = "44444444-4444-4444-8444-444444444444";

pub(super) const EXPIRED: &str = r#"{"error":"account_expired","message":"Your trial has ended.","userType":"trial","access":{"standing":"read_only","reason":"trial_expired","readOnlyUntil":"2026-10-29T10:00:00+00:00"}}"#;

fn read_only() -> AccountStanding {
    AccountStanding::ReadOnly {
        until: Some("2026-10-29T10:00:00+00:00".to_string()),
    }
}

async fn dirty_task_ids(service: &SyncService) -> Vec<String> {
    let store = service.store.lock().await;
    store
        .get_needing_sync::<Task>()
        .unwrap()
        .into_iter()
        .map(|t| t.entity.id)
        .collect()
}

fn standings(rx: &mut mpsc::Receiver<SyncEvent>) -> Vec<AccountStanding> {
    let mut seen = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let SyncEvent::AccountStanding(standing) = event {
            seen.push(standing);
        }
    }
    seen
}

#[tokio::test]
async fn an_account_expired_push_goes_read_only_keeps_the_row_and_stops_retrying() {
    let remote = Arc::new(MockRemote::default());
    *remote.upsert_payment_required.lock().unwrap() = Some(EXPIRED.to_string());
    *remote.billing.lock().unwrap() = Some(read_only());
    let (mut service, _tmp) = harness(remote.clone());
    service
        .store
        .lock()
        .await
        .add_entity(task(TASK_ID, "Local"))
        .unwrap();
    let (tx, mut rx) = mpsc::channel(8);

    service.sync_cycle(&tx).await;

    assert_eq!(service.account, read_only());
    assert_eq!(standings(&mut rx), vec![read_only()], "the TUI is told");
    assert_eq!(
        dirty_task_ids(&service).await,
        vec![TASK_ID],
        "nothing discarded"
    );
    assert_eq!(*remote.rejected_attempts.lock().unwrap(), 1);

    // Next cycles: no write reaches the server, but pulls go on.
    service.sync_cycle(&tx).await;
    service.sync_cycle(&tx).await;
    assert_eq!(
        *remote.rejected_attempts.lock().unwrap(),
        1,
        "402 never retried"
    );
    assert_eq!(
        *remote.status_probes.lock().unwrap(),
        3,
        "read-only still polls"
    );
    assert_eq!(dirty_task_ids(&service).await, vec![TASK_ID]);
}

#[tokio::test]
async fn a_402_stops_the_rest_of_the_push_pass() {
    let remote = Arc::new(MockRemote::default());
    *remote.upsert_payment_required.lock().unwrap() = Some(EXPIRED.to_string());
    let (service, _tmp) = harness(remote.clone());
    {
        let store = service.store.lock().await;
        store.add_entity(task(TASK_ID, "One")).unwrap();
        store.add_entity(task(TASK_B, "Two")).unwrap();
    }
    let (tx, _rx) = mpsc::channel(8);

    let tally = service.push_changes(&tx).await.unwrap();

    assert_eq!(
        *remote.rejected_attempts.lock().unwrap(),
        1,
        "one call, not two"
    );
    assert_eq!(tally.failed, 2);
    assert_eq!(dirty_task_ids(&service).await.len(), 2);
}

#[tokio::test]
async fn a_locked_account_pauses_sync_entirely() {
    let remote = Arc::new(MockRemote::default());
    *remote.status_payment_required.lock().unwrap() = true;
    *remote.billing.lock().unwrap() = Some(AccountStanding::Locked);
    let (mut service, _tmp) = harness(remote.clone());
    service
        .store
        .lock()
        .await
        .add_entity(task(TASK_ID, "Local"))
        .unwrap();
    // Locked shows on the status probe; the push before it had nothing
    // refused yet (an offline-like failure keeps the row).
    *remote.upsert_fails.lock().unwrap() = true;
    let (tx, mut rx) = mpsc::channel(8);

    service.sync_cycle(&tx).await;
    assert_eq!(service.account, AccountStanding::Locked);
    assert_eq!(standings(&mut rx), vec![AccountStanding::Locked]);

    let probes = *remote.status_probes.lock().unwrap();
    service.sync_cycle(&tx).await;
    assert_eq!(
        *remote.status_probes.lock().unwrap(),
        probes,
        "locked: no status poll, no pull"
    );
    assert_eq!(
        *remote.billing_reads.lock().unwrap(),
        1,
        "only billing is read"
    );
    assert_eq!(dirty_task_ids(&service).await, vec![TASK_ID], "cache kept");
}

#[tokio::test]
async fn a_renewed_subscription_turns_the_push_back_on() {
    let remote = Arc::new(MockRemote::default());
    *remote.billing.lock().unwrap() = Some(read_only());
    let (service, _tmp) = harness(remote.clone());
    let mut service = service.with_account(read_only());
    service
        .store
        .lock()
        .await
        .add_entity(task(TASK_ID, "Kept"))
        .unwrap();
    let (tx, mut rx) = mpsc::channel(8);

    service.sync_cycle(&tx).await;
    assert!(
        remote.upserts.lock().unwrap().is_empty(),
        "held while read-only"
    );

    *remote.billing.lock().unwrap() = Some(AccountStanding::Full);
    service.sync_cycle(&tx).await;

    assert_eq!(service.account, AccountStanding::Full);
    assert_eq!(standings(&mut rx), vec![AccountStanding::Full]);
    assert_eq!(
        remote.upserts.lock().unwrap().len(),
        1,
        "the kept row is sent"
    );
    assert!(dirty_task_ids(&service).await.is_empty());
}

#[tokio::test]
async fn grace_keeps_pushing_and_clears_once_the_payment_is_fixed() {
    let grace = AccountStanding::Grace {
        ends: "2026-11-11T10:00:00+00:00".to_string(),
    };
    let remote = Arc::new(MockRemote::default());
    *remote.billing.lock().unwrap() = Some(grace.clone());
    let (service, _tmp) = harness(remote.clone());
    let mut service = service.with_account(grace.clone());
    service
        .store
        .lock()
        .await
        .add_entity(task(TASK_ID, "Edited"))
        .unwrap();
    let (tx, mut rx) = mpsc::channel(8);

    service.sync_cycle(&tx).await;
    assert_eq!(service.account, grace);
    assert_eq!(
        remote.upserts.lock().unwrap().len(),
        1,
        "grace still pushes"
    );
    assert!(standings(&mut rx).is_empty(), "unchanged: no event");

    *remote.billing.lock().unwrap() = Some(AccountStanding::Full);
    service.sync_cycle(&tx).await;
    assert_eq!(service.account, AccountStanding::Full);
    assert_eq!(standings(&mut rx), vec![AccountStanding::Full]);

    let reads = *remote.billing_reads.lock().unwrap();
    service.sync_cycle(&tx).await;
    assert_eq!(
        *remote.billing_reads.lock().unwrap(),
        reads,
        "full: billing no longer polled"
    );
}

#[tokio::test]
async fn a_billing_error_keeps_the_account_lapsed() {
    let remote = Arc::new(MockRemote::default());
    // `billing` None: the summary carries no standing.
    let (service, _tmp) = harness(remote.clone());
    let mut service = service.with_account(AccountStanding::Locked);
    let (tx, _rx) = mpsc::channel(8);

    service.sync_cycle(&tx).await;

    assert_eq!(service.account, AccountStanding::Locked);
    assert_eq!(*remote.status_probes.lock().unwrap(), 0);
}

#[tokio::test]
async fn a_resync_never_snapshots_over_rows_a_lapsed_account_holds() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let mut service = service.with_account(read_only());
    service.rank_epoch = Some('0');
    service
        .store
        .lock()
        .await
        .add_entity(task(TASK_ID, "Held"))
        .unwrap();
    let (tx, _rx) = mpsc::channel(8);

    let done = service
        .resync_snapshot(&tx, Some('1'), None, None)
        .await
        .unwrap();

    assert!(!done, "deferred: a held row would be lost to the snapshot");
    assert_eq!(*remote.full_fetches.lock().unwrap(), 0);
    assert_eq!(dirty_task_ids(&service).await, vec![TASK_ID]);
}
