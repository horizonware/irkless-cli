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
use super::queue::{MAX_OUTAGES, Outage, Queued, Stalled};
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
    /// New tags that gave way to the server's of the same name.
    pub(super) gave_way: usize,
    /// Rows that need another row on the server first: their turn comes in a
    /// later pass.
    pub(super) waiting: usize,
    /// Rows left for the next pass, which comes at once, because the pass was
    /// asked to stop.
    pub(super) put_off: usize,
    /// The refused and invalid rows, for the user: name and reason.
    pub(super) stuck: Vec<String>,
    /// Requests that met an outage.
    pub(super) outages: usize,
    /// One of them was about the current kind: the rest of it is not sent.
    pub(super) kind_over: bool,
    /// Nothing more is sent in this pass.
    pub(super) ended: bool,
}

/// A running pass, handed from kind to kind.
struct PassRun<'a> {
    gate: &'a PushPass,
    /// No request starts after it.
    deadline: tokio::time::Instant,
    /// New rows that can't land as they are: nothing waits for them.
    stuck: HashSet<String>,
    /// The last row a request was made for: kind, id and write.
    last: Option<(EntityKind, String, u64)>,
    /// It was asked to stop, and did.
    stopped: bool,
    tally: &'a mut PushTally,
}

/// How long a pass may go on starting requests: what is left goes in the
/// next one, after a pull.
pub(super) const PASS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

/// Longest a pass lets a waiting undo go first.
const MAX_HOLD: std::time::Duration = std::time::Duration::from_secs(2);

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
    /// Take note of an outage, as far as it concerns the pass.
    pub(super) const fn outage(&mut self, outage: Outage) {
        self.outages += 1;
        self.kind_over = true;
        self.ended |= matches!(outage, Outage::SignedOut) || self.outages >= MAX_OUTAGES;
    }

    /// Rows this pass left unsynced, whatever the reason.
    pub(super) const fn unsynced(&self) -> usize {
        self.failed + self.refused + self.invalid + self.waiting + self.put_off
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
    /// Push locally modified entities to the API, by the rule in
    /// [`super::queue`].
    pub(super) async fn push_changes(
        &self,
        event_tx: &mpsc::Sender<SyncEvent>,
    ) -> Result<PushTally> {
        // Undo / redo wait for this pass, whatever started it. Raised before
        // the first row is read, lowered however the pass ends.
        let Some(pass) = self.begin_pass().await else {
            // Left to the next cycle; till then every row counts as waiting.
            let tally = PushTally {
                failed: self.count_unpushed().await,
                ..PushTally::default()
            };
            self.report_push(event_tx, &tally);
            return Ok(tally);
        };
        let mut tally = self.run_pass(&pass, event_tx).await;
        if tally.gave_way > 0 {
            super::notify_reload(event_tx).await;
            // Tasks whose turn came before the tag's: nothing holds them now.
            // Refused and invalid rows are still unsent, so the second pass
            // counts and names them again; the first one's count is dropped.
            if tally.waiting > 0 && !tally.ended && tally.outages == 0 && tally.put_off == 0 {
                let first = tally;
                tally = self.run_pass(&pass, event_tx).await;
                tally.synced += first.synced;
                tally.rejected += first.rejected;
                tally.rejected_tags += first.rejected_tags;
            }
        }
        drop(pass);
        // First: a push that failed because of it needs no words of its own.
        self.report_session(event_tx);
        self.report_push(event_tx, &tally);
        Ok(tally)
    }

    /// Raise the gate, once whoever waits for it has had their turn. `None`:
    /// other processes couldn't see it (`PushGate::begin`), or the data can't
    /// be had.
    async fn begin_pass(&self) -> Option<PushPass> {
        let latest = tokio::time::Instant::now() + MAX_HOLD;
        loop {
            {
                let store = self.store().await;
                let is_late = tokio::time::Instant::now() >= latest;
                let gate = store.push_gate();
                // Another process looks at the gate under the data lock.
                if let Ok(_held) = store.hold()
                    && (is_late || !gate.is_asked())
                    && let Some(pass) = gate.begin()
                {
                    return Some(pass);
                }
                if is_late {
                    warn!("[sync] Push put off: another process has its lock, or the data");
                    return None;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    /// `work`, given up (`None`) when quitting waits for the resync it is part
    /// of: new tasks do, for their place in the order.
    pub(super) async fn unless_asked<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let gate = self.store.lock().await.push_gate().clone();
        let mut work = std::pin::pin!(work);
        loop {
            let step = std::time::Duration::from_millis(200);
            if let Ok(done) = tokio::time::timeout(step, &mut work).await {
                return Some(done);
            }
            if gate.is_asked_here() && !self.remote.is_refreshing() {
                return None;
            }
        }
    }

    async fn run_pass(&self, pass: &PushPass, event_tx: &mpsc::Sender<SyncEvent>) -> PushTally {
        if !self.store_is_ours().await {
            return PushTally {
                failed: 1,
                ..PushTally::default()
            };
        }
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
        let run = &mut PassRun {
            gate: pass,
            deadline: tokio::time::Instant::now() + self.pass_timeout,
            stuck: HashSet::new(),
            last: None,
            stopped: false,
            tally: &mut tally,
        };
        let kinds = self.late_rows().begin_pass();
        for kind in kinds {
            run.tally.kind_over = false;
            match kind {
                EntityKind::Areas => {
                    self.push_typed_entities::<Area>(run, area_to_api_json, validate_area)
                        .await;
                }
                EntityKind::Projects => {
                    self.push_typed_entities::<Project>(run, project_to_api_json, validate_project)
                        .await;
                }
                EntityKind::Tags => {
                    self.push_typed_entities::<Tag>(run, tag_to_api_json, validate_tag)
                        .await;
                }
                EntityKind::Tasks => {
                    self.push_typed_entities::<Task>(run, task_to_api_json, validate_task)
                        .await;
                }
                EntityKind::Collections => {
                    self.push_typed_entities::<Collection>(
                        run,
                        collection_to_api_json,
                        validate_collection,
                    )
                    .await;
                }
                // Only to a server that has them (D1). A plan PUT revives a
                // server tombstone, so plans deleted elsewhere since the last
                // pull are dropped first rather than pushed back to life.
                EntityKind::Plans if self.plans_enabled => {
                    if !run.tally.ended {
                        self.drop_remotely_deleted_plans(run.tally, event_tx).await;
                    }
                    self.push_typed_entities::<Plan>(run, plan_to_api_json, validate_plan)
                        .await;
                }
                EntityKind::Plans => {}
            }
        }
        tally
    }

    /// Tell the TUI how the pass went: whenever it did something, something
    /// is still unsynced, or that is no longer so. Never waits for room in
    /// the channel; what couldn't be told is told after the next pass.
    fn report_push(&self, event_tx: &mpsc::Sender<SyncEvent>, tally: &PushTally) {
        if tally.put_off > 0 {
            debug!("[sync] Push stopped on request, {} to go", tally.put_off);
            self.push_trouble.store(true, Ordering::Relaxed);
            return;
        }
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
    /// and quitting wait for the pass. A sign-in renewal is never cut off.
    pub(super) async fn bounded<R>(&self, request: impl Future<Output = Result<R>>) -> Result<R> {
        let deadline = tokio::time::Instant::now() + self.request_timeout;
        super::until(deadline, self.remote.as_ref(), request)
            .await
            .unwrap_or_else(|| Err(Stalled.into()))
    }

    /// Push entities of a given type using a curated body builder function.
    /// The `to_api_json` closure produces the API body (id excluded).
    async fn push_typed_entities<T>(
        &self,
        run: &mut PassRun<'_>,
        to_api_json: fn(&T) -> UpsertPayload,
        validate: fn(&T) -> Result<()>,
    ) where
        T: StoredEntity + std::fmt::Debug,
    {
        let (dirty, mut unsent) = {
            let store = self.store().await;
            let read = store.get_needing_sync().and_then(|dirty| {
                // Every kind's: a late kind goes after the ones that name it.
                let new = if dirty.is_empty() {
                    HashSet::new()
                } else {
                    store.new_ids()?
                };
                Ok((dirty, new))
            });
            match read {
                Ok((dirty, new)) => {
                    let ids = dirty
                        .iter()
                        .map(|e: &WithSync<T>| e.entity.id().to_string());
                    run.gate.take(T::KIND, ids);
                    (dirty, new)
                }
                Err(e) => {
                    error!(
                        "Failed to get {} needing sync: {e}",
                        T::KIND.as_store_name()
                    );
                    run.tally.failed += 1;
                    return;
                }
            }
        };
        unsent.retain(|id| !run.stuck.contains(id));
        let queue = self.late_rows().queue(dirty, &unsent, to_api_json);
        unsent.extend(queue.awaited.iter().cloned());
        let tally = &mut *run.tally;
        tally.failed += queue.sitting_out;
        for Queued { row: entry, needs } in &queue.send {
            tally.ended |= tokio::time::Instant::now() >= run.deadline;
            if !tally.ended
                && run.gate.is_asked()
                && let Some(last) = run.last.take()
            {
                self.late_rows().note_turn(last);
                run.stopped = true;
                tally.ended = true;
            }
            if run.stopped {
                tally.put_off += 1;
                continue;
            }
            // Keep the rest dirty and stop calling the server.
            if tally.ended || tally.kind_over || self.push_refused_by_account() {
                tally.failed += 1;
                continue;
            }
            if needs.iter().any(|id| unsent.contains(id)) {
                tally.waiting += 1;
                continue;
            }
            let gone = |t: &PushTally| t.refused + t.invalid + t.rejected + t.gave_way;
            let (done, given_up) = (tally.synced, gone(tally));
            let this = || {
                let id = entry.entity.id().to_string();
                Some((T::KIND, id, entry.sync.write_seq))
            };
            match &entry.sync.sync_state {
                SyncState::Deleted => {
                    run.last = this();
                    self.push_delete(tally, entry).await;
                }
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
                    } else if !entry.sync.is_local_only()
                        || self.record_first_push(tally, &entry.entity).await
                    {
                        run.last = this();
                        self.push_upsert(tally, entry, to_api_json(&entry.entity))
                            .await;
                    }
                }
                SyncState::Synced => {}
            }
            let id = entry.entity.id();
            if gone(tally) > given_up {
                unsent.remove(id);
                run.stuck.insert(id.to_string());
            } else if tally.synced > done {
                unsent.remove(id);
            }
        }
    }

    pub(super) fn late_rows(&self) -> std::sync::MutexGuard<'_, super::queue::LateRows> {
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
                if let Err(e) = self.store().await.remove_entity::<T>(id) {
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
        match self.store().await.mark_sent::<T>(id) {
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
        if answer.as_ref().err().and_then(Outage::of).is_none() {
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
                if kind == EntityKind::Tags && self.takes_servers_tag(row).await {
                    tally.gave_way += 1;
                    return;
                }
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
        let store = self.store().await;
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
    /// another try (the rule is in [`super::queue`]).
    fn count_unsent<T: StoredEntity>(
        &self,
        tally: &mut PushTally,
        row: &WithSync<T>,
        err: &anyhow::Error,
    ) {
        self.note_if_account_refusal(err);
        self.note_session_error(err);
        let outage = Outage::of(err);
        if let Some(outage) = outage {
            tally.outage(outage);
            self.late_rows().note(row, outage);
        }
        if crate::api::account_refusal(err, false).is_none() {
            self.late_rows().count(row, outage);
        }
        if is_rejected_request(err) {
            tally.refuse(row, &refusal_message(err));
        } else {
            tally.failed += 1;
        }
    }

    /// Whether a new tag was refused because another device made one of that
    /// name since the last pull: the tasks here then take that one, and go
    /// with it at once (`push_changes`). Not while quitting, when time is
    /// short.
    async fn takes_servers_tag<T: StoredEntity>(&self, row: &WithSync<T>) -> bool {
        if row.sync.sync_state != SyncState::New || self.quitting.load(Ordering::Relaxed) {
            return false;
        }
        let taken = match self.bounded(self.remote.fetch_full_snapshot()).await {
            Ok(snapshot) => {
                let store = self.store().await;
                store.took_servers_tag(row.entity.id(), snapshot.tags)
            }
            Err(e) => Err(e),
        };
        taken.unwrap_or_else(|e| {
            warn!("Failed to look for the server's tag of that name: {e:#}");
            false
        })
    }

    /// Set a refused row aside and queue the words for the user: a tag's
    /// refusal is shown with the server's message, anything else is counted.
    async fn set_aside_refused<T: StoredEntity>(
        &self,
        row: &WithSync<T>,
        message: String,
    ) -> Result<RefusedOutcome> {
        let store = self.store().await;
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
