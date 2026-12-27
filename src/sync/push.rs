//! Pushing local changes: each dirty row goes up as an upsert or delete in
//! write order; the server's stored copy is adopted back where it is the
//! source of truth (canonical ranks, server ids), refusals are reported.

use anyhow::Result;
use log::{debug, error, info, warn};
use std::sync::atomic::Ordering;
use tokio::sync::mpsc;

use super::payload::{
    UpsertPayload, area_to_api_json, collection_to_api_json, plan_to_api_json, project_to_api_json,
    tag_to_api_json, task_to_api_json,
};
use super::validation::{
    validate_area, validate_collection, validate_entity_id, validate_plan, validate_project,
    validate_tag, validate_task,
};
use super::{SyncEvent, SyncService};
use crate::api::is_rejected_request;
use crate::core::entity::{EntityKind, HasId};
use crate::core::sync_metadata::{SyncState, WithSync};
use crate::models::{Area, Collection, Plan, Project, Tag, Task};
use crate::store::{AdoptOutcome, PushPass, RefusedOutcome, StoredEntity};

/// Kinds whose push response is adopted into the store: the three rank
/// sequences (spec "CLI Adopts Server Ranks").
const fn adopts_push_response(kind: EntityKind) -> bool {
    matches!(
        kind,
        EntityKind::Tasks | EntityKind::Projects | EntityKind::Areas
    )
}

/// The server's own words for a refused write: the `detail` / `message` of its
/// JSON error body, else the raw body, else the error text.
fn refusal_message(err: &anyhow::Error) -> String {
    let Some(http) = err.downcast_ref::<crate::api::HttpStatusError>() else {
        return err.to_string();
    };
    let from_json = serde_json::from_str::<serde_json::Value>(&http.body)
        .ok()
        .and_then(|v| {
            ["detail", "hydra:description", "message", "error"]
                .iter()
                .find_map(|k| v.get(k).and_then(|m| m.as_str()).map(str::to_string))
        });
    let text = from_json.unwrap_or_else(|| http.body.trim().to_string());
    if text.is_empty() {
        format!("{} ({})", http.operation, http.status)
    } else {
        text
    }
}

/// Outcome of one push pass.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct PushTally {
    pub(super) synced: usize,
    /// Rows that may still get through later: network errors, a held or
    /// lapsed account, throttling, server errors, store errors. The only
    /// count that holds a resync back.
    pub(super) failed: usize,
    /// Rows the server refused (400 / 422) that stay dirty and are retried,
    /// but can't be expected to land, and plans it deleted meanwhile.
    pub(super) refused: usize,
    /// Local rows that fail validation and can never be pushed.
    pub(super) invalid: usize,
    /// Plan and tag writes the server refused (400 / 422): set aside, never
    /// retried; the caller re-pulls the server's copies (`cli-plans` D3).
    pub(super) rejected: usize,
    /// Of `rejected`, the tag writes (`cli-tag-management`): the caller
    /// re-pulls the server's tags and shows the refusal.
    pub(super) rejected_tags: usize,
    /// A request of this pass got no answer: the rest was not sent.
    pub(super) stalled: bool,
}

/// How long one request of a push pass may take.
pub(super) const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// A request that got no answer in time.
#[derive(Debug)]
pub(super) struct Stalled;

impl std::fmt::Display for Stalled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the server did not answer in time")
    }
}

impl std::error::Error for Stalled {}

impl PushTally {
    /// Rows this pass left unsynced, whatever the reason.
    const fn unsynced(&self) -> usize {
        self.failed + self.refused + self.invalid
    }
}

impl SyncService {
    /// Push locally modified entities to the API.
    /// Order: areas → projects → tags → tasks → collections → plans
    /// (dependency order: a plan names tasks and projects).
    pub(super) async fn push_changes(
        &self,
        event_tx: &mpsc::Sender<SyncEvent>,
    ) -> Result<PushTally> {
        // Undo / redo wait for this pass, whatever started it. Raised before
        // the first row is read, lowered however the pass ends.
        let pass = self.store.lock().await.push_gate().begin();
        let tally = self.run_pass(&pass, event_tx).await;
        drop(pass);
        self.report_push(event_tx, &tally);
        Ok(tally)
    }

    async fn run_pass(&self, pass: &PushPass, event_tx: &mpsc::Sender<SyncEvent>) -> PushTally {
        // A lapsed account's writes answer 402: send nothing, keep every row
        // (counted as failed so a resync never snapshots over them).
        if !self.account.allows_writes() {
            let held = self.count_unpushed().await;
            debug!(
                "[sync] Account {:?}: push held, {held} row(s) kept",
                self.account
            );
            return PushTally {
                failed: held,
                ..PushTally::default()
            };
        }
        let mut tally = PushTally::default();

        // Push areas
        self.push_typed_entities::<Area>(pass, &mut tally, area_to_api_json, validate_area)
            .await;

        // Push projects
        self.push_typed_entities::<Project>(
            pass,
            &mut tally,
            project_to_api_json,
            validate_project,
        )
        .await;

        // Push tags
        self.push_typed_entities::<Tag>(pass, &mut tally, tag_to_api_json, validate_tag)
            .await;

        // Push tasks
        self.push_typed_entities::<Task>(pass, &mut tally, task_to_api_json, validate_task)
            .await;

        // Push collections
        self.push_typed_entities::<Collection>(
            pass,
            &mut tally,
            collection_to_api_json,
            validate_collection,
        )
        .await;

        // Push plans — only to a server that has them (D1). A plan PUT revives
        // a server tombstone, so plans deleted elsewhere since the last pull
        // are dropped first rather than pushed back to life.
        if self.plans_enabled {
            tally.stalled |= self.drop_remotely_deleted_plans(event_tx).await;
            self.push_typed_entities::<Plan>(pass, &mut tally, plan_to_api_json, validate_plan)
                .await;
        }
        tally
    }

    /// Tell the TUI how the pass went: whenever it did something, something
    /// is still unsynced, or that is no longer so. Never waits for room in
    /// the channel; what couldn't be told is told after the next pass.
    fn report_push(&self, event_tx: &mpsc::Sender<SyncEvent>, tally: &PushTally) {
        let (synced, failed) = (tally.synced, tally.unsynced());
        if failed > 0 {
            warn!("Push complete: {synced} synced, {failed} failed");
        } else if synced > 0 {
            info!("Push complete: {synced} synced, {failed} failed");
        }
        let quiet = synced + failed + tally.rejected == 0;
        if quiet && !self.push_trouble.load(Ordering::Relaxed) {
            return;
        }
        match event_tx.try_send(SyncEvent::PushComplete { synced, failed }) {
            Ok(()) => self.push_trouble.store(failed > 0, Ordering::Relaxed),
            Err(e) => {
                debug!("[sync] PushComplete not delivered: {e}");
                self.push_trouble.store(true, Ordering::Relaxed);
            }
        }
    }

    /// Await one request of a push pass, but not for ever: undo, later edits
    /// and quitting wait for the pass. After a stall the pass stops; the
    /// rows it didn't reach stay dirty for the next one.
    pub(super) async fn bounded<R>(&self, request: impl Future<Output = Result<R>>) -> Result<R> {
        tokio::time::timeout(self.request_timeout, request)
            .await
            .unwrap_or_else(|_| Err(Stalled.into()))
    }

    /// Push entities of a given type using a curated body builder function.
    /// The `to_api_json` closure produces the API body (id excluded).
    async fn push_typed_entities<T>(
        &self,
        pass: &PushPass,
        tally: &mut PushTally,
        to_api_json: fn(&T) -> UpsertPayload,
        validate: fn(&T) -> Result<()>,
    ) where
        T: StoredEntity + std::fmt::Debug,
    {
        let dirty: Vec<WithSync<T>> = {
            let store = self.store.lock().await;
            match store.get_needing_sync() {
                Ok(dirty) => {
                    let ids = dirty
                        .iter()
                        .map(|e: &WithSync<T>| e.entity.id().to_string());
                    pass.take(T::KIND, ids);
                    dirty
                }
                Err(e) => {
                    error!(
                        "Failed to get {} needing sync: {e}",
                        T::KIND.as_store_name()
                    );
                    tally.failed += 1;
                    return;
                }
            }
        };
        for entry in &dirty {
            // A 402 or a stall earlier in this pass: every write would meet
            // it. Keep the rest dirty and stop calling the server.
            if tally.stalled || self.push_refused_by_account() {
                tally.failed += 1;
                continue;
            }
            match &entry.sync.sync_state {
                SyncState::Deleted => self.push_delete(tally, &entry.entity).await,
                SyncState::New | SyncState::Updated if entry.sync.deleted_on_server => {
                    debug!(
                        "[sync] {} {} was deleted on the server; not sent",
                        T::KIND.as_store_name(),
                        entry.entity.id()
                    );
                    tally.refused += 1;
                }
                SyncState::New | SyncState::Updated => {
                    if let Err(e) = validate(&entry.entity) {
                        warn!(
                            "Skipping invalid local {} {}: {e}",
                            T::KIND.as_store_name(),
                            entry.entity.id()
                        );
                        tally.invalid += 1;
                        continue;
                    }
                    if entry.sync.is_local_only()
                        && !self.record_first_push(tally, &entry.entity).await
                    {
                        continue;
                    }
                    self.push_upsert(tally, &entry.entity, to_api_json(&entry.entity))
                        .await;
                }
                SyncState::Synced => {}
            }
        }
    }

    async fn push_delete<T: StoredEntity>(&self, tally: &mut PushTally, entity: &T) {
        let (name, id) = (T::KIND.as_store_name(), entity.id());
        if let Err(e) = validate_entity_id(name, id) {
            warn!("Skipping invalid local delete for {name} {id}: {e}");
            tally.invalid += 1;
            return;
        }
        match self.bounded(self.remote.delete_entity(T::KIND, id)).await {
            Ok(()) => {
                if let Err(e) = self.store.lock().await.remove_entity::<T>(id) {
                    warn!("Remote delete succeeded but failed to remove local {name} {id}: {e}");
                    tally.failed += 1;
                } else {
                    tally.synced += 1;
                }
            }
            Err(e) => {
                warn!("Failed to delete {name} {id}: {e}");
                self.count_unsent(tally, &e);
            }
        }
    }

    /// Before the first push of a new row: note in the store that the server
    /// may have it from now on. Returns whether to send it; without the note
    /// a lost answer could leave the row on the server for good.
    async fn record_first_push<T: StoredEntity>(&self, tally: &mut PushTally, entity: &T) -> bool {
        let (name, id) = (T::KIND.as_store_name(), entity.id());
        match self.store.lock().await.mark_sent::<T>(id) {
            Ok(true) => true,
            Ok(false) => {
                debug!("[sync] {name} {id} deleted before its first push; not sent");
                false
            }
            Err(e) => {
                warn!("Failed to record the push of {name} {id}; not sent: {e:#}");
                tally.failed += 1;
                false
            }
        }
    }

    async fn push_upsert<T: StoredEntity>(
        &self,
        tally: &mut PushTally,
        entity: &T,
        body: UpsertPayload,
    ) {
        let kind = T::KIND;
        let (name, id) = (kind.as_store_name(), entity.id());
        debug!("[sync] Upserting {name} {id}");
        match self
            .bounded(self.remote.upsert_entity(kind, id, body))
            .await
        {
            Ok(response) => match self.settle_upsert(entity, response).await {
                Ok(()) => tally.synced += 1,
                Err(e) => {
                    warn!("Upserted {name} {id}, but failed to record it locally: {e:#}");
                    tally.failed += 1;
                }
            },
            // A refused plan or tag write (a member deleted meanwhile, a
            // duplicate name) would be refused again: set it aside and let
            // the re-pull restore the server's copy. Other kinds stay
            // dirty.
            Err(e)
                if matches!(kind, EntityKind::Plans | EntityKind::Tags)
                    && is_rejected_request(&e) =>
            {
                warn!("Server refused {name} {id}: {e}");
                match self.set_aside_refused(entity, &e).await {
                    Ok(RefusedOutcome::SetAside) => {
                        tally.rejected += 1;
                        if kind == EntityKind::Tags {
                            tally.rejected_tags += 1;
                        }
                    }
                    Ok(RefusedOutcome::Missing) => {}
                    Ok(RefusedOutcome::Kept) => tally.refused += 1,
                    Err(e) => {
                        warn!("Failed to set refused {name} {id} aside; kept: {e:#}");
                        tally.refused += 1;
                    }
                }
            }
            Err(e) => {
                warn!("Failed to upsert {name} {id}: {e}");
                self.count_unsent(tally, &e);
            }
        }
    }

    /// Record a write the server took: its stored copy (the rank may have
    /// been repaired: incoming loses) replaces what was pushed.
    async fn settle_upsert<T: StoredEntity>(
        &self,
        pushed: &T,
        response: Option<serde_json::Value>,
    ) -> Result<()> {
        let (name, id) = (T::KIND.as_store_name(), pushed.id());
        let server = response
            .filter(|_| adopts_push_response(T::KIND))
            .and_then(|value| Self::parse_pushed::<T>(name, id, value));
        let store = self.store.lock().await;
        let outcome = match server {
            Some(server) => store.adopt_pushed(pushed, server),
            None => store.mark_pushed_synced(pushed),
        }?;
        match outcome {
            AdoptOutcome::Adopted => Ok(()),
            AdoptOutcome::EditedSince => {
                debug!("[sync] {name} {id} changed during its push; stays dirty");
                Ok(())
            }
            AdoptOutcome::Missing => {
                debug!("[sync] {name} {id} deleted during its push; delete queued");
                store.tombstone_pushed(pushed.clone())
            }
        }
    }

    /// Count a write the server didn't take: refused for good, or worth
    /// another try.
    fn count_unsent(&self, tally: &mut PushTally, err: &anyhow::Error) {
        self.note_if_account_refusal(err);
        tally.stalled |= err.is::<Stalled>();
        if is_rejected_request(err) {
            tally.refused += 1;
        } else {
            tally.failed += 1;
        }
    }

    /// Set a refused row aside and queue the words for the user: a tag's
    /// refusal is shown with the server's message, anything else is counted.
    async fn set_aside_refused<T: StoredEntity>(
        &self,
        pushed: &T,
        err: &anyhow::Error,
    ) -> Result<RefusedOutcome> {
        let message = refusal_message(err);
        let store = self.store.lock().await;
        let outcome = store.set_aside_refused(pushed, &message)?;
        if outcome == RefusedOutcome::SetAside {
            if T::KIND == EntityKind::Tags {
                store.note_refused_tag(message);
            } else {
                store.note_set_aside(1);
            }
        }
        Ok(outcome)
    }

    /// A write the 402 gate refused: record the standing it reports.
    fn note_if_account_refusal(&self, err: &anyhow::Error) {
        if let Some(standing) = crate::api::account_refusal(err, false) {
            warn!("[sync] Server refused the write: account {standing:?}; push stopped");
            self.note_account_refusal(standing);
        }
    }

    /// The server's copy of a pushed row, when the response is that row.
    fn parse_pushed<T: for<'de> serde::Deserialize<'de> + HasId>(
        name: &str,
        id: &str,
        value: serde_json::Value,
    ) -> Option<T> {
        match serde_json::from_value::<T>(value) {
            Ok(server) if server.id() == id => Some(server),
            Ok(_) => {
                debug!("[sync] Push response for {name} {id} names another row; not adopted");
                None
            }
            Err(e) => {
                debug!("[sync] Push response for {name} {id} not adoptable: {e}");
                None
            }
        }
    }
}
