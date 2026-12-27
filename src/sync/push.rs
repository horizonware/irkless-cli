//! Pushing local changes: each dirty row goes up as an upsert or delete in
//! write order; the server's stored copy is adopted back where it is the
//! source of truth (canonical ranks, server ids), refusals are reported.

use anyhow::Result;
use log::{debug, error, info, warn};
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
use crate::store::{AdoptOutcome, RefusedOutcome, StoredEntity};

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
    /// Rows the server did not take (network / HTTP / store errors).
    pub(super) failed: usize,
    /// Local rows that fail validation and can never be pushed.
    pub(super) invalid: usize,
    /// Plan and tag writes the server refused (400 / 422): set aside, never
    /// retried; the caller re-pulls the server's copies (`cli-plans` D3).
    pub(super) rejected: usize,
    /// Of `rejected`, the tag writes (`cli-tag-management`): the caller
    /// re-pulls the server's tags and shows the refusal.
    pub(super) rejected_tags: usize,
}

impl PushTally {
    fn add(&mut self, other: Self) {
        self.synced += other.synced;
        self.failed += other.failed;
        self.invalid += other.invalid;
        self.rejected += other.rejected;
        self.rejected_tags += other.rejected_tags;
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
        // A lapsed account's writes answer 402: send nothing, keep every row
        // (counted as failed so a resync never snapshots over them).
        if !self.account.allows_writes() {
            let held = self.count_unpushed().await;
            debug!(
                "[sync] Account {:?}: push held, {held} row(s) kept",
                self.account
            );
            return Ok(PushTally {
                failed: held,
                ..PushTally::default()
            });
        }
        let mut tally = PushTally::default();

        // Push areas
        tally.add(
            self.push_typed_entities::<Area>(area_to_api_json, validate_area)
                .await,
        );

        // Push projects
        tally.add(
            self.push_typed_entities::<Project>(project_to_api_json, validate_project)
                .await,
        );

        // Push tags
        tally.add(
            self.push_typed_entities::<Tag>(tag_to_api_json, validate_tag)
                .await,
        );

        // Push tasks
        tally.add(
            self.push_typed_entities::<Task>(task_to_api_json, validate_task)
                .await,
        );

        // Push collections
        tally.add(
            self.push_typed_entities::<Collection>(collection_to_api_json, validate_collection)
                .await,
        );

        // Push plans — only to a server that has them (D1). A plan PUT revives
        // a server tombstone, so plans deleted elsewhere since the last pull
        // are dropped first rather than pushed back to life.
        if self.plans_enabled {
            self.drop_remotely_deleted_plans(event_tx).await;
            tally.add(
                self.push_typed_entities::<Plan>(plan_to_api_json, validate_plan)
                    .await,
            );
        }

        let total_synced = tally.synced;
        let total_failed = tally.failed + tally.invalid;
        if total_failed > 0 {
            warn!("Push complete: {total_synced} synced, {total_failed} failed");
        } else if total_synced > 0 {
            info!("Push complete: {total_synced} synced, {total_failed} failed");
            let _ = event_tx
                .send(SyncEvent::PushComplete {
                    synced: total_synced,
                    failed: total_failed,
                })
                .await;
        }

        Ok(tally)
    }

    /// Push entities of a given type using a curated body builder function.
    /// The `to_api_json` closure produces the API body (id excluded).
    async fn push_typed_entities<T>(
        &self,
        to_api_json: fn(&T) -> UpsertPayload,
        validate: fn(&T) -> Result<()>,
    ) -> PushTally
    where
        T: StoredEntity + std::fmt::Debug,
    {
        let kind = T::KIND;
        let name = kind.as_store_name();
        let store = self.store.lock().await;
        let dirty: Vec<WithSync<T>> = match store.get_needing_sync() {
            Ok(d) => d,
            Err(e) => {
                error!("Failed to get {name} needing sync: {e}");
                return PushTally {
                    failed: 1,
                    ..PushTally::default()
                };
            }
        };
        drop(store);

        if dirty.is_empty() {
            return PushTally::default();
        }

        let mut synced = 0;
        let mut failed = 0;
        let mut invalid = 0;
        let mut rejected = 0;
        let mut rejected_tags = 0;

        for entry in &dirty {
            // A 402 earlier in this pass: every write would get one. Keep the
            // rest dirty and stop calling the server.
            if self.push_refused_by_account() {
                failed += 1;
                continue;
            }
            let id = entry.entity.id().to_string();
            match &entry.sync.sync_state {
                SyncState::Deleted => {
                    if let Err(e) = validate_entity_id(name, &id) {
                        warn!("Skipping invalid local delete for {name} {id}: {e}");
                        invalid += 1;
                        continue;
                    }
                    match self.remote.delete_entity(kind, &id).await {
                        Ok(()) => {
                            let store = self.store.lock().await;
                            if let Err(e) = store.remove_entity::<T>(&id) {
                                warn!(
                                    "Remote delete succeeded but failed to remove local {name} {id}: {e}"
                                );
                                failed += 1;
                                continue;
                            }
                            synced += 1;
                        }
                        Err(e) => {
                            warn!("Failed to delete {name} {id}: {e}");
                            self.note_if_account_refusal(&e);
                            failed += 1;
                        }
                    }
                }
                SyncState::New | SyncState::Updated => {
                    if let Err(e) = validate(&entry.entity) {
                        warn!("Skipping invalid local {name} {id}: {e}");
                        invalid += 1;
                        continue;
                    }
                    let body = to_api_json(&entry.entity);
                    debug!("[sync] Upserting {name} {id}");
                    match self.remote.upsert_entity(kind, &id, body).await {
                        Ok(response) => {
                            // The server's stored copy (its rank may have been
                            // repaired: incoming loses) replaces what we pushed.
                            let server = response
                                .filter(|_| adopts_push_response(kind))
                                .and_then(|value| Self::parse_pushed::<T>(name, &id, value));
                            let store = self.store.lock().await;
                            let outcome = match server {
                                Some(server) => store.adopt_pushed(&entry.entity, server),
                                None => store.mark_pushed_synced(&entry.entity),
                            };
                            match outcome {
                                Ok(AdoptOutcome::EditedSince) => {
                                    debug!(
                                        "[sync] {name} {id} changed during its push; stays dirty"
                                    );
                                    synced += 1;
                                }
                                Ok(AdoptOutcome::Missing) => {
                                    debug!(
                                        "[sync] {name} {id} deleted during its push; delete queued"
                                    );
                                    if let Err(e) = store.tombstone_pushed(entry.entity.clone()) {
                                        warn!("Failed to queue delete of {name} {id}: {e}");
                                        failed += 1;
                                        continue;
                                    }
                                    synced += 1;
                                }
                                Ok(_) => synced += 1,
                                Err(e) => {
                                    warn!(
                                        "Remote upsert succeeded but failed to mark local {name} {id} synced: {e}"
                                    );
                                    failed += 1;
                                }
                            }
                        }
                        // A refused plan or tag write (a member deleted
                        // meanwhile, a duplicate name) would be refused
                        // again: set it aside and let the re-pull restore
                        // the server's copy (D3). Other kinds stay dirty.
                        Err(e)
                            if matches!(kind, EntityKind::Plans | EntityKind::Tags)
                                && is_rejected_request(&e) =>
                        {
                            warn!("Server refused {name} {id}: {e}");
                            match self.set_aside_refused(&entry.entity, &e).await {
                                Ok(RefusedOutcome::SetAside) => {
                                    rejected += 1;
                                    if kind == EntityKind::Tags {
                                        rejected_tags += 1;
                                    }
                                }
                                Ok(RefusedOutcome::Missing) => {}
                                Ok(RefusedOutcome::Kept) => failed += 1,
                                Err(e) => {
                                    warn!("Failed to set refused {name} {id} aside; kept: {e:#}");
                                    failed += 1;
                                }
                            }
                        }
                        Err(e) => {
                            warn!("Failed to upsert {name} {id}: {e}");
                            self.note_if_account_refusal(&e);
                            failed += 1;
                        }
                    }
                }
                SyncState::Synced => {}
            }
        }

        PushTally {
            synced,
            failed,
            invalid,
            rejected,
            rejected_tags,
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
            match self.tag_refusals.lock() {
                Ok(mut refusals) if T::KIND == EntityKind::Tags => refusals.push(message),
                _ => store.note_set_aside(1),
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
