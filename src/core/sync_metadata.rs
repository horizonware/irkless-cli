//! Sync metadata attached to locally stored entities.
//!
//! Mirrors the frontend local storage metadata shape closely enough for the CLI
//! and sync engine to share state semantics without depending on a JSON store.

use chrono::Utc;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SyncState {
    Synced,
    New,
    Updated,
    Deleted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncMetadata {
    pub sync_state: SyncState,
    pub last_synced_at: Option<String>,
    pub locally_modified_at: String,
    /// Local write order within the entity file: the store stamps each add,
    /// update and delete with one more than the file's highest value, and
    /// the push sends dirty rows in this order — so a `ChangeSet`'s writes
    /// reach the server in the order they were recorded (the server
    /// cascades a parent's completion to whatever is still attached when
    /// its PUT arrives). `0` on rows written before the field existed.
    #[serde(default)]
    pub write_seq: u64,
    /// Only read on a `New` row: the server may have it all the same (a push
    /// of it was never answered, or it was deleted here and restored).
    /// Deleting such a row must reach the server; one that never left this
    /// computer just goes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub server_may_have: bool,
    /// The server deleted the row, but its unpushed edit could not be set
    /// aside: it is kept, and not pushed, which would bring it back to life.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted_on_server: bool,
    /// On a tag deleted here: the tasks another device put it on before the
    /// delete reached the server. Undoing the delete gives them the tag back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unlinked_tasks: Vec<String>,
}

impl SyncMetadata {
    pub(crate) fn new_synced() -> Self {
        let now = Utc::now().to_rfc3339();
        Self {
            sync_state: SyncState::Synced,
            last_synced_at: Some(now.clone()),
            locally_modified_at: now,
            write_seq: 0,
            server_may_have: false,
            deleted_on_server: false,
            unlinked_tasks: Vec::new(),
        }
    }

    pub(crate) fn new_created() -> Self {
        Self {
            sync_state: SyncState::New,
            last_synced_at: None,
            locally_modified_at: Utc::now().to_rfc3339(),
            write_seq: 0,
            server_may_have: false,
            deleted_on_server: false,
            unlinked_tasks: Vec::new(),
        }
    }

    pub(crate) fn mark_updated(&mut self) {
        self.sync_state = SyncState::Updated;
        self.locally_modified_at = Utc::now().to_rfc3339();
    }

    pub(crate) fn mark_deleted(&mut self) {
        self.sync_state = SyncState::Deleted;
        self.locally_modified_at = Utc::now().to_rfc3339();
    }

    pub(crate) fn mark_synced(&mut self) {
        self.sync_state = SyncState::Synced;
        self.last_synced_at = Some(Utc::now().to_rfc3339());
        self.server_may_have = false;
        self.deleted_on_server = false;
    }

    /// The row is wanted here, whether or not the server still has it: sent
    /// with the next push, and kept when a pull lacks it.
    pub(crate) fn mark_restored(&mut self) {
        self.sync_state = SyncState::New;
        self.server_may_have = true;
        self.locally_modified_at = Utc::now().to_rfc3339();
    }

    /// Nothing of this row ever left this computer.
    pub(crate) fn is_local_only(&self) -> bool {
        self.sync_state == SyncState::New && !self.server_may_have
    }

    pub(crate) const fn needs_sync(&self) -> bool {
        matches!(
            self.sync_state,
            SyncState::New | SyncState::Updated | SyncState::Deleted
        )
    }
}

/// Wrapper that adds `_sync` metadata to any entity.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct WithSync<T> {
    #[serde(flatten)]
    pub entity: T,
    #[serde(rename = "_sync")]
    pub sync: SyncMetadata,
}

impl<T> WithSync<T> {
    pub(crate) fn new_synced(entity: T) -> Self {
        Self {
            entity,
            sync: SyncMetadata::new_synced(),
        }
    }

    pub(crate) fn new_created(entity: T) -> Self {
        Self {
            entity,
            sync: SyncMetadata::new_created(),
        }
    }
}

/// Persistent sync cursor state (`lastEtag`, `lastSyncTime`, `lastFullFetch`).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_field_names)]
pub(crate) struct PersistentSyncState {
    pub last_etag: Option<String>,
    pub last_sync_time: Option<String>,
    pub last_full_fetch: Option<String>,
    /// Retention window last advertised by the server
    /// (`X-Irkless-Trash-Retention-Days` on `HEAD /api/sync/status`).
    #[serde(default)]
    pub trash_retention_days: Option<u32>,
    /// The rank epoch (`X-Irkless-Rank-Epoch`, bucket `0`/`1`/`2`) the local
    /// data was last synchronised with. `None` until the first status poll
    /// that reports one (spec "CLI Rank Epoch Resync").
    #[serde(default)]
    pub rank_epoch: Option<String>,
    /// The plans capability gate (`cli-plans` D1): whether the server's last
    /// sync payload carried a `plans` key. Off until one does.
    #[serde(default)]
    pub plans_enabled: bool,
    /// The data generation (`X-Irkless-Data-Generation`, a per-user counter
    /// the server raises when it removes rows `/sync/changes` can't express)
    /// the local data was last synchronised with. `None` until reported.
    #[serde(default)]
    pub data_generation: Option<u64>,
    /// The [`STORE_SHAPE`] the cached rows were last fully pulled in. Absent
    /// (0) on a state written before the marker existed.
    #[serde(default)]
    pub store_shape: u32,
    /// The id of the account this data belongs to. Every save through the
    /// store keeps it, whatever the caller put here (`store::owner`).
    /// Versions before it existed ignore it, and drop it when they save.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// The email that account signed in with: to name it, and for data that
    /// has no `owner` yet. Empty: it wasn't known, and a sign-in since then
    /// proves nothing about this data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_email: Option<String>,
    /// The profile's username then: a weak sign, for when that is empty, and
    /// a second one when it isn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_username: Option<String>,
    /// Accounts (ids) whose snapshot had none of the rows here, whatever the
    /// two signs above say.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mismatched: Vec<String>,
}

/// The shape of the rows this build keeps. A sync state with rows pulled in
/// an older shape takes one full-snapshot resync, because a delta pull never
/// resends a row that hasn't changed, so old rows would never gain the new
/// fields.
///
/// - 1: `occurrenceDate` on tasks, `exdates` / `stoppedAt` on a template's
///   rule (`cli-forecast-ghosts`).
pub(crate) const STORE_SHAPE: u32 = 1;
