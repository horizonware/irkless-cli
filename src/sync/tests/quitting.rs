//! Quitting never waits long for a slow server, and loses nothing.

use super::*;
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
