//! The end of the sync: a cycle that is cut off, and the final push.

use log::{info, warn};
use std::sync::atomic::Ordering;
use tokio::sync::mpsc;

use super::{SyncCommand, SyncEvent, SyncService, until};

/// How long the sync may go on once the app has stopped taking input: the
/// cycle that is running, if any, and the final push together, and the rest of
/// a sign-in renewal at most. What isn't sent by then goes the next time.
/// Before that, the app waits for its queued changes. Each wait for a push of
/// this process is bounded (`PushGate`), but there can be several: up to a
/// request's time limit for roughly every 20 entries queued, as a pass holds
/// off for two seconds only. A push of another process may never end, when
/// that is stopped: an undo gives up waiting for it (`WaitElsewhere`).
pub(super) const QUIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// How a cycle that listened for commands ended.
pub(super) enum CycleEnd {
    /// Ran to its end; `changed`: a local change came in meanwhile.
    Done { changed: bool },
    /// The app is quitting; everything must be over by `deadline`.
    Quit { deadline: tokio::time::Instant },
}

impl SyncService {
    /// Run a sync cycle while listening for commands. Quitting lets a push
    /// that is running go on until the deadline, and drops the rest: like a
    /// crash, that loses nothing, and no pull renews the sign-in for nothing.
    pub(super) async fn cycle_until_quit(
        &mut self,
        cmd_rx: &mut mpsc::Receiver<SyncCommand>,
        event_tx: &mpsc::Sender<SyncEvent>,
    ) -> CycleEnd {
        let quit_timeout = self.quit_timeout;
        let remote = self.remote.clone();
        let quitting = self.quitting.clone();
        let gate = self.store.lock().await.push_gate().clone();
        let mut changed = false;
        let cycle = self.sync_cycle(event_tx);
        tokio::pin!(cycle);
        loop {
            tokio::select! {
                () = &mut cycle => return CycleEnd::Done { changed },
                cmd = cmd_rx.recv() => {
                    if matches!(cmd, Some(SyncCommand::EntityChanged)) {
                        changed = true;
                        continue;
                    }
                    quitting.store(true, Ordering::Relaxed);
                    let now = tokio::time::Instant::now();
                    let deadline = now + quit_timeout;
                    let ends = if gate.is_up() { deadline } else { now };
                    if until(ends, remote.as_ref(), cycle).await.is_none() {
                        warn!("[sync] Quit while a sync was running; it was cut off");
                    }
                    return CycleEnd::Quit { deadline };
                }
            }
        }
    }

    /// The push on quit, cut off at the deadline.
    pub(super) async fn final_push(
        &self,
        event_tx: &mpsc::Sender<SyncEvent>,
        deadline: tokio::time::Instant,
    ) {
        info!("Sync service shutting down");
        if tokio::time::Instant::now() >= deadline {
            return;
        }
        // The app is gone: nothing waits for this push.
        self.store.lock().await.push_gate().thank();
        // Another window that syncs sends this one's changes too.
        let _turn = loop {
            let turn = self.turn().await;
            if turn.is_some() {
                break turn;
            }
            if self.store().await.count_needing_sync() == 0 {
                return;
            }
            if tokio::time::Instant::now() >= deadline {
                warn!("Final push left to the window or command that is syncing");
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        };
        match until(deadline, self.remote.as_ref(), self.push_changes(event_tx)).await {
            Some(Ok(_)) => {}
            Some(Err(e)) => warn!("Final push failed: {e}"),
            None => warn!("Final push cut off: the server is too slow"),
        }
    }
}
