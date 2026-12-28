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
//! Another process shows a running pass by the lock `push.<env>.lock`, taken
//! and looked at under the data lock, so the same reasoning holds: a pass has
//! it before it reads its first row. Which rows it took can't be told from
//! outside, but a row is unsynced for as long as it is being sent, so an undo
//! waits for the unsynced ones. That process may be stopped (Ctrl-Z in a shell),
//! and its pass then never ends, so this wait has a limit, after which the undo
//! is given up, not carried out (`WaitElsewhere`). It asks by dating the file `push.<env>.asked`,
//! which counts for as long as [`PushGate::ask`] does.
//!
//! The gate only knows this side. A request is given up after its time limit
//! (60 s) and the gate drops, while the server may still be working on it. If
//! it carries the write out after the undo's own push, the older state wins:
//! an undone row can reappear, or an older version replace a newer one. The
//! next pull then takes that over (see `sync::queue`).

use crate::core::entity::EntityKind;
use crate::file_lock::{FileLock, Turn};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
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

#[derive(Debug, Clone)]
pub(crate) struct PushGate(Arc<Shared>);

#[derive(Debug)]
struct Shared {
    state: Mutex<State>,
    /// Held by a pass, for other processes to see.
    lock: PathBuf,
    /// Dated by another process that waits.
    asked: PathBuf,
}

impl PushGate {
    pub(super) fn of(data: &FileLock) -> Self {
        let lock = data.beside("push");
        Self(Arc::new(Shared {
            state: Mutex::default(),
            asked: lock.with_extension("asked"),
            lock,
        }))
    }

    /// Raise the gate until the returned pass drops. Call it under the data
    /// lock. `None`: another process has `push.<env>.lock`, so an undo there
    /// wouldn't see this pass, and it mustn't run. Only one process syncs at
    /// a time and the others look at the lock under the data lock, so that
    /// is short, unless the system doesn't keep to its locks.
    pub(crate) fn begin(&self) -> Option<PushPass> {
        let turn = Turn::take(&self.0.lock)?;
        self.state().taken = Some(HashSet::new());
        Some(PushPass {
            gate: self.clone(),
            _turn: turn,
        })
    }

    /// A pass of another process is running. Call it under the data lock.
    pub(crate) fn is_up_elsewhere(&self) -> bool {
        !self.is_up() && Turn::take(&self.0.lock).is_none()
    }

    /// [`Self::ask`] the pass of another process.
    pub(crate) fn ask_elsewhere(&self) {
        // Writing dates it, on every file system. Swapped in, so that nothing
        // is written through a symlink.
        if let Err(e) = crate::fs_security::rewrite_private_file(&self.0.asked, "asked") {
            log::warn!("Can't ask another process to let an undo go first: {e:#}");
        }
    }

    fn is_asked_elsewhere(&self) -> bool {
        is_recent(&self.0.asked)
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
        // Usually there is none. One that stays doesn't count for long.
        let _ = std::fs::remove_file(&self.0.asked);
    }

    /// Something in this window waits.
    pub(crate) fn is_asked_here(&self) -> bool {
        self.state()
            .asked
            .is_some_and(|at| at.elapsed() < ASK_LASTS)
    }

    pub(crate) fn is_asked(&self) -> bool {
        self.is_asked_here() || self.is_asked_elsewhere()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|e| {
            // Every critical section is one assignment or set operation, so
            // the value is still whole: go on guarding with it.
            log::warn!("push gate lock poisoned: {e}");
            e.into_inner()
        })
    }
}

/// A running push pass; dropping it lowers the [`PushGate`].
#[derive(Debug)]
pub(crate) struct PushPass {
    gate: PushGate,
    _turn: Turn,
}

impl PushPass {
    /// Name the rows about to be sent. Call it under the store lock they
    /// were read with.
    pub(crate) fn take(&self, kind: EntityKind, ids: impl Iterator<Item = String>) {
        if let Some(rows) = self.gate.state().taken.as_mut() {
            rows.extend(ids.map(|id| (kind, id)));
        }
    }

    /// See [`PushGate::ask`].
    pub(crate) fn is_asked(&self) -> bool {
        self.gate.is_asked()
    }
}

/// Whether the file was dated within [`ASK_LASTS`].
fn is_recent(path: &Path) -> bool {
    path.symlink_metadata()
        .and_then(|meta| meta.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|age| age < ASK_LASTS))
}

impl Drop for PushPass {
    fn drop(&mut self) {
        self.gate.state().taken = None;
    }
}
