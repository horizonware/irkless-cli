//! Two irkless processes on one profile: a second service with a store of its
//! own is turned away by the same locks as one in another process.

use super::*;
use crate::app::{App, PendingMutation, WaitElsewhere};
use crate::runtime::{StoreHandler, process_next_mutation};
use std::time::Duration;

const OTHER_ID: &str = "55555555-5555-4555-8555-555555555555";

fn another(tmp: &TempDir, remote: &Arc<MockRemote>) -> SyncService {
    let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
    SyncService::new(Arc::new(Mutex::new(store)), remote.clone())
}

/// Run `work` until it waits for a request that hangs.
async fn start(remote: &MockRemote, work: std::pin::Pin<&mut impl Future>) {
    let hangs = async {
        while *remote.upsert_hung.lock().unwrap() == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::select! {
        _ = work => panic!("the server doesn't answer"),
        () = hangs => {}
        () = tokio::time::sleep(Duration::from_secs(20)) => panic!("sent nothing"),
    }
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
        start(&remote, cycle.as_mut()).await;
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
    let within = |ms| tokio::time::Instant::now() + Duration::from_millis(ms);
    two.final_push(&tx, within(150)).await;
    assert_eq!(two.store.lock().await.count_needing_sync(), 1, "kept");
    drop(turn);
    two.final_push(&tx, within(20_000)).await;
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
        start(&remote, push.as_mut()).await;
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

/// An undo elsewhere couldn't see such a pass.
#[tokio::test]
async fn nothing_is_pushed_without_the_lock_that_shows_it() {
    let remote = Arc::new(MockRemote::default());
    let (one, tmp) = harness(remote.clone());
    let two = another(&tmp, &remote);
    let store = one.store.lock().await;
    store.add_entity(task(TASK_ID, "T")).unwrap();
    drop(store);
    let theirs = two.store.lock().await.push_gate().begin().unwrap();
    let (tx, _rx) = mpsc::channel(8);
    let tally = one.push_changes(&tx).await.unwrap();
    assert_eq!(tally.failed, 1, "still waiting");
    assert!(remote.attempts.lock().unwrap().is_empty());
    assert!(!one.store.lock().await.push_gate().is_up());
    drop(theirs);
    one.push_changes(&tx).await.unwrap();
    assert_eq!(one.store.lock().await.count_needing_sync(), 0);
}

/// It has nothing to send with, but others may.
#[tokio::test]
async fn a_process_that_is_refused_gives_the_turn_back() {
    let remote = Arc::new(MockRemote::default());
    let (mut one, tmp) = harness(remote.clone());
    let two = another(&tmp, &remote);
    let store = one.store.lock().await;
    store.add_entity(task(TASK_ID, "T")).unwrap();
    drop(store);
    let (tx, _rx) = mpsc::channel(8);
    *remote.upsert_payment_required.lock().unwrap() = Some(super::account::EXPIRED.to_string());
    one.sync_cycle(&tx).await;
    assert!(two.turn().await.is_some(), "a lapsed account");
    *remote.signed_out.lock().unwrap() = true;
    one.sync_cycle(&tx).await;
    assert!(two.turn().await.is_some(), "signed out");
}

/// As when it is stopped in a shell: its push never ends.
#[tokio::test]
async fn an_undo_is_given_up_when_another_process_never_gets_done() {
    let remote = Arc::new(MockRemote::default());
    let (one, tmp) = harness(remote.clone());
    let (sync_cmd_tx, _) = mpsc::channel(64);
    let handler = StoreHandler {
        store: another(&tmp, &remote).store.clone(),
        sync_cmd_tx,
        client: None,
    };
    let rows = vec![task(TASK_ID, "T"), task(OTHER_ID, "O")];
    let store = handler.store.lock().await;
    store.merge_snapshot(rows.clone()).unwrap();
    drop(store);
    let mut app = App::new(vec![], vec![], rows, vec![], None);
    let stored = async || {
        let store = handler.store.lock().await;
        let tasks = store.load_workspace().unwrap().tasks;
        let flag = |id| tasks.iter().find(|t| t.id == id).unwrap().is_flagged;
        (flag(TASK_ID), flag(OTHER_ID))
    };
    app.enqueue_mutation(PendingMutation::ToggleFlag(TASK_ID.into()));
    process_next_mutation(&mut app, &handler).await;

    let stopped = one.store.lock().await.push_gate().begin().unwrap();
    // The second undo counts on the first.
    app.enqueue_mutation(PendingMutation::Undo);
    app.enqueue_mutation(PendingMutation::Undo);
    app.enqueue_mutation(PendingMutation::ToggleFlag(OTHER_ID.into()));
    process_next_mutation(&mut app, &handler).await;
    assert_eq!(stored().await, (true, false), "put off, and what follows");

    app.undo.cooldown_until = None;
    app.undo.elsewhere = WaitElsewhere::since(WaitElsewhere::LIMIT);
    process_next_mutation(&mut app, &handler).await;
    let said = app.undo.feedback.take().unwrap();
    assert!(said.starts_with("Not undone: "), "{said}");
    assert!(app.attach.exit_notes.is_empty());
    process_next_mutation(&mut app, &handler).await;
    assert!(!app.has_pending_mutations());
    assert_eq!(stored().await, (true, true), "the queue goes on");

    // Quitting waits less, and says so in the shell.
    app.loop_flags.should_quit = true;
    app.enqueue_mutation(PendingMutation::Undo);
    app.undo.elsewhere = WaitElsewhere::since(WaitElsewhere::QUIT_LIMIT);
    process_next_mutation(&mut app, &handler).await;
    assert!(!app.has_pending_mutations());
    assert_eq!(app.attach.exit_notes.len(), 1);
    assert!(app.attach.exit_notes[0].ends_with("doesn't finish"));
    assert_eq!(stored().await, (true, true));

    drop(stopped);
    app.loop_flags.should_quit = false;
    for left in [(true, false), (false, false)] {
        app.enqueue_mutation(PendingMutation::Undo);
        process_next_mutation(&mut app, &handler).await;
        assert_eq!(stored().await, left, "still there to be undone");
    }
}
