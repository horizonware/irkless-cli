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
        client: Some(client),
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
