//! Data whose row ids say that it isn't this account's, while both the last
//! sign-in and the username say that it is. That is what a cache looks like
//! after the account was emptied, or restored with new ids; and also after an
//! older version signed another account in and out. Only the user can tell, so
//! they are asked.
//!
//! What they claim is cut down to the rows that never left this computer
//! ([`super::cut`]). Everything else is not in the account any more: pushing an
//! edit of it would bring a purged row back. As the answer can be wrong, all of
//! it is copied first, untouched, to `other-accounts/<env>-copies`. Nothing
//! reads that again.

use super::{
    Account, AccountData, PersistentSyncState, Rows, Store, free_name, judge, known, read_state,
    set_aside, stamp, unsynced,
};
use crate::file_lock::FileLock;
use crate::fs_security::{ensure_private_dir, replace_private_file};
use crate::store::whose::Verdict;
use anyhow::{Context, Result, bail};
use log::warn;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Data that may be the signed-in account's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Claim {
    pub path: PathBuf,
    /// When it last synced, as the server or this computer wrote it down.
    pub last_synced: Option<String>,
    /// Never 0: without unsynced changes there is nothing to gain.
    pub unsynced: usize,
    /// It is the data in use, not on the shelf.
    pub live: bool,
}

/// What [`AccountData::adopt`] did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Adopted {
    /// How many changes are left to sync.
    pub left: usize,
    /// How many headers never left this computer, but have no section now.
    pub loose_headers: usize,
    /// The data as it was.
    pub copy: PathBuf,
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
            last_synced: known(
                state
                    .last_sync_time
                    .as_ref()
                    .or(state.last_full_fetch.as_ref()),
            )
            .map(str::to_string),
            path,
        });
        Ok(claims.filter(|claim| claim.unsynced > 0).collect())
    }

    /// The user says it is theirs: make it so. [`Self::settle`] then puts it
    /// in use, once nothing else waits there to be synced. Should this stop
    /// half-way, nothing is lost and the signs still name the account.
    ///
    /// The question was asked without the lock, so another process may have
    /// dealt with the data since. It is held from the look to the stamp: what
    /// is written meanwhile would be in the copy but not in what is left, or
    /// the other way round.
    pub(crate) fn adopt(
        &self,
        claim: &Claim,
        account: &Account<'_>,
        server: &HashSet<String>,
    ) -> Result<Adopted> {
        let _held = FileLock::of_data(&claim.path).hold()?;
        let state = read_state(&claim.path)?.unwrap_or_default();
        if state.owner.is_some() || !both_signs_name(&state, account) {
            bail!(
                "Another irkless window or command has changed the data in {} meanwhile. Nothing \
                 was changed; try again",
                claim.path.display()
            );
        }
        let copy = self.copy_untouched(&claim.path, account).context(
            "The data on this computer couldn't be copied first, so it was left as it is",
        )?;
        // Those can be someone else's too. The copy has them, whatever happens
        // from here on.
        set_aside::remove_from(&claim.path)?;
        let loose_headers = Store::new_at(claim.path.clone())?.keep_only_never_sent(server)?;
        // Without a cursor the next pull is a full one.
        stamp(&claim.path, PersistentSyncState::default(), account)?;
        Ok(Adopted {
            left: unsynced(&claim.path),
            loose_headers,
            copy,
        })
    }

    /// Beside the shelf, so that nothing on it is ever judged or offered.
    fn copies(&self) -> PathBuf {
        let env = self.shelf.file_name().unwrap_or_default().to_string_lossy();
        self.shelf.with_file_name(format!("{env}-copies"))
    }

    fn copy_untouched(&self, dir: &Path, account: &Account<'_>) -> Result<PathBuf> {
        let copies = self.copies();
        for dir in copies.parent().into_iter().chain([&*copies]) {
            ensure_private_dir(dir)
                .with_context(|| format!("Failed to create the folder {}", dir.display()))?;
        }
        let path = free_name(&copies, Some(account.email));
        // Under its own name only once it is complete.
        let mut partial = path.clone().into_os_string();
        partial.push(".partial");
        if fs::symlink_metadata(&partial).is_ok() {
            fs::remove_dir_all(&partial)?;
        }
        let partial = Path::new(&partial);
        let copied = copy_private(dir, partial).and_then(|()| Ok(fs::rename(partial, &path)?));
        if let Err(e) = copied {
            if let Err(e) = fs::remove_dir_all(partial) {
                warn!("Failed to remove {}: {e}", partial.display());
            }
            return Err(e);
        }
        sync_dir(&copies)?;
        Ok(path)
    }
}

fn copy_private(from: &Path, to: &Path) -> Result<()> {
    ensure_private_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (from, to) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type()?.is_dir() {
            copy_private(&from, &to)?;
        } else {
            let bytes =
                fs::read(&from).with_context(|| format!("Failed to read {}", from.display()))?;
            replace_private_file(&to, bytes)?;
        }
    }
    sync_dir(to)
}

/// So that the names in `dir` survive a power cut too.
fn sync_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

#[cfg(test)]
#[path = "claims_tests.rs"]
mod tests;
