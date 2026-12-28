//! Local JSON file store for offline-first data persistence.
//!
//! Manages a profile's `data/{env}/` with one JSON file per entity type.
//! Each entity is wrapped with `_sync` metadata tracking sync state.
//!
//! Other irkless processes may use the same files. Every step that reads and
//! writes them holds the data lock ([`crate::file_lock`]) from the first read
//! to the last write, so it works on what is there now and changes nothing
//! else. A caller whose step takes several calls holds it over all of them
//! ([`Store::hold`]).

use anyhow::{Context, Result};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::core::entity::EntityKind;
use crate::core::workspace::{WorkspaceData, WorkspaceKinds};
use crate::file_lock::{FileLock, Held};
use crate::fs_security::ensure_private_dir;
use crate::models::{Area, Collection, Plan, Project, Tag, Task};
use crate::query::trash;

pub(crate) use crate::core::entity::HasId;
pub(crate) use crate::core::sync_metadata::{PersistentSyncState, SyncState, WithSync};
pub(crate) use owner::{OtherOwner, OwnerGuard};
pub(crate) use push_gate::{PushGate, PushPass};

pub(crate) mod accounts;
mod batch;
#[cfg(test)]
mod batch_tests;
mod elsewhere;
mod owner;
#[cfg(test)]
mod processes_tests;
mod push_gate;
mod set_aside;
mod tag_copies;
mod trash_sweep;
mod whose;

// ---------------------------------------------------------------------------
// Store — manages the on-disk JSON files
// ---------------------------------------------------------------------------

/// An entity the store keeps in its own JSON file. The file comes from the
/// type, so no caller can pair a type with another kind's file. Implemented
/// by `batch::batched!`, next to the batch slots.
pub(crate) trait StoredEntity:
    HasId + Clone + Serialize + DeserializeOwned + 'static
{
    const KIND: EntityKind;
}

/// What [`Store::adopt_pushed`] did with a push response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AdoptOutcome {
    /// The server copy replaced the pushed row (now synced).
    Adopted,
    /// The row was edited or deleted locally after the push: kept, still
    /// dirty.
    EditedSince,
    /// The row is no longer in the store.
    Missing,
}

/// What [`Store::set_aside_refused`] did with a write the server refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefusedOutcome {
    /// Copied to the set-aside file and removed from the store.
    SetAside,
    /// Still in the store and still dirty: it changed since the push, or the
    /// set-aside file is full or can't be used.
    Kept,
    /// The row was already gone from the store.
    Missing,
}

pub(crate) struct Store {
    data_dir: PathBuf,
    files: FileLock,
    versions: elsewhere::Versions,
    /// Trash retention window applied by the age-concealment sweep on every
    /// workspace load. Resolved server header → config → 30 by the caller.
    trash_retention_days: u32,
    /// What the user has yet to be told about changes that were set aside.
    notices: Mutex<set_aside::Notices>,
    /// Up while a push pass runs.
    push_gate: PushGate,
    /// The tasks a pull linked to a tag deleted here, by tag, kept for an
    /// undo once the delete reached the server and the tag's row is gone.
    unlinked: Mutex<HashMap<String, Vec<String>>>,
    /// Whose data this is; asked before every read and write.
    guard: OwnerGuard,
}

impl Store {
    /// Create a store rooted at an explicit profile data directory.
    pub(crate) fn new_at(data_dir: PathBuf) -> Result<Self> {
        let files = FileLock::of_data(&data_dir);
        // Not while another process moves the directory.
        let _held = files.hold()?;
        ensure_private_dir(&data_dir)
            .with_context(|| format!("Failed to create data dir: {}", data_dir.display()))?;
        sweep_temps(&data_dir);
        Ok(Self {
            notices: Mutex::new(set_aside::Notices::left_over(&data_dir)),
            guard: OwnerGuard::open(&data_dir),
            files: files.clone(),
            versions: elsewhere::Versions::default(),
            data_dir,
            trash_retention_days: trash::DEFAULT_RETENTION_DAYS,
            push_gate: PushGate::default(),
            unlinked: Mutex::default(),
        })
    }

    /// Make several calls one step for other processes. Not to be kept across
    /// an `await`.
    pub(crate) fn hold(&self) -> Result<Held> {
        self.files.hold()
    }

    /// Whether [`Self::hold`] won't have to wait (it may still fail).
    pub(crate) fn is_ready(&self) -> bool {
        self.files.is_ready()
    }

    /// Tells whether the data here still belongs to the same account.
    pub(crate) const fn guard(&self) -> &OwnerGuard {
        &self.guard
    }

    /// See [`OwnerGuard::expect`].
    pub(crate) fn expect_owner(&self, email: String) {
        self.guard.expect(email);
    }

    /// An error unless the data here is this account's.
    pub(crate) fn require_owner(&self, id: &str) -> Result<()> {
        self.guard.check()?;
        if self.guard.owner() == Some(id) {
            return Ok(());
        }
        Err(OtherOwner.into())
    }

    /// Public accessor for the data directory path.
    pub(crate) fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// The retention window the age sweep currently applies.
    pub(crate) const fn trash_retention_days(&self) -> u32 {
        self.trash_retention_days
    }

    pub(crate) const fn set_trash_retention_days(&mut self, days: u32) {
        self.trash_retention_days = days;
    }

    /// The gate undo / redo check before replaying over a running push.
    pub(crate) const fn push_gate(&self) -> &PushGate {
        &self.push_gate
    }

    /// Resolve the retention window from the persisted sync state (server
    /// header, when it has been seen) falling back to `config_days`.
    pub(crate) fn resolve_trash_retention_days(&mut self, config_days: u32) -> Result<u32> {
        let _held = self.hold()?;
        let state = self.load_sync_state()?;
        self.trash_retention_days =
            trash::resolve_retention_days(state.trash_retention_days, Some(config_days));
        Ok(self.trash_retention_days)
    }

    // -- File paths ---------------------------------------------------------

    fn entity_path(&self, kind: EntityKind) -> PathBuf {
        self.data_dir.join(format!("{}.json", kind.as_store_name()))
    }

    // -- Generic load/save --------------------------------------------------

    /// Load `T`'s file. Returns an empty vec if the file doesn't exist.
    fn load<T: StoredEntity>(&self) -> Result<Vec<WithSync<T>>> {
        let _held = self.hold()?;
        self.guard.check()?;
        self.note_version(T::KIND, false);
        let path = self.entity_path(T::KIND);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let data = fs::read_to_string(&path)
            .with_context(|| format!("Failed to read {}", path.display()))?;
        let entities: Vec<WithSync<T>> = serde_json::from_str(&data)
            .with_context(|| format!("Failed to parse {}", path.display()))?;
        Ok(entities)
    }

    /// Save `T`'s file using atomic write (write .tmp, rename).
    fn save<T: StoredEntity>(&self, entities: &[WithSync<T>]) -> Result<()> {
        let _held = self.hold()?;
        self.guard.check()?;
        let written = atomic_write(&self.entity_path(T::KIND), entities);
        self.note_version(T::KIND, true);
        written
    }

    /// Load the workspace, trashed rows included. Runs the age-concealment
    /// sweep first, so a trashed row older than the retention window is gone
    /// from disk before any caller can see it.
    pub(crate) fn load_workspace(&self) -> Result<WorkspaceData> {
        self.load_workspace_kinds(WorkspaceKinds::ALL)
    }

    /// `load_workspace` limited to `kinds`; the other kinds come back empty
    /// and their files are not read. Tasks and projects are swept and loaded
    /// in one parse.
    pub(crate) fn load_workspace_kinds(&self, kinds: WorkspaceKinds) -> Result<WorkspaceData> {
        let _held = self.hold()?;
        let now = chrono::Utc::now();
        let mut ws = WorkspaceData::default();
        if kinds.tasks {
            ws.tasks = live(self.load_swept_tasks(now)?.0);
        }
        if kinds.projects {
            ws.projects = live(self.load_swept_projects(now)?.0);
        }
        if kinds.areas {
            ws.areas = self.to_entities::<Area>()?;
        }
        if kinds.tags {
            ws.tags = self.to_entities::<Tag>()?;
        }
        if kinds.plans {
            ws.plans = self.to_entities::<Plan>()?;
        }
        Ok(ws)
    }

    pub(crate) fn merge_workspace_from_server(&self, workspace: WorkspaceData) -> Result<()> {
        let _held = self.hold()?;
        self.merge_snapshot(workspace.areas)?;
        self.merge_snapshot(workspace.projects)?;
        self.merge_snapshot(workspace.tags)?;
        self.merge_snapshot(workspace.tasks)?;
        self.strip_gone_tags()
    }

    // -- Collections ---------------------------------------------------------

    /// Load collection definitions (excluding locally-deleted ones).
    pub(crate) fn load_collections(&self) -> Result<Vec<Collection>> {
        self.to_entities::<Collection>()
    }

    // -- Plans ---------------------------------------------------------------
    //
    // Synced like collections, plus server tombstones: a row carrying
    // `deletedAt` removes the local copy — even a locally-edited one. A plan
    // PUT revives a tombstone server-side, so keeping the edit would bring a
    // plan deleted elsewhere back to life (bug/plan-tombstone-revive).

    /// Merge a full plans snapshot: synced plans absent from it are dropped,
    /// local unpushed changes are kept.
    pub(crate) fn merge_plans_snapshot(&self, plans: Vec<Plan>) -> Result<()> {
        let _held = self.hold()?;
        let (dead, live): (Vec<Plan>, Vec<Plan>) =
            plans.into_iter().partition(|p| p.deleted_at.is_some());
        self.merge_snapshot(live)?;
        self.drop_tombstoned_plans(&dead).map(|_| ())
    }

    /// Merge a plans delta: live rows upsert, tombstones remove synced rows.
    pub(crate) fn merge_plans_delta(&self, delta: Vec<Plan>) -> Result<()> {
        let _held = self.hold()?;
        let (dead, live): (Vec<Plan>, Vec<Plan>) =
            delta.into_iter().partition(|p| p.deleted_at.is_some());
        self.merge_delta(live)?;
        self.drop_tombstoned_plans(&dead).map(|_| ())
    }

    /// Remove every local plan the server has tombstoned, edited ones
    /// included: their unpushed edits are set aside first. If they can't be,
    /// the plan stays, marked `deleted_on_server`, and each later call tries
    /// again. Returns how many were removed.
    pub(crate) fn drop_tombstoned_plans(&self, dead: &[Plan]) -> Result<usize> {
        let _held = self.hold()?;
        let dead: HashSet<&str> = dead.iter().map(|d| d.id.as_str()).collect();
        let (gone, mut entities): (Vec<WithSync<Plan>>, Vec<WithSync<Plan>>) = self
            .load::<Plan>()?
            .into_iter()
            .partition(|e| dead.contains(e.entity.id.as_str()) || e.sync.deleted_on_server);
        if gone.is_empty() {
            return Ok(0);
        }
        let total = gone.len();
        let mut edited: Vec<WithSync<Plan>> = gone.into_iter().filter(holds_edit).collect();
        if edited.is_empty() || self.set_aside(&edited, "deleted on the server") {
            self.save(&entities)?;
            self.note_set_aside(edited.len());
            return Ok(total);
        }
        let dropped = total - edited.len();
        let known = edited.iter().all(|e| e.sync.deleted_on_server);
        for plan in &mut edited {
            plan.sync.deleted_on_server = true;
        }
        entities.append(&mut edited);
        if dropped > 0 || !known {
            self.save(&entities)?;
        }
        Ok(dropped)
    }

    /// Adopt a FULL payload's plans: the key's presence sets the capability
    /// gate (`cli-plans` D1); when present the snapshot is merged.
    pub(crate) fn adopt_plans_snapshot(&self, plans: Option<Vec<Plan>>) -> Result<()> {
        let _held = self.hold()?;
        // An unreadable state is never replaced: it may name an owner.
        let mut state = self.load_sync_state()?;
        if state.plans_enabled != plans.is_some() {
            state.plans_enabled = plans.is_some();
            self.save_sync_state(&state)?;
        }
        match plans {
            Some(plans) => self.merge_plans_snapshot(plans),
            None => Ok(()),
        }
    }

    /// The persisted plans capability gate (`cli-plans` D1).
    pub(crate) fn plans_enabled(&self) -> bool {
        self.load_sync_state().is_ok_and(|s| s.plans_enabled)
    }

    // -- Sync state persistence ---------------------------------------------

    pub(crate) fn load_sync_state(&self) -> Result<PersistentSyncState> {
        Ok(owner::read_state(&self.data_dir)?.unwrap_or_default())
    }

    /// The owner stays what it was: see [`OwnerGuard::stamped`].
    pub(crate) fn save_sync_state(&self, state: &PersistentSyncState) -> Result<()> {
        let _held = self.hold()?;
        self.guard.check()?;
        let path = owner::state_path(&self.data_dir);
        write_durably(&path, &self.guard.stamped(state)?)
    }

    // -- Entity operations --------------------------------------------------

    /// Merge a full server snapshot into `T`'s file (spec `cli-local-store`):
    /// server rows land synced, except where the local row has unpushed
    /// changes. Local rows the snapshot lacks: a never-pushed row and a
    /// pending delete stay (the next push sends them), a synced row was purged
    /// on the server and is dropped, and so is an edited one once its edit is
    /// set aside. A repeated id counts once, the last row winning.
    pub(crate) fn merge_snapshot<T: StoredEntity>(&self, server_entities: Vec<T>) -> Result<()> {
        let _held = self.hold()?;
        self.forget_unlinked(&server_entities)?;
        let existing: Vec<WithSync<T>> = self.load()?;
        let mut unpushed: HashMap<&str, &WithSync<T>> = HashMap::new();
        for local in existing.iter().filter(|e| e.sync.needs_sync()) {
            unpushed.entry(local.entity.id()).or_insert(local);
        }

        let mut result: Vec<WithSync<T>> = Vec::with_capacity(server_entities.len());
        let mut placed: HashMap<String, usize> = HashMap::with_capacity(server_entities.len());
        for server_entity in server_entities {
            let id = server_entity.id().to_string();
            // An unpushed local edit outranks the snapshot: the next push
            // sends it, so taking the server row here would lose it.
            let row = unpushed.get(id.as_str()).map_or_else(
                || WithSync::new_synced(server_entity),
                |local| {
                    let mut row = (*local).clone();
                    row.sync.deleted_on_server = false;
                    row
                },
            );
            if let Some(&pos) = placed.get(&id) {
                result[pos] = row;
            } else {
                placed.insert(id, result.len());
                result.push(row);
            }
        }

        let mut orphaned: Vec<WithSync<T>> = Vec::new();
        for local in &existing {
            if !local.sync.needs_sync() || placed.contains_key(local.entity.id()) {
                continue;
            }
            if local.sync.sync_state == SyncState::Updated {
                orphaned.push(local.clone());
            } else {
                result.push(local.clone());
            }
        }
        if orphaned.is_empty() {
            return self.save(&result);
        }
        if !self.set_aside(&orphaned, "no longer on the server") {
            // Pushing a plan the server deleted would revive it.
            for plan in orphaned.iter_mut().filter(|_| T::KIND == EntityKind::Plans) {
                plan.sync.deleted_on_server = true;
            }
            result.append(&mut orphaned);
        }
        self.save(&result)?;
        self.note_set_aside(orphaned.len());
        Ok(())
    }

    /// Merge a delta of server changes into `T`'s file.
    /// Server-wins for synced entities; preserve local modifications.
    pub(crate) fn merge_delta<T: StoredEntity>(&self, server_delta: Vec<T>) -> Result<()> {
        if server_delta.is_empty() {
            return Ok(());
        }
        let _held = self.hold()?;
        self.forget_unlinked(&server_delta)?;

        let mut entities: Vec<WithSync<T>> = self.load()?;
        let mut position: HashMap<String, usize> = HashMap::with_capacity(entities.len());
        for (pos, entry) in entities.iter().enumerate() {
            position.entry(entry.entity.id().to_string()).or_insert(pos);
        }

        for server_entity in server_delta {
            if let Some(&pos) = position.get(server_entity.id()) {
                // Only overwrite if the local version is synced (no local changes)
                if entities[pos].sync.needs_sync() {
                    entities[pos].sync.deleted_on_server = false;
                } else {
                    entities[pos] = WithSync::new_synced(server_entity);
                }
            } else {
                // New entity from server
                position.insert(server_entity.id().to_string(), entities.len());
                entities.push(WithSync::new_synced(server_entity));
            }
        }

        self.save(&entities)
    }

    /// Get entities that need syncing (new, updated, or deleted), in local
    /// write order (`SyncMetadata::write_seq`; file order breaks ties) — the
    /// order the push sends them.
    pub(crate) fn get_needing_sync<T: StoredEntity>(&self) -> Result<Vec<WithSync<T>>> {
        let entities: Vec<WithSync<T>> = self.load()?;
        let mut dirty: Vec<WithSync<T>> = entities
            .into_iter()
            .filter(|e| e.sync.needs_sync())
            .collect();
        dirty.sort_by_key(|e| e.sync.write_seq);
        Ok(dirty)
    }

    /// How many rows, of every kind the server takes, still need syncing. A
    /// file that can't be read counts as one, so it never looks all synced.
    pub(crate) fn count_needing_sync(&self) -> usize {
        fn count<T: StoredEntity>(store: &Store) -> usize {
            store
                .get_needing_sync::<T>()
                .map_or(1, |rows: Vec<_>| rows.len())
        }
        let plans = if self.plans_enabled() {
            count::<Plan>(self)
        } else {
            0
        };
        count::<Area>(self)
            + count::<Project>(self)
            + count::<Tag>(self)
            + count::<Task>(self)
            + count::<Collection>(self)
            + plans
    }

    /// Every row, of any kind, that the server may not have yet.
    pub(crate) fn new_ids(&self) -> Result<HashSet<String>> {
        let _held = self.hold()?;
        fn add<T: StoredEntity>(store: &Store, ids: &mut HashSet<String>) -> Result<()> {
            let rows = store.load::<T>()?.into_iter();
            ids.extend(
                rows.filter(|e| e.sync.sync_state == SyncState::New)
                    .map(|e| e.entity.id().to_string()),
            );
            Ok(())
        }
        let mut ids = HashSet::new();
        add::<Area>(self, &mut ids)?;
        add::<Project>(self, &mut ids)?;
        add::<Tag>(self, &mut ids)?;
        add::<Task>(self, &mut ids)?;
        add::<Collection>(self, &mut ids)?;
        add::<Plan>(self, &mut ids)?;
        Ok(ids)
    }

    /// Mark an entity as synced by ID. Returns whether the entity existed.
    /// Test seeding only: the push path settles rows through
    /// [`Store::mark_pushed_synced`], which guards against mid-push writes.
    #[cfg(test)]
    pub(crate) fn mark_synced<T: StoredEntity>(&self, id: &str) -> Result<bool> {
        let _held = self.hold()?;
        let mut entities: Vec<WithSync<T>> = self.load()?;
        let found = if let Some(entity) = entities.iter_mut().find(|e| e.entity.id() == id) {
            entity.sync.mark_synced();
            true
        } else {
            false
        };
        if found {
            self.save(&entities)?;
        }
        Ok(found)
    }

    /// Adopt the server's copy of a row we just pushed (spec "CLI Adopts
    /// Server Ranks"): the server may have repaired or translated its rank
    /// (incoming loses on a duplicate) and returns what it stored. The row
    /// is replaced and marked synced — but only while it is still what was
    /// pushed. A row edited or deleted since keeps its local state (still
    /// dirty, so the newer write is pushed next cycle).
    pub(crate) fn adopt_pushed<T: StoredEntity>(
        &self,
        pushed: &T,
        server: T,
    ) -> Result<AdoptOutcome> {
        self.settle_pushed(pushed, |entry| *entry = WithSync::new_synced(server))
    }

    /// Mark a pushed row synced when the server returned nothing to adopt,
    /// under the same guard as [`Store::adopt_pushed`].
    pub(crate) fn mark_pushed_synced<T: StoredEntity>(&self, pushed: &T) -> Result<AdoptOutcome> {
        self.settle_pushed(pushed, |entry| entry.sync.mark_synced())
    }

    fn settle_pushed<T: StoredEntity>(
        &self,
        pushed: &T,
        settle: impl FnOnce(&mut WithSync<T>),
    ) -> Result<AdoptOutcome> {
        let _held = self.hold()?;
        let mut entities: Vec<WithSync<T>> = self.load()?;
        let id = pushed.id().to_string();
        let Some(pos) = entities.iter().position(|e| e.entity.id() == id) else {
            return Ok(AdoptOutcome::Missing);
        };
        if !unchanged_since_push(&entities[pos], pushed)? {
            return Ok(AdoptOutcome::EditedSince);
        }
        settle(&mut entities[pos]);
        self.save(&entities)?;
        Ok(AdoptOutcome::Adopted)
    }

    /// A row whose push succeeded but which was deleted locally meanwhile:
    /// a never-synced row is dropped outright by [`Store::mark_deleted`], yet
    /// the push has just created it on the server. Record a pending delete
    /// so the next push removes it there, and pulls cannot resurrect it.
    pub(crate) fn tombstone_pushed<T: StoredEntity>(&self, pushed: T) -> Result<()> {
        let _held = self.hold()?;
        let mut entities: Vec<WithSync<T>> = self.load()?;
        if entities.iter().any(|e| e.entity.id() == pushed.id()) {
            return Ok(());
        }
        let mut entry = WithSync::new_synced(pushed);
        entry.sync.mark_deleted();
        entry.sync.write_seq = next_write_seq(&entities);
        entities.push(entry);
        self.save(&entities)
    }

    /// Remove an entity from the store entirely. Returns whether the entity existed.
    pub(crate) fn remove_entity<T: StoredEntity>(&self, id: &str) -> Result<bool> {
        let _held = self.hold()?;
        let mut entities: Vec<WithSync<T>> = self.load()?;
        let before = entities.len();
        let mut unlinked = Vec::new();
        entities.retain_mut(|e| {
            let stays = e.entity.id() != id;
            if !stays {
                unlinked.append(&mut e.sync.unlinked_tasks);
            }
            stays
        });
        let found = entities.len() != before;
        if found {
            self.save(&entities)?;
            self.keep_unlinked(id, unlinked);
        }
        Ok(found)
    }

    /// Add a new entity to the store with "new" sync state.
    /// Returns false if an entity with the same ID already exists.
    pub(crate) fn add_entity<T: StoredEntity>(&self, entity: T) -> Result<bool> {
        let _held = self.hold()?;
        let mut entities: Vec<WithSync<T>> = self.load()?;
        let added = add_in(&mut entities, entity);
        if added {
            self.save(&entities)?;
        }
        Ok(added)
    }

    /// Update an entity in the store and mark it as "updated".
    pub(crate) fn update_entity<T: StoredEntity>(
        &self,
        id: &str,
        updater: impl FnOnce(&mut T),
    ) -> Result<Option<T>> {
        let _held = self.hold()?;
        let mut entities: Vec<WithSync<T>> = self.load()?;
        let result = update_in(&mut entities, id, updater);
        // Nothing changed when the id is unknown: don't rewrite the file.
        if result.is_some() {
            self.save(&entities)?;
        }
        Ok(result)
    }

    /// Write `entity` back as undo / redo recorded it, keeping what is known
    /// about the server's copy: a row it has, or may have, never becomes one
    /// that could be deleted without telling it.
    pub(crate) fn restore_entity<T: StoredEntity>(&self, entity: T) -> Result<()> {
        let _held = self.hold()?;
        let mut entities: Vec<WithSync<T>> = self.load()?;
        restore_in(&mut entities, entity);
        self.save(&entities)
    }

    /// Record that a push of the row is about to be sent: if its answer is
    /// lost, the server may have the row all the same. `false`: the row was
    /// deleted since the pass read it, so there is nothing to send. Only for
    /// a row the server isn't known to have.
    pub(crate) fn mark_sent<T: StoredEntity>(&self, id: &str) -> Result<bool> {
        let _held = self.hold()?;
        let mut entities: Vec<WithSync<T>> = self.load()?;
        let Some(entry) = entities.iter_mut().find(|e| e.entity.id() == id) else {
            return Ok(false);
        };
        if entry.sync.is_local_only() {
            entry.sync.server_may_have = true;
            self.save(&entities)?;
        }
        Ok(true)
    }

    /// The sync state of a stored entity (`None` = not in the store).
    pub(crate) fn sync_state_of<T: StoredEntity>(&self, id: &str) -> Result<Option<SyncState>> {
        let entities: Vec<WithSync<T>> = self.load()?;
        Ok(entities
            .iter()
            .find(|e| e.entity.id() == id)
            .map(|e| e.sync.sync_state.clone()))
    }

    /// Change a stored entity WITHOUT touching its sync metadata: the row does
    /// not become dirty and no push is queued. For data the server already
    /// holds that task / project PUTs never carry (attachments are written
    /// through their own endpoint). Returns whether the entity existed.
    pub(crate) fn patch_without_sync<T: StoredEntity>(
        &self,
        id: &str,
        updater: impl FnOnce(&mut T),
    ) -> Result<bool> {
        let _held = self.hold()?;
        let mut entities: Vec<WithSync<T>> = self.load()?;
        let Some(entry) = entities.iter_mut().find(|e| e.entity.id() == id) else {
            return Ok(false);
        };
        updater(&mut entry.entity);
        self.save(&entities)?;
        Ok(true)
    }

    /// Mark an entity as deleted (soft delete).
    pub(crate) fn mark_deleted<T: StoredEntity>(&self, id: &str) -> Result<bool> {
        let _held = self.hold()?;
        let mut entities: Vec<WithSync<T>> = self.load()?;
        let found = mark_deleted_in(&mut entities, id);
        if found {
            self.save(&entities)?;
        }
        Ok(found)
    }

    /// Extract plain entities from the store, filtering out deleted ones.
    /// Used to populate App vecs from local JSON.
    fn to_entities<T: StoredEntity>(&self) -> Result<Vec<T>> {
        Ok(live(self.load()?))
    }
}

/// Whether a stored row is still what was `pushed`. A delete leaves the
/// content as it was, so the state is checked too.
fn unchanged_since_push<T: Serialize>(entry: &WithSync<T>, pushed: &T) -> Result<bool> {
    Ok(entry.sync.sync_state != SyncState::Deleted
        && serde_json::to_value(&entry.entity)? == serde_json::to_value(pushed)?)
}

/// Whether dropping `entry` would lose something the user wrote: it carries
/// unpushed content (a pending delete carries none).
fn holds_edit<T>(entry: &WithSync<T>) -> bool {
    matches!(entry.sync.sync_state, SyncState::New | SyncState::Updated)
}

/// The entities of `entries` minus the locally deleted (pending `DELETE`).
fn live<T>(entries: Vec<WithSync<T>>) -> Vec<T> {
    entries
        .into_iter()
        .filter(|e| e.sync.sync_state != SyncState::Deleted)
        .map(|e| e.entity)
        .collect()
}

/// Add `entity` as "new" at the back of the push order. `false` (and no
/// change) when its id is already present.
fn add_in<T: HasId>(entities: &mut Vec<WithSync<T>>, entity: T) -> bool {
    if entities
        .iter()
        .any(|entry| entry.entity.id() == entity.id())
    {
        return false;
    }
    let mut entry = WithSync::new_created(entity);
    entry.sync.write_seq = next_write_seq(entities);
    entities.push(entry);
    true
}

/// Apply `updater` to the entity `id` and mark it "updated". `None` (and no
/// change) when the id is unknown.
fn update_in<T: HasId + Clone>(
    entities: &mut [WithSync<T>],
    id: &str,
    updater: impl FnOnce(&mut T),
) -> Option<T> {
    let seq = next_write_seq(entities);
    let entry = entities.iter_mut().find(|e| e.entity.id() == id)?;
    updater(&mut entry.entity);
    if entry.sync.sync_state == SyncState::Synced {
        entry.sync.mark_updated();
    }
    // If already new or updated, keep that state — but it moves to the back
    // of the push order.
    entry.sync.write_seq = seq;
    Some(entry.entity.clone())
}

/// Put `entity` back at the back of the push order. A stored row keeps what
/// it knows of the server; of one that is deleted here, or gone, only that
/// the server may have it.
fn restore_in<T: HasId>(entities: &mut Vec<WithSync<T>>, entity: T) {
    let seq = next_write_seq(entities);
    let Some(entry) = entities.iter_mut().find(|e| e.entity.id() == entity.id()) else {
        let mut entry = WithSync::new_created(entity);
        entry.sync.mark_restored();
        entry.sync.write_seq = seq;
        entities.push(entry);
        return;
    };
    entry.entity = entity;
    match entry.sync.sync_state {
        SyncState::New => {}
        SyncState::Synced | SyncState::Updated => entry.sync.mark_updated(),
        SyncState::Deleted => entry.sync.mark_restored(),
    }
    entry.sync.write_seq = seq;
}

/// Soft-delete the entity `id`, or drop it outright if it was never sent.
/// `false` (and no change) when the id is unknown.
fn mark_deleted_in<T: HasId>(entities: &mut Vec<WithSync<T>>, id: &str) -> bool {
    let seq = next_write_seq(entities);
    let Some(entry) = entities.iter_mut().find(|e| e.entity.id() == id) else {
        return false;
    };
    if entry.sync.is_local_only() {
        // The server never saw it — just remove it entirely
        entities.retain(|e| e.entity.id() != id);
    } else {
        entry.sync.mark_deleted();
        entry.sync.write_seq = seq;
    }
    true
}

/// The `write_seq` for the next local write to this entity file.
fn next_write_seq<T>(entities: &[WithSync<T>]) -> u64 {
    entities.iter().map(|e| e.sync.write_seq).max().unwrap_or(0) + 1
}

// ---------------------------------------------------------------------------
// Atomic write helpers
// ---------------------------------------------------------------------------

fn atomic_write<T: Serialize>(path: &Path, data: &[T]) -> Result<()> {
    let json =
        serde_json::to_string_pretty(data).context("Failed to serialize entities to JSON")?;
    atomic_write_str(path, &json)
}

/// For the sync state: a damaged one stops the app, so it has to be on disk
/// before it replaces the old one.
fn write_durably<T: Serialize>(path: &Path, data: &T) -> Result<()> {
    let json = serde_json::to_string_pretty(data).context("Failed to serialize to JSON")?;
    crate::fs_security::replace_private_file(path, json)
}

fn atomic_write_str(path: &Path, content: &str) -> Result<()> {
    crate::fs_security::rewrite_private_file(path, content)
}

/// Remove what crashed writes of the store's files left.
fn sweep_temps(dir: &Path) {
    let kinds = EntityKind::ALL.map(|kind| format!("{}.json", kind.as_store_name()));
    let others = [
        owner::STATE_FILE,
        set_aside::SEEN_FILE_NAME,
        "config.json",
        "workspace.json",
    ];
    let names: Vec<&str> = kinds.iter().map(String::as_str).chain(others).collect();
    crate::fs_security::sweep_old_temps(dir, &names);
}

#[cfg(test)]
mod tests;
