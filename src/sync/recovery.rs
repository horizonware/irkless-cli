//! Recovery after the server disagreed: drop plans it deleted, re-pull the
//! plan set, and restore tags whose writes it refused.

use anyhow::Result;
use log::{debug, info, warn};
use tokio::sync::mpsc;

use super::{SyncEvent, SyncService, notify_reload};
use crate::core::entity::EntityKind;
use crate::models::Plan;

impl SyncService {
    /// Before pushing dirty plans: pull the delta and drop every local plan
    /// the server has tombstoned since. Only plan tombstones are applied here
    /// (the cursor does not move); the regular pull merges the rest. Errors
    /// are logged. No plan is pushed in this pass when the server didn't
    /// answer, or the store couldn't record what it said.
    pub(super) async fn drop_remotely_deleted_plans(
        &self,
        tally: &mut super::push::PushTally,
        event_tx: &mpsc::Sender<SyncEvent>,
    ) {
        let dirty = {
            let store = self.store().await;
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
        let delta = match self.bounded(self.remote.fetch_changes_since(since)).await {
            Ok(delta) => delta,
            Err(e) => {
                debug!("[sync] Plan tombstone check failed: {e}");
                self.note_session_error(&e);
                if let Some(outage) = super::queue::Outage::of(&e) {
                    tally.outage(outage);
                    self.late_rows().note_kind(EntityKind::Plans);
                }
                return;
            }
        };
        let dead: Vec<Plan> = delta
            .plans
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.deleted_at.is_some())
            .collect();
        match self.store().await.drop_tombstoned_plans(&dead) {
            Ok(0) => {}
            Ok(n) => {
                info!("[sync] Dropped {n} plan(s) deleted on the server before pushing");
                notify_reload(event_tx).await;
            }
            Err(e) => {
                warn!("[sync] Failed to drop deleted plans: {e}");
                tally.kind_over = true;
            }
        }
    }

    /// Replace the local plans with the server's (after a refused plan write
    /// was set aside): the full snapshot's plans, merged as a snapshot.
    pub(super) async fn repull_plans(&mut self, event_tx: &mpsc::Sender<SyncEvent>) -> Result<()> {
        let snapshot = self.remote.fetch_full_snapshot().await?;
        let Some(plans) = snapshot.plans else {
            self.plans_enabled = false;
            return self.save_state().await;
        };
        self.store().await.merge_plans_snapshot(plans)?;
        notify_reload(event_tx).await;
        Ok(())
    }

    /// After a refused tag write was set aside: restore the server's tags
    /// (full snapshot, local unpushed rows kept) and refresh the
    /// task-embedded copies from them.
    pub(super) async fn repull_tags(&mut self, event_tx: &mpsc::Sender<SyncEvent>) -> Result<()> {
        let tags = self.remote.fetch_full_snapshot().await?.tags;
        {
            let store = self.store().await;
            let _held = store.hold()?;
            store.merge_snapshot(tags.clone())?;
            store.refresh_embedded_tags(&tags)?;
            store.strip_gone_tags()?;
        }
        notify_reload(event_tx).await;
        Ok(())
    }

    /// Restore the server's copy of every refused plan and tag write. If that
    /// fails (the refusal may itself come from a bad connection), the rows
    /// would stay missing here, because no delta resends them: mark the
    /// cache stale instead, so the coming polls take a full snapshot.
    pub(super) async fn recover_refused(
        &mut self,
        event_tx: &mpsc::Sender<SyncEvent>,
        tally: super::push::PushTally,
    ) {
        let mut restored = true;
        if tally.rejected > tally.rejected_tags
            && let Err(e) = self.repull_plans(event_tx).await
        {
            warn!("Plans re-pull after a refused write failed: {e}");
            restored = false;
        }
        if tally.rejected_tags > 0
            && let Err(e) = self.repull_tags(event_tx).await
        {
            warn!("Tag re-pull after a refused write failed: {e}");
            restored = false;
        }
        if !restored {
            self.store_shape = 0;
            if let Err(e) = self.save_state().await {
                warn!("Failed to save that the cache is stale: {e:#}");
            }
            // The rows are gone from the store: show that much now.
            notify_reload(event_tx).await;
        }
    }

    /// Tell the TUI there are words about set-aside changes. They stay in the
    /// store until it takes them, so a signal it never gets (it is quitting,
    /// the channel is full) loses nothing: the next cycle signals again, and
    /// what is left is printed on exit.
    pub(super) async fn signal_set_aside(&self, event_tx: &mpsc::Sender<SyncEvent>) {
        if self.store().await.has_set_aside_notice()
            && let Err(e) = event_tx.try_send(SyncEvent::SetAside)
        {
            debug!("[sync] SetAside not delivered: {e}");
        }
    }
}
