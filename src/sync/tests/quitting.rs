//! Quitting never waits long for a slow server, and loses nothing.

use super::*;
use crate::api::test_server::{client_for, serve_status_after};
use crate::app::{App, PendingMutation};
use crate::core::attachments::AttachParent;
use crate::runtime::{Foreground, StoreHandler, Wish, process_next_mutation_in};
use std::time::Duration;

async fn unsent(remote: &Arc<MockRemote>, rows: usize) -> (SyncService, TempDir) {
    let (mut service, tmp) = harness(remote.clone());
    service.quit_timeout = Duration::from_millis(60);
    {
        let store = service.store.lock().await;
        for i in 0..rows {
            let id = format!("aaaaaaaa-0000-4000-8000-00000000000{i}");
            store.add_entity(task(&id, "Unsent")).unwrap();
        }
    }
    (service, tmp)
}

#[tokio::test]
async fn quitting_against_a_stalled_server_is_bounded_as_a_whole() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = unsent(&remote, 3).await;
    let store = service.store.clone();
    *remote.upsert_hangs.lock().unwrap() = true;
    let (cmd_tx, cmd_rx) = mpsc::channel(8);
    let (tx, _rx) = mpsc::channel(8);
    cmd_tx.send(SyncCommand::Shutdown).await.unwrap();

    tokio::time::timeout(Duration::from_secs(5), service.run(cmd_rx, tx))
        .await
        .expect("quits on its own");

    let store = store.lock().await;
    assert_eq!(store.count_needing_sync(), 3, "all kept");
    assert!(!store.push_gate().is_up());
}

/// The quit comes while a cycle is waiting for the server.
#[tokio::test]
async fn quitting_does_not_wait_for_a_running_cycle_to_finish() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = unsent(&remote, 3).await;
    let store = service.store.clone();
    *remote.upsert_hangs.lock().unwrap() = true;
    let (cmd_tx, cmd_rx) = mpsc::channel(8);
    let (tx, _rx) = mpsc::channel(8);
    let running = tokio::spawn(service.run(cmd_rx, tx));
    cmd_tx.send(SyncCommand::EntityChanged).await.unwrap();
    while *remote.upsert_hung.lock().unwrap() == 0 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    cmd_tx.send(SyncCommand::Shutdown).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .expect("quits on its own")
        .unwrap();

    assert_eq!(*remote.upsert_hung.lock().unwrap(), 1, "no new request");
    assert_eq!(store.lock().await.count_needing_sync(), 3);
}

/// A server that answers gets everything, also what changed during a cycle.
#[tokio::test]
async fn quitting_sends_what_is_left() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = unsent(&remote, 3).await;
    let store = service.store.clone();
    let (cmd_tx, cmd_rx) = mpsc::channel(8);
    let (tx, _rx) = mpsc::channel(8);
    cmd_tx.send(SyncCommand::Shutdown).await.unwrap();

    service.run(cmd_rx, tx).await;

    assert_eq!(remote.upserts.lock().unwrap().len(), 3);
    assert_eq!(store.lock().await.count_needing_sync(), 0);
}

/// A change made while a cycle runs is pushed right after it, not at the next
/// poll.
#[tokio::test]
async fn a_change_during_a_cycle_starts_another_one() {
    let remote = Arc::new(MockRemote::default());
    let (service, tmp) = unsent(&remote, 1).await;
    let (cmd_tx, cmd_rx) = mpsc::channel(8);
    let (tx, _rx) = mpsc::channel(64);
    let dir = tmp.path().to_path_buf();
    let signal = cmd_tx.clone();
    *remote.during_upsert.lock().unwrap() = Some(Box::new(move || {
        let store = Store::new_at(dir.clone()).unwrap();
        if store.add_entity(task(TASK_ID, "Meanwhile")).unwrap() {
            signal.try_send(SyncCommand::EntityChanged).unwrap();
        }
    }));
    let running = tokio::spawn(service.run(cmd_rx, tx));
    cmd_tx.send(SyncCommand::EntityChanged).await.unwrap();

    for _ in 0..1000 {
        if remote.upserts.lock().unwrap().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    assert_eq!(remote.upserts.lock().unwrap().len(), 2);
    running.abort();
}

/// Asks to quit as soon as it is drawn.
struct Quitter(bool);

impl Foreground for Quitter {
    fn tick(&mut self, _app: &mut App) -> Wish {
        if std::mem::replace(&mut self.0, true) {
            Wish::Continue
        } else {
            Wish::Quit
        }
    }
}

/// The app waits for the upload, then sends the edits made before it and the
/// one queued behind it.
#[tokio::test]
async fn quitting_during_an_upload_still_sends_the_edits() {
    let (base, received, answer) =
        serve_status_after("201 Created", r#"{"id":"a1","filename":"report.pdf"}"#).await;
    let remote = Arc::new(MockRemote::default());
    let (service, tmp) = harness(remote.clone());
    let store = service.store.clone();
    // No pull: this server's rows know nothing of the upload.
    *remote.full_offline.lock().unwrap() = true;
    let synced = task(TASK_ID, "Synced");
    store
        .lock()
        .await
        .merge_snapshot(vec![synced.clone()])
        .unwrap();
    let file = tmp.path().join("report.pdf");
    std::fs::write(&file, b"pdf").unwrap();
    let (client, _tokens) = client_for(base);
    let (cmd_tx, cmd_rx) = mpsc::channel(32);
    let (tx, rx) = mpsc::channel(32);
    let handler = StoreHandler {
        store: store.clone(),
        sync_cmd_tx: cmd_tx.clone(),
        client: Some(Arc::new(client)),
    };
    let mut app = App::new(vec![], vec![], vec![synced], vec![], None);
    let parent = AttachParent::Task(TASK_ID.to_string());
    app.enqueue_mutation(PendingMutation::UploadAttachment(parent, file));
    app.enqueue_mutation(PendingMutation::UpdateNotes(
        TASK_ID.to_string(),
        "Last words".to_string(),
    ));
    let running = tokio::spawn(service.run(cmd_rx, tx));

    let mut ui = Quitter(false);
    let (_, ()) = tokio::join!(
        process_next_mutation_in(&mut app, &handler, &mut ui),
        async {
            received.await.unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            answer.send(()).unwrap();
        }
    );
    assert!(app.loop_flags.should_quit);
    while app.has_pending_mutations() {
        process_next_mutation_in(&mut app, &handler, &mut ui).await;
    }
    drop(rx);
    cmd_tx.send(SyncCommand::Shutdown).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .expect("quits on its own")
        .unwrap();

    let body = {
        let upserts = remote.upserts.lock().unwrap();
        serde_json::to_value(&upserts.last().unwrap().2).unwrap()
    };
    assert_eq!(body["notes"], "Last words");
    let store = store.lock().await;
    assert_eq!(store.count_needing_sync(), 0);
    let tasks = store.load_workspace().unwrap().tasks;
    assert_eq!(tasks[0].attachments[0].id, "a1", "the upload is kept too");
}

/// Dropping a request that renews the sign-in could lose the new one.
#[tokio::test]
async fn quitting_waits_for_a_sign_in_being_renewed_and_no_longer() {
    let remote = MockRemote::default();
    remote.refreshing.store(true, Ordering::Relaxed);
    let work = async {
        tokio::time::sleep(Duration::from_millis(40)).await;
        remote.refreshing.store(false, Ordering::Relaxed);
        std::future::pending::<()>().await;
    };
    let deadline = tokio::time::Instant::now() + Duration::from_millis(5);

    let ended = tokio::time::timeout(Duration::from_secs(5), until(deadline, &remote, work))
        .await
        .expect("ends with the renewal");

    assert!(ended.is_none());
    assert!(!remote.refreshing.load(Ordering::Relaxed), "it finished");
}

/// Quit with an undo queued while a long pass runs: the pass stops for it,
/// the queue empties, and the final push sends all of it.
#[tokio::test(flavor = "multi_thread")]
async fn quitting_with_an_undo_waiting_does_not_wait_for_the_whole_pass() {
    const ROWS: usize = 200;
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) = harness(remote.clone());
    service.quit_timeout = Duration::from_secs(120);
    *remote.full_offline.lock().unwrap() = true;
    let store = service.store.clone();
    {
        let store = store.lock().await;
        for n in 0..ROWS {
            let id = format!("cccccccc-0000-4000-8000-000000000{n:03}");
            store.add_entity(task(&id, "T")).unwrap();
        }
    }
    let slow = || std::thread::sleep(Duration::from_millis(20));
    *remote.during_upsert.lock().unwrap() = Some(Box::new(slow));
    let (cmd_tx, cmd_rx) = mpsc::channel(32);
    let (tx, _rx) = mpsc::channel(32);
    let handler = StoreHandler {
        store: store.clone(),
        sync_cmd_tx: cmd_tx.clone(),
        client: None,
    };
    let id = "cccccccc-0000-4000-8000-000000000199".to_string();
    let mut app = App::new(vec![], vec![], vec![], vec![], None);
    let workspace = store.lock().await.load_workspace().unwrap();
    app.apply_workspace(workspace);
    app.enqueue_mutation(PendingMutation::ToggleFlag(id.clone()));
    process_next_mutation_in(&mut app, &handler, &mut Quitter(true)).await;
    let running = tokio::spawn(service.run(cmd_rx, tx));
    while remote.attempts.lock().unwrap().is_empty() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    app.enqueue_mutation(PendingMutation::Undo);
    app.enqueue_mutation(PendingMutation::UpdateNotes(id, "Last words".to_string()));
    app.loop_flags.should_quit = true;
    let mut said = Vec::new();
    while app.has_pending_mutations() {
        process_next_mutation_in(&mut app, &handler, &mut Quitter(true)).await;
        said.extend(app.undo.feedback.clone());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    assert!(remote.attempts.lock().unwrap().len() < ROWS / 2, "stopped");
    assert!(
        said.iter().any(|w| w.starts_with("Undoing once")),
        "{said:?}"
    );
    cmd_tx.send(SyncCommand::Shutdown).await.unwrap();
    running.await.unwrap();
    let store = store.lock().await;
    assert_eq!(store.count_needing_sync(), 0);
    let tasks = store.load_workspace().unwrap().tasks;
    let last = tasks.iter().find(|t| t.id.ends_with("199")).unwrap();
    assert_eq!(last.notes.as_deref(), Some("Last words"));
    assert!(!last.is_flagged, "undone");
}

/// Answers nothing but writes.
struct PullsHang(MockRemote);

#[async_trait::async_trait]
impl RemoteSyncApi for PullsHang {
    async fn check_sync_status(&self) -> Result<SyncStatusProbe> {
        *self.0.status_probes.lock().unwrap() += 1;
        std::future::pending().await
    }
    async fn fetch_changes_since(&self, _: &str) -> Result<SyncData> {
        std::future::pending().await
    }
    async fn fetch_full_snapshot(&self) -> Result<SyncData> {
        std::future::pending().await
    }
    async fn fetch_account_standing(&self) -> Result<Option<AccountStanding>> {
        Ok(None)
    }
    async fn delete_entity(&self, kind: EntityKind, id: &str) -> Result<()> {
        self.0.delete_entity(kind, id).await
    }
    async fn upsert_entity(
        &self,
        kind: EntityKind,
        id: &str,
        data: UpsertPayload,
    ) -> Result<Option<serde_json::Value>> {
        self.0.upsert_entity(kind, id, data).await
    }
}

/// A pull is of no use any more: the whole time goes to the final push, and
/// no other request is made that could renew the sign-in.
#[tokio::test]
async fn quitting_drops_a_pull_and_sends_what_is_left() {
    let remote = Arc::new(PullsHang(MockRemote::default()));
    let (service, _tmp) = harness(remote.clone());
    let store = service.store.clone();
    let (cmd_tx, cmd_rx) = mpsc::channel(8);
    let (tx, _rx) = mpsc::channel(8);
    let running = tokio::spawn(service.run(cmd_rx, tx));
    cmd_tx.send(SyncCommand::EntityChanged).await.unwrap();
    while *remote.0.status_probes.lock().unwrap() == 0 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let late = task(TASK_ID, "Typed during the pull");
    store.lock().await.add_entity(late).unwrap();

    cmd_tx.send(SyncCommand::Shutdown).await.unwrap();
    // The limit is ten seconds.
    tokio::time::timeout(Duration::from_secs(8), running)
        .await
        .expect("does not wait for the pull")
        .unwrap();

    assert_eq!(store.lock().await.count_needing_sync(), 0);
    assert_eq!(*remote.0.status_probes.lock().unwrap(), 1);
}

/// A new task waits for a resync before it gets its place in the order; when
/// quitting waits for that task, a slow download is given up.
#[tokio::test]
async fn a_resync_download_is_given_up_when_quitting_waits_for_it() {
    let remote = Arc::new(PullsHang(MockRemote::default()));
    let (mut service, _tmp) = harness(remote);
    let gate = service.store.lock().await.push_gate().clone();
    let (tx, _rx) = mpsc::channel(8);
    let asking = async {
        loop {
            tokio::time::sleep(Duration::from_millis(100)).await;
            gate.ask();
        }
    };

    let frozen = service.rank_gate.clone();
    let resync = service.resync_snapshot(&tx, Some('1'), None, None);
    tokio::select! {
        done = resync => assert!(!done.unwrap()),
        () = asking => unreachable!("asks for ever"),
        () = tokio::time::sleep(Duration::from_secs(20)) => panic!("still downloading"),
    }

    assert!(!frozen.is_frozen(), "the task can be made now");
}
