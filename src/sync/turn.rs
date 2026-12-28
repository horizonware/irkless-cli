//! One sync at a time for a profile's data, whichever process runs it.
//!
//! Two at once would push the same rows. The server takes a row sent twice as
//! one, but not in order: a version one of them read before an edit can
//! arrive after the edit the other sent, and replace it. And each would move
//! the cursor and the rank epoch the other goes by.
//!
//! So a sync takes the turn (`sync.<env>.lock`) for all of a cycle, and reads
//! the sync state again when it has it. A window that doesn't get the turn has
//! nothing to do but wait: the changes of every window are in the same store,
//! so whoever syncs sends them.
//!
//! Nothing here blocks: the turn is tried again later, and [`ready`]
//! lets go of the store while another process uses the files, so the window
//! can go on drawing.

use log::{debug, info};
use std::time::Duration;
use tokio::sync::{Mutex, MutexGuard, mpsc};

use super::{SYNC_INTERVAL_SECS, SyncEvent, SyncService};
use crate::file_lock::{FileLock, Turn};
use crate::store::Store;

/// How soon to ask again for the turn.
const ASK_AGAIN: Duration = Duration::from_secs(1);

/// How long others may have the turn before the user hears that changes are
/// waiting. A sync rarely takes that long.
const PATIENCE: Duration = Duration::from_secs(10);

/// How long a start waits for the turn.
pub(crate) const START_WAIT: Duration = Duration::from_secs(5);

/// Try for the turn to sync the data in `dir` for up to `wait`. `None`:
/// another process kept it.
pub(crate) async fn wait_for_turn(dir: &std::path::Path, wait: Duration) -> Option<Turn> {
    let path = FileLock::of_data(dir).beside("sync");
    let latest = tokio::time::Instant::now() + wait;
    loop {
        if let Some(turn) = Turn::take(&path) {
            return Some(turn);
        }
        if tokio::time::Instant::now() >= latest {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The store, once no other process uses its files (or one doesn't let go of
/// them, and using the store will say so).
pub(super) async fn ready(store: &Mutex<Store>) -> MutexGuard<'_, Store> {
    loop {
        let store = store.lock().await;
        if store.is_ready() {
            return store;
        }
        drop(store);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

impl SyncService {
    /// See [`ready`].
    pub(super) async fn store(&self) -> MutexGuard<'_, Store> {
        ready(&self.store).await
    }

    /// The turn, if it can be had now.
    pub(super) async fn turn(&self) -> Option<Turn> {
        let dir = self.store.lock().await.data_dir().to_path_buf();
        wait_for_turn(&dir, Duration::ZERO).await
    }

    /// The turn for a cycle. If another process has it, the user hears so
    /// only when that goes on for long and changes are waiting.
    pub(super) async fn take_turn(&mut self, event_tx: &mpsc::Sender<SyncEvent>) -> Option<Turn> {
        let turn = self.turn().await;
        if turn.is_some() {
            self.turned_away = None;
            // Another process may have saved another state.
            self.state_unknown |= self.state_loaded;
            return turn;
        }
        let since = *self.turned_away.get_or_insert_with(|| {
            debug!("[sync] Another process is syncing");
            tokio::time::Instant::now()
        });
        if since.elapsed() >= PATIENCE {
            let failed = self.store().await.count_needing_sync();
            info!("[sync] Another process keeps syncing; {failed} change(s) wait");
            if failed > 0 {
                let event = SyncEvent::PushComplete {
                    synced: 0,
                    failed,
                    refused: Vec::new(),
                };
                if event_tx.try_send(event).is_ok() {
                    // The next pass says how it went, whatever it did.
                    self.push_trouble
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            // Say it again only after as long.
            self.turned_away = Some(tokio::time::Instant::now());
        }
        None
    }

    /// How long to wait for the next cycle.
    pub(super) const fn interval(&self) -> Duration {
        if self.turned_away.is_some() {
            ASK_AGAIN
        } else {
            Duration::from_secs(SYNC_INTERVAL_SECS)
        }
    }
}
