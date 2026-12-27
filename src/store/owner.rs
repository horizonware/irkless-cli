//! Whose data a store holds: the account id in `sync_state.json`.
//!
//! A [`Store`](super::Store) remembers the owner it found when it was opened
//! and looks again before it reads or writes anything: another window may
//! have signed in to another account and put that account's data in the same
//! place. From then on this store is over ([`OtherOwner`]), also if the first
//! account comes back: what the window shows is out of date by then.
//!
//! The look and the write that follows are two steps. A window that writes in
//! the very moment another one swaps the data still needs a lock around both,
//! as do two windows that settle at once ([`super::accounts`]).

use anyhow::{Context, Result};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::core::sync_metadata::PersistentSyncState;

const STATE_FILE: &str = "sync_state.json";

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
             Repair the file, or move it elsewhere",
            path.display()
        )
    })
}

/// Shared by everything in one process that uses the same data directory.
#[derive(Debug, Clone)]
pub(crate) struct OwnerGuard(Arc<Opened>);

#[derive(Debug)]
struct Opened {
    data_dir: PathBuf,
    /// As found when the store was opened.
    owner: Option<String>,
    owner_email: Option<String>,
    lost: AtomicBool,
}

impl OwnerGuard {
    pub(super) fn open(data_dir: &Path) -> Self {
        // An unreadable state is reported by the first check.
        let state = read_state(data_dir).ok().flatten().unwrap_or_default();
        Self(Arc::new(Opened {
            data_dir: data_dir.to_path_buf(),
            owner: state.owner,
            owner_email: state.owner_email,
            lost: AtomicBool::new(false),
        }))
    }

    pub(super) fn owner(&self) -> Option<&str> {
        self.0.owner.as_deref()
    }

    /// Whether the data is still the account's it was opened for.
    pub(crate) fn check(&self) -> Result<()> {
        if self.0.lost.load(Ordering::Relaxed) {
            return Err(OtherOwner.into());
        }
        let found = read_state(&self.0.data_dir)?;
        let ours = match (&self.0.owner, found) {
            // Moved away.
            (Some(_), None) => false,
            // Versions that don't know the field drop it when they save the
            // state; they never move the data.
            (Some(ours), Some(state)) => state.owner.is_none_or(|owner| owner == *ours),
            (None, state) => state.and_then(|s| s.owner).is_none(),
        };
        if ours {
            return Ok(());
        }
        self.0.lost.store(true, Ordering::Relaxed);
        Err(OtherOwner.into())
    }

    pub(crate) fn is_lost(&self) -> bool {
        self.check()
            .is_err_and(|e| e.downcast_ref::<OtherOwner>().is_some())
    }

    /// `state`, naming the owner whatever the caller knew about it.
    pub(super) fn stamped(&self, state: &PersistentSyncState) -> PersistentSyncState {
        PersistentSyncState {
            owner: self.0.owner.clone(),
            owner_email: self.0.owner_email.clone(),
            ..state.clone()
        }
    }
}
