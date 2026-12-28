//! Undo/redo replay: snapshots written straight to the store (never
//! re-recorded), plus the D4 follow-up guard (`cli-task-options`): undoing a
//! completion keeps a follow-up the user edited since it was created, and
//! redo re-puts only the follow-ups undo removed.

use super::StoreHandler;
use crate::core::entity::EntityKind;
use crate::core::task_options::{follow_up_content_eq, is_follow_up};
use crate::models::{Area, Collection, Plan, Project, Tag, Task};
use crate::store::{Store, StoredEntity};
use crate::undo::{Direction, EntitySnapshot, UndoOp, created_tag, is_tag_in_use};

impl StoreHandler {
    /// Upsert one snapshot into the store, soft-deleted rows included; what
    /// is known about the server's copy is kept. Returns `false` when the
    /// write failed (already logged).
    pub(super) fn put(store: &Store, snap: &EntitySnapshot) -> bool {
        match snap {
            EntitySnapshot::Task(t) => Self::put_as(store, "task", &**t),
            EntitySnapshot::Project(p) => Self::put_as(store, "project", &**p),
            EntitySnapshot::Area(a) => Self::put_as(store, "area", &**a),
            EntitySnapshot::Tag(t) => Self::put_as(store, "tag", &**t),
            EntitySnapshot::Plan(p) => Self::put_as(store, "plan", &**p),
        }
    }

    fn put_as<T: StoredEntity>(store: &Store, what: &str, entity: &T) -> bool {
        Self::log_store_result(
            &format!("restore {what} during replay"),
            store.restore_entity(entity.clone()),
        )
        .is_some()
    }

    /// Delete one snapshot's entity (soft-delete, or hard-remove if it was
    /// never sent) so the sync layer pushes the delete. Returns `false`
    /// when the write failed (already logged).
    pub(super) fn remove(store: &Store, snap: &EntitySnapshot) -> bool {
        let id = snap.id();
        match snap.kind() {
            EntityKind::Tasks => Self::remove_as::<Task>(store, "task", id),
            EntityKind::Projects => Self::remove_as::<Project>(store, "project", id),
            EntityKind::Areas => Self::remove_as::<Area>(store, "area", id),
            EntityKind::Tags => Self::remove_as::<Tag>(store, "tag", id),
            EntityKind::Plans => Self::remove_as::<Plan>(store, "plan", id),
            // EntitySnapshot never carries collections (no undo support).
            EntityKind::Collections => true,
        }
    }

    fn remove_as<T: StoredEntity>(store: &Store, what: &str, id: &str) -> bool {
        Self::log_store_result(
            &format!("mark {what} deleted during replay"),
            store.mark_deleted::<T>(id),
        )
        .is_some()
    }

    /// Whether a running push pass may include this row: it took the row, or
    /// the row is still dirty while the pass runs, here or `elsewhere`.
    pub(super) fn push_may_include(
        store: &Store,
        elsewhere: bool,
        kind: EntityKind,
        id: &str,
    ) -> bool {
        let gate = store.push_gate();
        gate.has_taken(kind, id)
            || ((elsewhere || gate.is_up()) && Self::kind_needs_sync(store, kind, id))
    }

    /// Whether an entity currently needs syncing.
    pub(super) fn kind_needs_sync(store: &Store, kind: EntityKind, id: &str) -> bool {
        fn dirty<T: StoredEntity>(store: &Store, id: &str) -> bool {
            store
                .get_needing_sync::<T>()
                .is_ok_and(|v| v.iter().any(|w| w.entity.id() == id))
        }
        match kind {
            EntityKind::Tasks => dirty::<Task>(store, id),
            EntityKind::Projects => dirty::<Project>(store, id),
            EntityKind::Areas => dirty::<Area>(store, id),
            EntityKind::Tags => dirty::<Tag>(store, id),
            EntityKind::Collections => dirty::<Collection>(store, id),
            EntityKind::Plans => dirty::<Plan>(store, id),
        }
    }

    /// Apply one recorded entry to the store. Undo reverses op order (so a
    /// cascade restores parents before children); redo keeps original order.
    /// Replay writes snapshots directly and is therefore never re-recorded.
    /// Every op is attempted even after a failed write; the outcome says so.
    /// Takes the locked store: the sync-race guard checked it under this lock.
    pub(super) fn replay(store: &Store, entry: &crate::undo::UndoEntry, dir: Direction) -> Replay {
        let mut ok = true;
        let (live, live_tags) = match store.load_workspace() {
            Ok(w) => (w.tasks, w.tags),
            Err(e) => {
                log::error!("Failed to load the workspace before replay: {e:#}");
                ok = false;
                (Vec::new(), Vec::new())
            }
        };
        let mut kept = Vec::new();
        let mut ops: Vec<&UndoOp> = entry.ops.iter().collect();
        if dir == Direction::Undo {
            ops.reverse();
        }
        for op in ops {
            // Undone last; redone unless the undo kept it, as it is by now.
            if let Some(tag) = created_tag(op)
                && (dir == Direction::Undo || live_tags.iter().any(|t| t.id == tag.id))
            {
                continue;
            }
            match (op, dir) {
                (UndoOp::Create { after }, Direction::Undo) => {
                    if let Some(title) = edited_follow_up(&live, after) {
                        kept.push(title);
                    } else {
                        ok &= Self::remove(store, after);
                    }
                }
                (UndoOp::Create { after }, Direction::Redo) => {
                    // A follow-up still live was kept by the undo: leave it.
                    if !(is_follow_up_snapshot(after) && live.iter().any(|t| t.id == after.id())) {
                        ok &= Self::put(store, after);
                    }
                }
                (UndoOp::Update { before, .. }, Direction::Undo) => ok &= Self::put(store, before),
                (UndoOp::Update { after, .. }, Direction::Redo) => ok &= Self::put(store, after),
                (UndoOp::Delete { before }, Direction::Undo) => {
                    ok &= Self::put(store, before);
                    if before.kind() == EntityKind::Tags {
                        ok &= Self::log_store_result(
                            "restore tag links pulled since the delete",
                            store.relink_tag(before.id()),
                        )
                        .is_some();
                    }
                }
                (UndoOp::Delete { before }, Direction::Redo) => {
                    ok &= Self::remove(store, before);
                    if before.kind() == EntityKind::Tags {
                        ok &= Self::log_store_result(
                            "strip tag copies during replay",
                            store
                                .strip_deleted_tags()
                                .and_then(|()| store.strip_embedded_tag(before.id())),
                        )
                        .is_some();
                    }
                }
                (UndoOp::Reorder { before, .. }, Direction::Undo) => {
                    for s in before {
                        ok &= Self::put(store, s);
                    }
                }
                (UndoOp::Reorder { after, .. }, Direction::Redo) => {
                    for s in after {
                        ok &= Self::put(store, s);
                    }
                }
                (UndoOp::TagLinks { tag, task_ids }, Direction::Undo) => {
                    // The only replay that dirties tasks for a tag change:
                    // exactly those that carried the tag (see the op's docs).
                    for id in task_ids {
                        let tag = (**tag).clone();
                        ok &= Self::log_store_result(
                            "restore tag link during replay",
                            store.update_entity::<Task>(id, |t| {
                                if t.tags.iter().all(|g| g.id != tag.id) {
                                    t.tags.push(tag);
                                }
                            }),
                        )
                        .is_some();
                    }
                }
                // Redoing the delete itself takes the tag off every task.
                (UndoOp::TagLinks { .. }, Direction::Redo) => {}
            }
        }
        let mut kept_tag = false;
        if dir == Direction::Undo {
            for tag in entry.ops.iter().filter_map(created_tag) {
                match Self::remove_unused_tag(store, &tag.id) {
                    Ok(removed) => kept_tag |= !removed,
                    Err(e) => {
                        log::error!("Failed to undo the creation of a tag: {e:#}");
                        ok = false;
                    }
                }
            }
        }
        // Tag edits keep the task-embedded copies quietly in line with the
        // restored tags (no task is dirtied by this).
        if entry.ops.iter().any(|op| match op {
            UndoOp::Create { after } => after.kind() == EntityKind::Tags,
            UndoOp::Update { after, .. } => after.kind() == EntityKind::Tags,
            UndoOp::Delete { before } => before.kind() == EntityKind::Tags,
            UndoOp::Reorder { .. } | UndoOp::TagLinks { .. } => false,
        }) {
            ok &= Self::log_store_result(
                "refresh tag copies",
                store
                    .load_workspace()
                    .and_then(|w| store.refresh_embedded_tags(&w.tags)),
            )
            .is_some();
        }
        Replay { kept, kept_tag, ok }
    }

    /// Delete a tag unless something uses it ([`is_tag_in_use`], a saved
    /// list's rule). Returns whether it is gone.
    fn remove_unused_tag(store: &Store, id: &str) -> anyhow::Result<bool> {
        let is_used = is_tag_in_use(&store.load_workspace()?, id)
            || serde_json::to_string(&store.load_collections()?)?.contains(id);
        if !is_used {
            store.mark_deleted::<Tag>(id)?;
        }
        Ok(!is_used)
    }
}

/// What a replay did: the titles of follow-ups an undo kept because they
/// were edited since their creation (D4), and whether every write landed.
pub(super) struct Replay {
    pub(super) kept: Vec<String>,
    /// A created tag stays, since something else uses it by now.
    pub(super) kept_tag: bool,
    pub(super) ok: bool,
}

fn is_follow_up_snapshot(snap: &EntitySnapshot) -> bool {
    matches!(snap, EntitySnapshot::Task(t) if is_follow_up(t))
}

/// The stored title of a follow-up created by `snap` whose content no
/// longer matches the snapshot (edited since), or `None` to remove it.
fn edited_follow_up(live: &[Task], snap: &EntitySnapshot) -> Option<String> {
    let EntitySnapshot::Task(created) = snap else {
        return None;
    };
    if !is_follow_up(created) {
        return None;
    }
    let stored = live.iter().find(|t| t.id == created.id)?;
    (!follow_up_content_eq(stored, created)).then(|| stored.title.clone())
}
