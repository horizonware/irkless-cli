//! Account standing in the sync loop (`billing-entitlement-guide`, "The 402
//! gate", "Client notes"). A 402 is never retried: `account_expired` turns
//! the push off (pulls go on), `account_locked` pauses sync altogether. Local
//! rows stay dirty, so nothing is discarded. While lapsed, every cycle
//! re-reads the billing summary (allowlisted past the gate) to notice a new
//! subscription; full again → the next push sends what was kept. In grace
//! (payment failed, still full) the summary is re-read too, to clear the
//! warning once the payment is fixed.

use log::{debug, info, warn};
use tokio::sync::mpsc;

use super::{SyncEvent, SyncService};
use crate::core::account::AccountStanding;
use crate::models::{Area, Collection, Plan, Project, Tag, Task};
use crate::store::StoredEntity;

impl SyncService {
    /// Take a new standing: remember it and tell the TUI. No-op when same.
    pub(super) async fn adopt_account(
        &mut self,
        event_tx: &mpsc::Sender<SyncEvent>,
        standing: AccountStanding,
    ) {
        if self.account == standing {
            return;
        }
        info!("[sync] Account standing {:?} → {standing:?}", self.account);
        self.account = standing.clone();
        if let Err(e) = event_tx.send(SyncEvent::AccountStanding(standing)).await {
            warn!("[sync] Failed to send AccountStanding: {e}");
        }
    }

    /// While lapsed or in grace, re-read the billing summary (a fixed
    /// payment clears the warning). Errors keep the standing (offline is not
    /// a reason to unlock).
    pub(super) async fn refresh_account(&mut self, event_tx: &mpsc::Sender<SyncEvent>) {
        if self.account == AccountStanding::Full {
            return;
        }
        match self.remote.fetch_account_standing().await {
            Ok(Some(standing)) => self.adopt_account(event_tx, standing).await,
            Ok(None) => debug!("[sync] Billing summary carries no standing"),
            Err(e) => debug!("[sync] Billing summary unavailable: {e}"),
        }
    }

    /// Record a 402 a push hit; the pass stops at the next check.
    pub(super) fn note_account_refusal(&self, standing: AccountStanding) {
        match self.account_refusal.lock() {
            Ok(mut slot) => *slot = Some(standing),
            Err(e) => warn!("[sync] account_refusal lock poisoned; refusal lost: {e}"),
        }
    }

    /// Whether this push pass hit a 402 (stop pushing).
    pub(super) fn push_refused_by_account(&self) -> bool {
        self.account_refusal.lock().map_or_else(
            |e| {
                warn!("[sync] account_refusal lock poisoned; stopping the push: {e}");
                true
            },
            |slot| slot.is_some(),
        )
    }

    /// Adopt the 402 the last push pass hit, if any.
    pub(super) async fn adopt_account_refusal(&mut self, event_tx: &mpsc::Sender<SyncEvent>) {
        let refusal = match self.account_refusal.lock() {
            Ok(mut slot) => slot.take(),
            Err(e) => {
                warn!("[sync] account_refusal lock poisoned: {e}");
                None
            }
        };
        if let Some(standing) = refusal {
            self.adopt_account(event_tx, standing).await;
        }
    }

    /// A pull / status error that is the 402 gate: adopt it, say so.
    pub(super) async fn adopt_read_refusal(
        &mut self,
        event_tx: &mpsc::Sender<SyncEvent>,
        err: &anyhow::Error,
    ) -> bool {
        let Some(standing) = crate::api::account_refusal(err, true) else {
            return false;
        };
        self.adopt_account(event_tx, standing).await;
        true
    }

    /// Rows waiting to be pushed — what a lapsed account holds back. A store
    /// read error counts as one, so a resync never snapshots over it.
    pub(super) async fn count_unpushed(&self) -> usize {
        let store = self.store.lock().await;
        fn count<T: StoredEntity>(store: &crate::store::Store) -> usize {
            store
                .get_needing_sync::<T>()
                .map_or(1, |rows: Vec<_>| rows.len())
        }
        count::<Area>(&store)
            + count::<Project>(&store)
            + count::<Tag>(&store)
            + count::<Task>(&store)
            + count::<Collection>(&store)
            + count::<Plan>(&store)
    }
}
