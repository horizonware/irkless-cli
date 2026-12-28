//! Whose data a store holds: the account id in `sync_state.json`.
//!
//! A [`Store`](super::Store) remembers the owner it found when it was opened
//! and looks again before it reads or writes anything: another window may
//! have signed in to another account and put that account's data in the same
//! place. From then on this store is over ([`OtherOwner`]), also if the first
//! account comes back: what the window shows is out of date by then.
//!
//! The look and the read or write that follows are one step: the data lock is
//! held over both ([`crate::file_lock`]), and whoever swaps the data holds it
//! too ([`super::accounts`]).

use anyhow::{Context, Result};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::SystemTime;

use super::whose::same_email;
use crate::core::sync_metadata::PersistentSyncState;
use crate::file_lock::FileLock;

pub(super) const STATE_FILE: &str = "sync_state.json";

/// The data now belongs to another account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OtherOwner;

impl std::fmt::Display for OtherOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "This profile now holds another account's data, because someone signed in to that \
             account in another window",
        )
    }
}

impl std::error::Error for OtherOwner {}

fn created(dir: &Path) -> Option<SystemTime> {
    fs::metadata(dir).and_then(|meta| meta.created()).ok()
}

pub(super) fn state_path(data_dir: &Path) -> PathBuf {
    data_dir.join(STATE_FILE)
}

/// The sync state in `data_dir`; `None` if there is none yet. An unreadable
/// one is an error: it may name an owner.
pub(super) fn read_state(data_dir: &Path) -> Result<Option<PersistentSyncState>> {
    let path = state_path(data_dir);
    let read = match fs::read_to_string(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => Err(e.into()),
        Ok(text) => serde_json::from_str(&text).map_err(anyhow::Error::from),
    };
    read.map(Some).with_context(|| {
        format!(
            "{} can't be read, so it isn't clear whose data this is. Nothing was changed. \
             To go on, move that one file out of the folder and start again. Your tasks and \
             unsynced changes are in the other files there: leave those where they are",
            path.display()
        )
    })
}

/// Shared by everything in one process that uses the same data directory.
#[derive(Debug, Clone)]
pub(crate) struct OwnerGuard(Arc<Opened>);

#[derive(Debug)]
struct Owner {
    id: String,
    email: Option<String>,
}

#[derive(Debug)]
struct Opened {
    data_dir: PathBuf,
    files: FileLock,
    owner: OnceLock<Owner>,
    /// See [`OwnerGuard::expect`].
    expected: OnceLock<String>,
    /// Tells this directory from another one put in its place.
    created: Option<SystemTime>,
    lost: AtomicBool,
}

impl OwnerGuard {
    pub(super) fn open(data_dir: &Path) -> Self {
        // An unreadable state is reported by the first check.
        let state = read_state(data_dir).ok().flatten().unwrap_or_default();
        Self(Arc::new(Opened {
            data_dir: data_dir.to_path_buf(),
            files: FileLock::of_data(data_dir),
            owner: state
                .owner
                .map(|id| Owner {
                    id,
                    email: state.owner_email,
                })
                .map_or_else(OnceLock::new, OnceLock::from),
            expected: OnceLock::new(),
            created: created(data_dir),
            lost: AtomicBool::new(false),
        }))
    }

    pub(super) fn owner(&self) -> Option<&str> {
        self.0.owner.get().map(|owner| &*owner.id)
    }

    /// For data without an owner: whose it should be. When another window
    /// records that account as the owner of this very data, this one goes on.
    pub(super) fn expect(&self, email: String) {
        // Asked once, right after opening.
        let _ = self.0.expected.set(email);
    }

    /// The data had no owner when it was opened, and has one now.
    fn adopt(&self, state: PersistentSyncState) -> bool {
        let PersistentSyncState {
            owner: Some(id),
            owner_email: email,
            ..
        } = state
        else {
            return true;
        };
        let expected = self.0.expected.get();
        let same_data = self.0.created.is_some() && self.0.created == created(&self.0.data_dir);
        let ours = same_data
            && expected.is_some_and(|ours| email.as_ref().is_some_and(|e| same_email(ours, e)));
        // Of two checks at once the first one's answer stays.
        ours && self
            .0
            .owner
            .get_or_init(|| Owner {
                id: id.clone(),
                email,
            })
            .id
            == id
    }

    /// Whether the data is still the account's it was opened for.
    pub(crate) fn check(&self) -> Result<()> {
        if self.0.lost.load(Ordering::Relaxed) {
            return Err(OtherOwner.into());
        }
        // Not in the middle of a move.
        let _held = self.0.files.hold()?;
        let found = read_state(&self.0.data_dir)?;
        let ours = match (self.owner(), found) {
            // Moved away.
            (Some(_), None) => false,
            // Versions that don't know the field drop it when they save the
            // state; they never move the data.
            (Some(ours), Some(state)) => state.owner.is_none_or(|owner| owner == ours),
            (None, state) => state.is_none_or(|state| self.adopt(state)),
        };
        if ours {
            return Ok(());
        }
        self.0.lost.store(true, Ordering::Relaxed);
        Err(OtherOwner.into())
    }

    fn looks_ours(&self) -> bool {
        !self.0.lost.load(Ordering::Relaxed)
            && read_state(&self.0.data_dir).is_ok_and(|state| {
                match (self.owner(), state.and_then(|state| state.owner)) {
                    (Some(ours), Some(owner)) => owner == ours,
                    (ours, None) => ours.is_none(),
                    (None, Some(_)) => false,
                }
            })
    }

    /// Never waits for another process: while one uses the files, this is what
    /// the last look said.
    pub(crate) fn is_lost(&self) -> bool {
        // Usually a look without the lock will do. An idle window looks every
        // two seconds, and each time the lock is taken, its file is dated.
        if self.looks_ours() {
            return false;
        }
        let Ok(Some(_held)) = self.0.files.hold_now() else {
            return self.0.lost.load(Ordering::Relaxed);
        };
        self.check()
            .is_err_and(|e| e.downcast_ref::<OtherOwner>().is_some())
    }

    /// `state`, saying what is known of the owner, whatever the caller knew.
    pub(super) fn stamped(&self, state: &PersistentSyncState) -> Result<PersistentSyncState> {
        let known = if let Some(owner) = self.0.owner.get() {
            PersistentSyncState {
                owner: Some(owner.id.clone()),
                owner_email: owner.email.clone(),
                ..PersistentSyncState::default()
            }
        } else {
            read_state(&self.0.data_dir)?.unwrap_or_default()
        };
        Ok(PersistentSyncState {
            owner: known.owner,
            owner_email: known.owner_email,
            last_username: known.last_username,
            ..state.clone()
        })
    }
}
