//! Pushing local changes: each dirty row goes up as an upsert or delete in
//! write order; the server's stored copy is adopted back where it is the
//! source of truth (canonical ranks, server ids), refusals are reported.

use anyhow::Result;
use log::{debug, error, info, warn};
use std::collections::HashSet;
use std::sync::atomic::Ordering;
use tokio::sync::mpsc;

use super::payload::{
    UpsertPayload, area_to_api_json, collection_to_api_json, plan_to_api_json, project_to_api_json,
    tag_to_api_json, task_to_api_json,
};
use super::queue::{PassEnd, Stalled};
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
#[derive(Debug, Clone, Default, PartialEq, Eq)]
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
    /// Rows whose requests keep going unanswered, and the rows that need them
    /// on the server first: their turn comes in a later pass.
    pub(super) waiting: usize,
    /// The refused and invalid rows, for the user: name and reason.
    pub(super) stuck: Vec<String>,
    /// A request met an outage (no answer, 429, 503): the rest was not sent.
    pub(super) ended: bool,
}

/// How long one request of a push pass may take.
pub(super) const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// A row only the user can fix: its title or name, and why it is stuck.
fn stuck_row<T: StoredEntity>(row: &WithSync<T>, why: &str) -> String {
    let fields = serde_json::to_value(&row.entity).unwrap_or_default();
    let name = ["title", "name"]
        .iter()
        .find_map(|key| fields.get(key)?.as_str())
        .unwrap_or_default();
    let short: String = name.chars().take(MAX_NAME).collect();
    let cut = if short.len() < name.len() { "…" } else { "" };
    format!("“{short}{cut}”: {}", why.trim_end_matches('.'))
}

/// Longest name shown for a stuck row.
const MAX_NAME: usize = 40;

impl PushTally {
    /// Rows this pass left unsynced, whatever the reason.
    const fn unsynced(&self) -> usize {
        self.failed + self.refused + self.invalid + self.waiting
    }

    /// The server won't take this row as it is.
    fn refuse<T: StoredEntity>(&mut self, row: &WithSync<T>, why: &str) {
        self.refused += 1;
        self.stuck.push(stuck_row(row, why));
    }

    /// The row breaks a rule the server has: never sent.
    fn invalidate<T: StoredEntity>(&mut self, row: &WithSync<T>, why: &anyhow::Error) {
        self.invalid += 1;
        self.stuck.push(stuck_row(row, &why.to_string()));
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
        // First: a push that failed because of it needs no words of its own.
        self.report_session(event_tx);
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
        // New rows that don't go in this pass; what names them waits too.
        let mut held = HashSet::new();
        let held = &mut held;

        // Push areas
        self.push_typed_entities::<Area>(pass, held, &mut tally, area_to_api_json, validate_area)
            .await;

        // Push projects
        self.push_typed_entities::<Project>(
            pass,
            held,
            &mut tally,
            project_to_api_json,
            validate_project,
        )
        .await;

        // Push tags
        self.push_typed_entities::<Tag>(pass, held, &mut tally, tag_to_api_json, validate_tag)
            .await;

        // Push tasks
        self.push_typed_entities::<Task>(pass, held, &mut tally, task_to_api_json, validate_task)
            .await;

        // Push collections
        self.push_typed_entities::<Collection>(
            pass,
            held,
            &mut tally,
            collection_to_api_json,
            validate_collection,
        )
        .await;

        // Push plans — only to a server that has them (D1). A plan PUT revives
        // a server tombstone, so plans deleted elsewhere since the last pull
        // are dropped first rather than pushed back to life.
        if self.plans_enabled {
            tally.ended |= self.drop_remotely_deleted_plans(event_tx).await;
            self.push_typed_entities::<Plan>(
                pass,
                held,
                &mut tally,
                plan_to_api_json,
                validate_plan,
            )
            .await;
        }
        tally
    }

    /// Tell the TUI how the pass went: whenever it did something, something
    /// is still unsynced, or that is no longer so. Never waits for room in
    /// the channel; what couldn't be told is told after the next pass.
    fn report_push(&self, event_tx: &mpsc::Sender<SyncEvent>, tally: &PushTally) {
        let (synced, unsynced) = (tally.synced, tally.unsynced());
        if unsynced > 0 {
            warn!("Push complete: {synced} synced, {unsynced} not");
        } else if synced > 0 {
            info!("Push complete: {synced} synced");
        }
        let quiet = synced + unsynced + tally.rejected == 0;
        if quiet && !self.push_trouble.load(Ordering::Relaxed) {
            return;
        }
        let event = SyncEvent::PushComplete {
            synced,
            failed: tally.failed + tally.waiting,
            refused: tally.stuck.clone(),
        };
        match event_tx.try_send(event) {
            Ok(()) => self.push_trouble.store(unsynced > 0, Ordering::Relaxed),
            Err(e) => {
                debug!("[sync] PushComplete not delivered: {e}");
                self.push_trouble.store(true, Ordering::Relaxed);
            }
        }
    }

    /// Await one request of a push pass, but not for ever: undo, later edits
    /// and quitting wait for the pass.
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
        held: &mut HashSet<String>,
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
        let queue = self.late_rows().queue(dirty, held, to_api_json);
        tally.waiting += queue.waiting;
        tally.failed += queue.failed;
        for entry in &queue.send {
            // A 402 or an outage earlier in this pass: every write would meet
            // it. Keep the rest dirty and stop calling the server.
            if tally.ended || self.push_refused_by_account() {
                tally.failed += 1;
                continue;
            }
            match &entry.sync.sync_state {
                SyncState::Deleted => self.push_delete(tally, entry).await,
                SyncState::New | SyncState::Updated if entry.sync.deleted_on_server => {
                    debug!(
                        "[sync] {} {} was deleted on the server; not sent",
                        T::KIND.as_store_name(),
                        entry.entity.id()
                    );
                    tally.refuse(
                        entry,
                        "it was deleted on another device, so only deleting it here helps",
                    );
                }
                SyncState::New | SyncState::Updated => {
                    if let Err(e) = validate(&entry.entity) {
                        warn!(
                            "Skipping invalid local {} {}: {e}",
                            T::KIND.as_store_name(),
                            entry.entity.id()
                        );
                        tally.invalidate(entry, &e);
                        continue;
                    }
                    if entry.sync.is_local_only()
                        && !self.record_first_push(tally, &entry.entity).await
                    {
                        continue;
                    }
                    self.push_upsert(tally, entry, to_api_json(&entry.entity))
                        .await;
                }
                SyncState::Synced => {}
            }
        }
    }

    fn late_rows(&self) -> std::sync::MutexGuard<'_, super::queue::LateRows> {
        // Only the order of a pass depends on it: any state will do.
        self.late_rows.lock().unwrap_or_else(|e| {
            warn!("late rows lock poisoned: {e}");
            e.into_inner()
        })
    }

    async fn push_delete<T: StoredEntity>(&self, tally: &mut PushTally, row: &WithSync<T>) {
        let entity = &row.entity;
        let (name, id) = (T::KIND.as_store_name(), entity.id());
        if let Err(e) = validate_entity_id(name, id) {
            warn!("Skipping invalid local delete for {name} {id}: {e}");
            tally.invalidate(row, &e);
            return;
        }
        match self.bounded(self.remote.delete_entity(T::KIND, id)).await {
            Ok(()) => {
                self.late_rows().clear(row);
                if let Err(e) = self.store.lock().await.remove_entity::<T>(id) {
                    warn!("Remote delete succeeded but failed to remove local {name} {id}: {e}");
                    tally.failed += 1;
                } else {
                    tally.synced += 1;
                }
            }
            Err(e) => {
                warn!("Failed to delete {name} {id}: {e}");
                self.count_unsent(tally, row, &e);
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
        row: &WithSync<T>,
        body: UpsertPayload,
    ) {
        let entity = &row.entity;
        let kind = T::KIND;
        let (name, id) = (kind.as_store_name(), entity.id());
        debug!("[sync] Upserting {name} {id}");
        let answer = self
            .bounded(self.remote.upsert_entity(kind, id, body))
            .await;
        if answer.as_ref().err().and_then(PassEnd::of).is_none() {
            self.late_rows().clear(row);
        }
        match answer {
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
                let why = refusal_message(&e);
                match self.set_aside_refused(row, why.clone()).await {
                    Ok(RefusedOutcome::SetAside) => {
                        tally.rejected += 1;
                        if kind == EntityKind::Tags {
                            tally.rejected_tags += 1;
                        }
                    }
                    Ok(RefusedOutcome::Missing) => {}
                    Ok(RefusedOutcome::Kept) => tally.refuse(row, &why),
                    Err(e) => {
                        warn!("Failed to set refused {name} {id} aside; kept: {e:#}");
                        tally.refuse(row, &why);
                    }
                }
            }
            Err(e) => {
                warn!("Failed to upsert {name} {id}: {e}");
                self.count_unsent(tally, row, &e);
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
    /// another try. An outage ends the pass: the rows it didn't reach stay
    /// dirty, and this one goes behind them next time.
    fn count_unsent<T: StoredEntity>(
        &self,
        tally: &mut PushTally,
        row: &WithSync<T>,
        err: &anyhow::Error,
    ) {
        self.note_if_account_refusal(err);
        self.note_session_error(err);
        let end = PassEnd::of(err);
        tally.ended |= end.is_some();
        if is_rejected_request(err) {
            tally.refuse(row, &refusal_message(err));
        } else if end.is_some_and(|end| self.late_rows().note(row, end)) {
            tally.waiting += 1;
        } else {
            tally.failed += 1;
        }
    }

    /// Set a refused row aside and queue the words for the user: a tag's
    /// refusal is shown with the server's message, anything else is counted.
    async fn set_aside_refused<T: StoredEntity>(
        &self,
        row: &WithSync<T>,
        message: String,
    ) -> Result<RefusedOutcome> {
        let store = self.store.lock().await;
        let outcome = store.set_aside_refused(&row.entity, &message)?;
        if outcome == RefusedOutcome::SetAside {
            if T::KIND == EntityKind::Tags {
                store.note_refused_tag(message);
                // Before this pass gets to the tasks. A tag the server has,
                // or may have, comes back with the re-pull instead.
                if row.sync.is_local_only()
                    && let Err(e) = store.strip_refused_tag(row.entity.id())
                {
                    warn!("Failed to take the refused tag off its tasks: {e:#}");
                }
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
