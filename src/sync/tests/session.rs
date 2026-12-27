//! A session that ended under a running app: said once, for as long as it
//! lasts, and nothing is lost.

use super::*;
use crate::core::account::SessionLoss;
use reqwest::StatusCode;
const OTHER_ID: &str = "aaaaaaaa-0000-4000-8000-000000000002";

fn session_events(rx: &mut mpsc::Receiver<SyncEvent>) -> Vec<Option<SessionLoss>> {
    let mut out = vec![];
    while let Ok(event) = rx.try_recv() {
        if let SyncEvent::Session(loss) = event {
            out.push(loss);
        }
    }
    out
}

/// The poll finds out: told once, and again when the session is back.
#[tokio::test]
async fn a_lost_session_is_reported_until_it_is_back() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) = harness(remote.clone());
    let (tx, mut rx) = mpsc::channel(64);

    *remote.signed_out.lock().unwrap() = true;
    service.sync_cycle(&tx).await;
    assert_eq!(session_events(&mut rx), [Some(SessionLoss::SignedOut)]);
    service.sync_cycle(&tx).await;
    assert_eq!(session_events(&mut rx), [], "told once");

    // No connection says nothing about the session.
    *remote.signed_out.lock().unwrap() = false;
    *remote.status_offline.lock().unwrap() = true;
    service.sync_cycle(&tx).await;
    assert_eq!(session_events(&mut rx), []);

    *remote.status_offline.lock().unwrap() = false;
    service.sync_cycle(&tx).await;
    assert_eq!(session_events(&mut rx), [None]);
}

/// A push finds out: it ends there, the rows stay, and the reason comes
/// before the report of the push.
#[tokio::test]
async fn a_push_without_a_session_ends_at_the_first_row() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    {
        let store = service.store.lock().await;
        store.add_entity(task(TASK_ID, "A")).unwrap();
        store.add_entity(task(OTHER_ID, "B")).unwrap();
    }
    for id in [TASK_ID, OTHER_ID] {
        remote
            .upsert_statuses
            .lock()
            .unwrap()
            .insert(id.to_string(), StatusCode::UNAUTHORIZED);
    }
    let (tx, mut rx) = mpsc::channel(8);

    let tally = service.push_changes(&tx).await.unwrap();

    assert_eq!(remote.attempts.lock().unwrap().len(), 1);
    assert_eq!(tally.failed, 2);
    assert!(matches!(
        rx.try_recv(),
        Ok(SyncEvent::Session(Some(SessionLoss::SignedOut)))
    ));
    assert!(matches!(
        rx.try_recv(),
        Ok(SyncEvent::PushComplete { failed: 2, .. })
    ));
    assert_eq!(service.store.lock().await.count_needing_sync(), 2);
}
