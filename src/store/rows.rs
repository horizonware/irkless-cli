//! Changes to the rows of one entity file, in memory.

use super::{HasId, SyncState, WithSync};

/// Add `entity` as "new" at the back of the push order. `false` (and no
/// change) when its id is already present.
pub(super) fn add_in<T: HasId>(entities: &mut Vec<WithSync<T>>, entity: T) -> bool {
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
pub(super) fn update_in<T: HasId + Clone>(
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
pub(super) fn restore_in<T: HasId>(entities: &mut Vec<WithSync<T>>, entity: T) {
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
pub(super) fn mark_deleted_in<T: HasId>(entities: &mut Vec<WithSync<T>>, id: &str) -> bool {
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
pub(super) fn next_write_seq<T>(entities: &[WithSync<T>]) -> u64 {
    entities.iter().map(|e| e.sync.write_seq).max().unwrap_or(0) + 1
}
