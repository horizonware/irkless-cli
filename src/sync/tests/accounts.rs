//! The data of another account took the place of ours while the service ran.

use super::*;
use crate::core::account::SessionLoss;
use std::path::{Path, PathBuf};

/// A store with `owner`'s data and one unsynced task, `id`.
fn fill(dir: &Path, owner: &str, id: &str) {
    let store = Store::new_at(dir.to_path_buf()).unwrap();
    store.add_entity(task(id, owner)).unwrap();
    let state = serde_json::json!({"owner": owner});
    std::fs::write(dir.join("sync_state.json"), state.to_string()).unwrap();
}

/// A service for `ann`, whose data has just made way for `bob`'s.
fn switched(remote: Arc<MockRemote>) -> (SyncService, PathBuf, TempDir) {
    let tmp = TempDir::new().unwrap();
    let live = tmp.path().join("live");
    fill(&live, "ann", TASK_ID);
    let store = Store::new_at(live.clone()).unwrap();
    let service = SyncService::new(Arc::new(Mutex::new(store)), remote);
    std::fs::rename(&live, tmp.path().join("aside")).unwrap();
    fill(&live, "bob", TASK_ID);
    (service, live, tmp)
}

/// The data: the files of the locks come and stay.
fn contents(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|path| path.extension().is_none_or(|e| e != "lock"))
        .map(|path| (path.clone(), std::fs::read_to_string(path).unwrap()))
        .collect();
    files.sort();
    files
}

#[tokio::test]
async fn a_cycle_neither_pushes_nor_merges_over_another_accounts_data() {
    let remote = Arc::new(MockRemote::default());
    *remote.etag.lock().unwrap() = Some("v1".to_string());
    let (mut service, live, _tmp) = switched(remote.clone());
    let before = contents(&live);
    let (tx, mut rx) = mpsc::channel(8);

    service.sync_cycle(&tx).await;

    assert!(remote.attempts.lock().unwrap().is_empty());
    assert_eq!(*remote.status_probes.lock().unwrap(), 0);
    assert_eq!(contents(&live), before);
    let turn = wait_for_turn(&live, std::time::Duration::ZERO).await;
    assert!(turn.is_some(), "left to a window that is signed in to it");
    assert!(matches!(
        rx.try_recv(),
        Ok(SyncEvent::Session(Some(SessionLoss::OtherAccount)))
    ));
}

#[tokio::test]
async fn the_push_on_quit_sends_nothing_of_another_account() {
    let remote = Arc::new(MockRemote::default());
    let (service, live, _tmp) = switched(remote.clone());
    let before = contents(&live);
    let (tx, _rx) = mpsc::channel(8);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);

    service.final_push(&tx, deadline).await;

    assert!(remote.attempts.lock().unwrap().is_empty());
    assert_eq!(contents(&live), before);
}

/// The answer to a pull arrives after the switch.
#[tokio::test]
async fn a_pull_that_was_under_way_is_not_merged() {
    let remote = Arc::new(MockRemote::default());
    *remote.sync_data.lock().unwrap() = SyncData {
        tasks: vec![task("late", "Late")],
        server_time: Some("2026-12-27T00:00:00Z".to_string()),
        ..SyncData::default()
    };
    let (mut service, live, _tmp) = switched(remote);
    let before = contents(&live);
    let (tx, _rx) = mpsc::channel(8);

    assert!(service.fetch_and_merge(&tx, None).await.is_err());

    assert_eq!(contents(&live), before);
}

/// Saving a sync's results keeps the owner.
#[tokio::test]
async fn a_cycle_keeps_the_owner() {
    let remote = Arc::new(MockRemote::default());
    *remote.etag.lock().unwrap() = Some("v1".to_string());
    let tmp = TempDir::new().unwrap();
    fill(tmp.path(), "ann", TASK_ID);
    let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
    let mut service = SyncService::new(Arc::new(Mutex::new(store)), remote.clone());
    let (tx, _rx) = mpsc::channel(8);

    service.sync_cycle(&tx).await;

    assert_eq!(remote.attempts.lock().unwrap().len(), 1);
    let state = service.store.lock().await.load_sync_state().unwrap();
    assert_eq!(state.last_etag.as_deref(), Some("v1"));
    assert_eq!(state.owner.as_deref(), Some("ann"));
}

/// With an unreadable state it isn't known whose data this is, nor where the
/// last sync got to: wait until it is.
#[tokio::test]
async fn an_unreadable_state_is_kept_and_nothing_is_synced() {
    let remote = Arc::new(MockRemote::default());
    let tmp = TempDir::new().unwrap();
    fill(tmp.path(), "ann", TASK_ID);
    let path = tmp.path().join("sync_state.json");
    std::fs::write(&path, "{not json").unwrap();
    let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
    let service = SyncService::new(Arc::new(Mutex::new(store)), remote.clone());
    let (cmd_tx, cmd_rx) = mpsc::channel(4);
    let (tx, _rx) = mpsc::channel(8);

    cmd_tx.send(SyncCommand::EntityChanged).await.unwrap();
    cmd_tx.send(SyncCommand::Shutdown).await.unwrap();
    service.run(cmd_rx, tx).await;

    assert!(remote.attempts.lock().unwrap().is_empty());
    assert_eq!(*remote.status_probes.lock().unwrap(), 0);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{not json");
}
