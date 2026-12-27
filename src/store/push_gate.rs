//! The push gate: up for exactly as long as a push pass runs, whatever
//! started it (an edit, the poll timer, a resync, shutdown) and however it
//! ends. Undo / redo read it before replaying (`StoreHandler::run_history`):
//! a row must not be rewritten while a push that includes it may be running.
//!
//! It lives in the [`Store`](super::Store) so both sides share it, and both
//! use it under the store lock: a pass is up before it reads its first row
//! and names each row it took in the same critical section, while undo checks
//! and replays in one. So an undo either lands before the pass reads the row
//! (which then sends the undone version) or sees the gate up and waits.

use crate::core::entity::EntityKind;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard};

/// `None` = no pass running; else the rows the running pass has taken.
type Taken = Option<HashSet<(EntityKind, String)>>;

#[derive(Debug, Clone, Default)]
pub(crate) struct PushGate(Arc<Mutex<Taken>>);

impl PushGate {
    /// Raise the gate until the returned pass drops.
    pub(crate) fn begin(&self) -> PushPass {
        *self.taken() = Some(HashSet::new());
        PushPass(self.clone())
    }

    /// A pass is running.
    pub(crate) fn is_up(&self) -> bool {
        self.taken().is_some()
    }

    /// The running pass has taken this row (it may be on its way out, or
    /// already settled).
    pub(crate) fn has_taken(&self, kind: EntityKind, id: &str) -> bool {
        self.taken()
            .as_ref()
            .is_some_and(|rows| rows.contains(&(kind, id.to_string())))
    }

    fn taken(&self) -> MutexGuard<'_, Taken> {
        self.0.lock().unwrap_or_else(|e| {
            // Every critical section is one assignment or set operation, so
            // the value is still whole: go on guarding with it.
            log::warn!("push gate lock poisoned: {e}");
            e.into_inner()
        })
    }
}

/// A running push pass; dropping it lowers the [`PushGate`].
#[derive(Debug)]
pub(crate) struct PushPass(PushGate);

impl PushPass {
    /// Name the rows about to be sent. Call it under the store lock they
    /// were read with.
    pub(crate) fn take(&self, kind: EntityKind, ids: impl Iterator<Item = String>) {
        if let Some(rows) = self.0.taken().as_mut() {
            rows.extend(ids.map(|id| (kind, id)));
        }
    }
}

impl Drop for PushPass {
    fn drop(&mut self) {
        *self.0.taken() = None;
    }
}
