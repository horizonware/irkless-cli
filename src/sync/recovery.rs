//! Recovery after the server disagreed: drop plans it deleted, re-pull the
//! plan set, and restore tags whose writes it refused.

use anyhow::Result;
use log::{debug, error, info, warn};
use tokio::sync::mpsc;

use super::{SyncEvent, SyncService, notify_reload};
use crate::models::Plan;

impl SyncService {
    /// Before pushing dirty plans: pull the delta and drop every local plan
    /// the server has tombstoned since. Only plan tombstones are applied here
    /// (the cursor does not move); the regular pull merges the rest. Errors
    /// are logged — offline, the push fails anyway.
    pub(super) async fn drop_remotely_deleted_plans(&self, event_tx: &mpsc::Sender<SyncEvent>) {
        let dirty = {
            let store = self.store.lock().await;
            store
                .get_needing_sync::<Plan>()
                .is_ok_and(|d| !d.is_empty())
        };
        if !dirty {
            return;
        }
        let since = self
            .last_sync_time
            .as_deref()
            .unwrap_or("1970-01-01T00:00:00Z");
        let delta = match self.remote.fetch_changes_since(since).await {
            Ok(delta) => delta,
            Err(e) => {
                debug!("[sync] Plan tombstone check failed: {e}");
                return;
            }
        };
        let dead: Vec<Plan> = delta
            .plans
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.deleted_at.is_some())
            .collect();
        match self.store.lock().await.drop_tombstoned_plans(&dead) {
            Ok(0) => {}
            Ok(n) => {
                info!("[sync] Dropped {n} plan(s) deleted on the server before pushing");
                notify_reload(event_tx).await;
            }
            Err(e) => warn!("[sync] Failed to drop deleted plans: {e}"),
        }
    }

    /// Replace the local plans with the server's (after a refused plan write
    /// was dropped): the full snapshot's plans, merged as a snapshot.
    pub(super) async fn repull_plans(&mut self, event_tx: &mpsc::Sender<SyncEvent>) -> Result<()> {
        let snapshot = self.remote.fetch_full_snapshot().await?;
        let Some(plans) = snapshot.plans else {
            self.plans_enabled = false;
            return self.save_state().await;
        };
        self.store.lock().await.merge_plans_snapshot(plans)?;
        notify_reload(event_tx).await;
        Ok(())
    }

    /// After a refused tag write was dropped: restore the server's tags
    /// (full snapshot, local unpushed rows kept), refresh the task-embedded
    /// copies from them, and tell the TUI what the server said.
    pub(super) async fn recover_refused_tags(&mut self, event_tx: &mpsc::Sender<SyncEvent>) {
        match self.remote.fetch_full_snapshot().await {
            Ok(snapshot) => {
                let store = self.store.lock().await;
                let tags = snapshot.tags;
                if let Err(e) = store
                    .merge_snapshot(tags.clone())
                    .and_then(|()| store.refresh_embedded_tags(&tags))
                {
                    warn!("Tag re-pull after a refused write failed: {e}");
                }
            }
            Err(e) => warn!("Tag re-pull after a refused write failed: {e}"),
        }
        let messages: Vec<String> = self
            .tag_refusals
            .lock()
            .map(|mut m| std::mem::take(&mut *m))
            .unwrap_or_default();
        notify_reload(event_tx).await;
        for message in messages {
            if let Err(e) = event_tx.send(SyncEvent::TagRejected(message)).await {
                error!("[sync] Failed to send TagRejected: {e}");
            }
        }
    }

    /// Tell the TUI, once, about changes the store set aside. The count is
    /// only taken when the notice can be delivered; else the next cycle
    /// tries again.
    pub(super) async fn report_set_aside(&self, event_tx: &mpsc::Sender<SyncEvent>) {
        let Ok(slot) = event_tx.try_reserve() else {
            return;
        };
        if let Some(notice) = self.store.lock().await.take_set_aside_notice() {
            slot.send(SyncEvent::SetAside(notice));
        }
    }
}
