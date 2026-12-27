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
//!
//! Whoever waits says so with [`PushGate::ask`]: the running pass then stops
//! after the row it is on, and the next one lets the waiting side go first,
//! for a moment. A pass always gets one row out, and the next one starts
//! elsewhere (`LateRows::note_turn`), so asking over and over delays pushing
//! but can't stop it. The wait is one request long (two, when the pass starts
//! with the plans: it first asks which of them are gone).
//!
//! The gate only knows this side. A request is given up after its time limit
//! (60 s) and the gate drops, while the server may still be working on it. If
//! it carries the write out after the undo's own push, the older state wins:
//! an undone row can reappear, or an older version replace a newer one. The
//! next pull then takes that over (see `sync::queue`).

use crate::core::entity::EntityKind;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long an [`PushGate::ask`] stands: it is repeated while someone waits.
const ASK_LASTS: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
struct State {
    /// `None` = no pass running; else the rows the running pass has taken.
    taken: Option<HashSet<(EntityKind, String)>>,
    /// Someone waits for the gate to drop, and said so then.
    asked: Option<Instant>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct PushGate(Arc<Mutex<State>>);

impl PushGate {
    /// Raise the gate until the returned pass drops.
    pub(crate) fn begin(&self) -> PushPass {
        self.state().taken = Some(HashSet::new());
        PushPass(self.clone())
    }

    /// A pass is running.
    pub(crate) fn is_up(&self) -> bool {
        self.state().taken.is_some()
    }

    /// The running pass has taken this row (it may be on its way out, or
    /// already settled).
    pub(crate) fn has_taken(&self, kind: EntityKind, id: &str) -> bool {
        self.state()
            .taken
            .as_ref()
            .is_some_and(|rows| rows.contains(&(kind, id.to_string())))
    }

    /// Something waits for the gate: the pass is to stop as soon as it can.
    pub(crate) fn ask(&self) {
        self.state().asked = Some(Instant::now());
    }

    /// Nothing waits any more.
    pub(crate) fn thank(&self) {
        self.state().asked = None;
    }

    pub(crate) fn is_asked(&self) -> bool {
        self.state()
            .asked
            .is_some_and(|at| at.elapsed() < ASK_LASTS)
    }

    fn state(&self) -> MutexGuard<'_, State> {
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
        if let Some(rows) = self.0.state().taken.as_mut() {
            rows.extend(ids.map(|id| (kind, id)));
        }
    }

    /// See [`PushGate::ask`].
    pub(crate) fn is_asked(&self) -> bool {
        self.0.is_asked()
    }
}

impl Drop for PushPass {
    fn drop(&mut self) {
        self.0.state().taken = None;
    }
}
