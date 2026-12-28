//! Two irkless processes on one profile: a second service with a store of its
//! own is turned away by the same locks as one in another process.

use super::*;
use crate::app::{App, PendingMutation};
use crate::runtime::{StoreHandler, process_next_mutation};
use std::time::Duration;

const OTHER_ID: &str = "55555555-5555-4555-8555-555555555555";

fn another(tmp: &TempDir, remote: &Arc<MockRemote>) -> SyncService {
    let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
    SyncService::new(Arc::new(Mutex::new(store)), remote.clone())
}

/// Give `work` time to get to a request that hangs.
async fn start(work: std::pin::Pin<&mut impl Future>) {
    let begun = tokio::time::timeout(Duration::from_millis(100), work).await;
    assert!(begun.is_err(), "the server doesn't answer");
}

#[tokio::test]
async fn one_process_at_a_time_syncs_and_sends_the_changes_of_both() {
    let remote = Arc::new(MockRemote::default());
    let (mut one, tmp) = harness(remote.clone());
    let mut two = another(&tmp, &remote);
    let (tx, _rx) = mpsc::channel(8);
    let add = async |service: &SyncService, id: &str| {
        let store = service.store.lock().await;
        store.add_entity(task(id, "T")).unwrap();
    };
    add(&one, TASK_ID).await;
    *remote.upsert_hangs.lock().unwrap() = true;
    {
        let mut cycle = std::pin::pin!(one.sync_cycle(&tx));
        start(cycle.as_mut()).await;
        add(&two, OTHER_ID).await;
        let sent = remote.attempts.lock().unwrap().len();
        two.sync_cycle(&tx).await;
        assert_eq!(remote.attempts.lock().unwrap().len(), sent, "turned away");
        assert!(two.interval() < Duration::from_secs(SYNC_INTERVAL_SECS));
        // Cut off, as when that process ends.
    }
    *remote.upsert_hangs.lock().unwrap() = false;
    two.sync_cycle(&tx).await;
    assert_eq!(two.interval(), Duration::from_secs(SYNC_INTERVAL_SECS));
    assert_eq!(one.store.lock().await.count_needing_sync(), 0);
}

#[tokio::test]
async fn a_sync_goes_on_from_where_the_last_process_got_to() {
    let remote = Arc::new(MockRemote::default());
    let (mut one, tmp) = harness(remote.clone());
    let mut two = another(&tmp, &remote);
    two.load_state().await.unwrap();
    one.last_etag = Some("\"seven\"".to_string());
    one.rank_epoch = Some('1');
    one.save_state().await.unwrap();

    let (tx, _rx) = mpsc::channel(8);
    let _turn = two.take_turn(&tx).await.unwrap();
    assert!(two.may_sync().await);
    assert_eq!(two.last_etag.as_deref(), Some("\"seven\""));
    assert_eq!(two.rank_epoch, Some('1'));
}

#[tokio::test]
async fn the_last_push_waits_for_the_turn_but_not_for_ever() {
    let remote = Arc::new(MockRemote::default());
    let (one, tmp) = harness(remote.clone());
    let two = another(&tmp, &remote);
    two.store
        .lock()
        .await
        .add_entity(task(TASK_ID, "T"))
        .unwrap();
    let turn = one.turn().await.unwrap();
    let (tx, _rx) = mpsc::channel(8);
    let soon = || tokio::time::Instant::now() + Duration::from_millis(150);
    two.final_push(&tx, soon()).await;
    assert_eq!(two.store.lock().await.count_needing_sync(), 1, "kept");
    drop(turn);
    two.final_push(&tx, soon()).await;
    assert_eq!(two.store.lock().await.count_needing_sync(), 0);
}

#[tokio::test]
async fn an_undo_waits_for_another_process_that_is_sending_the_row() {
    let remote = Arc::new(MockRemote::default());
    let (one, tmp) = harness(remote.clone());
    let two = another(&tmp, &remote);
    let row = task(TASK_ID, "T");
    let store = two.store.lock().await;
    store.merge_snapshot(vec![row.clone()]).unwrap();
    drop(store);
    let (sync_cmd_tx, _) = mpsc::channel(64);
    let handler = StoreHandler {
        store: two.store.clone(),
        sync_cmd_tx,
        client: None,
    };
    let mut app = App::new(vec![], vec![], vec![row], vec![], None);
    let act = async |app: &mut App, mutation| {
        app.undo.cooldown_until = None;
        app.enqueue_mutation(mutation);
        process_next_mutation(app, &handler).await;
    };
    act(&mut app, PendingMutation::ToggleFlag(TASK_ID.into())).await;

    let (tx, _rx) = mpsc::channel(8);
    *remote.upsert_hangs.lock().unwrap() = true;
    {
        let mut push = std::pin::pin!(one.push_changes(&tx));
        start(push.as_mut()).await;
        act(&mut app, PendingMutation::Undo).await;
        assert!(app.data.tasks[0].is_flagged, "put off");
        assert!(app.has_pending_mutations(), "tried again later");
        let gate = one.store.lock().await.push_gate().clone();
        assert!(gate.is_asked(), "the push is to stop after this row");
    }
    app.undo.cooldown_until = None;
    process_next_mutation(&mut app, &handler).await;
    assert!(!app.data.tasks[0].is_flagged);
    let gate = one.store.lock().await.push_gate().clone();
    assert!(!gate.is_asked(), "nobody waits any more");
}
