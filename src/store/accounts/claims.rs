//! Data whose row ids say that it isn't this account's, while both the last
//! sign-in and the username say that it is. That is what a cache looks like
//! after the account was emptied, or restored with new ids; and also after an
//! older version signed another account in and out. Only the user can tell, so
//! they are asked.
//!
//! What they claim is cut down to the rows that never left this computer.
//! Everything else is not in the account any more: pushing an edit of it would
//! bring a purged row back, so those are copied to the set-aside file.

use super::{
    Account, AccountData, PersistentSyncState, Rows, Store, judge, known, read_state, set_aside,
    stamp, unsynced,
};
use crate::core::sync_metadata::SyncState;
use crate::file_lock::FileLock;
use crate::models::{Area, Collection, Plan, Project, Tag, Task};
use crate::store::StoredEntity;
use crate::store::whose::Verdict;
use anyhow::Result;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Data that may be the signed-in account's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Claim {
    pub path: PathBuf,
    /// Who used it last.
    pub email: String,
    /// Never 0: without unsynced changes there is nothing to gain.
    pub unsynced: usize,
    /// It is the data in use, not on the shelf.
    pub live: bool,
}

/// Both the session's email and the username are `account`'s.
pub(super) fn both_signs_name(state: &PersistentSyncState, account: &Account<'_>) -> bool {
    let named = |sign| known(sign).is_some_and(|email| account.is_called(email));
    named(state.owner_email.as_ref()) && named(state.last_username.as_ref())
}

impl AccountData {
    /// What `account`'s user has to decide before [`Self::settle`]. On the
    /// shelf only what hasn't been compared with this account yet, unless
    /// `again`.
    pub(crate) fn claims(
        &self,
        account: &Account<'_>,
        server: &HashSet<String>,
        again: bool,
    ) -> Result<Vec<Claim>> {
        let _held = self.hold()?;
        let live = read_state(&self.live)?.unwrap_or_default();
        let shelf = self.on_shelf();
        let shelf = shelf
            .into_iter()
            .filter(|(_, state)| again || !state.mismatched.iter().any(|id| id == account.id));
        let claimed = std::iter::once((self.live.clone(), live))
            .chain(shelf)
            .filter(|(path, state)| {
                state.owner.is_none()
                    && both_signs_name(state, account)
                    && judge(state, &Rows::of(path), account, Some(server)) == Verdict::Others
            });
        let claims = claimed.map(|(path, state)| Claim {
            unsynced: unsynced(&path),
            live: path == self.live,
            email: state.owner_email.unwrap_or_default(),
            path,
        });
        Ok(claims.filter(|claim| claim.unsynced > 0).collect())
    }

    /// The user says it is theirs: make it so. [`Self::settle`] then puts it
    /// in use, once nothing else waits there to be synced. Should this stop
    /// half-way, nothing is lost and the signs still name the account.
    /// Returns how many changes are left to sync. The question was asked
    /// without the lock, so another process may have dealt with it since.
    pub(crate) fn adopt(claim: &Claim, account: &Account<'_>) -> Result<usize> {
        let _held = FileLock::of_data(&claim.path).hold()?;
        let state = read_state(&claim.path)?.unwrap_or_default();
        if state.owner.as_deref() == Some(account.id) {
            return Ok(unsynced(&claim.path));
        }
        if state.owner.is_some() || !both_signs_name(&state, account) {
            anyhow::bail!(
                "Another irkless window or command has changed the data in {} meanwhile. Nothing \
                 was changed; try again",
                claim.path.display()
            );
        }
        let store = Store::new_at(claim.path.clone())?;
        store.keep_only_never_sent::<Area>()?;
        store.keep_only_never_sent::<Project>()?;
        store.keep_only_never_sent::<Tag>()?;
        store.keep_only_never_sent::<Task>()?;
        store.keep_only_never_sent::<Collection>()?;
        store.keep_only_never_sent::<Plan>()?;
        // Without a cursor the next pull is a full one.
        stamp(&claim.path, PersistentSyncState::default(), account)?;
        Ok(unsynced(&claim.path))
    }

    /// Where the changes that [`Self::adopt`] couldn't keep are.
    pub(crate) fn copies_in(dir: &Path) -> Option<PathBuf> {
        let path = dir.join(set_aside::FILE_NAME);
        path.exists().then_some(path)
    }
}

impl Store {
    fn keep_only_never_sent<T: StoredEntity>(&self) -> Result<()> {
        let _held = self.hold()?;
        let (kept, sent): (Vec<_>, Vec<_>) = self
            .load::<T>()?
            .into_iter()
            .partition(|row| row.sync.is_local_only());
        if sent.is_empty() {
            return Ok(());
        }
        let edited: Vec<_> = sent
            .into_iter()
            .filter(|row| row.sync.needs_sync() && row.sync.sync_state != SyncState::Deleted)
            .collect();
        if !edited.is_empty() && !self.set_aside(&edited, "no longer in the account") {
            anyhow::bail!(
                "Some of its changes can't be copied to {}. Move that file elsewhere, then try \
                 again. Nothing was lost",
                self.set_aside_path().display()
            );
        }
        self.save(&kept)
    }
}

#[cfg(test)]
#[path = "claims_tests.rs"]
mod tests;
