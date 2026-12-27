//! One profile, several accounts: each account's data stays its own.
//!
//! `data/<env>` holds the data of the account that signed in last. When a
//! different one signs in, the whole directory is moved to
//! `other-accounts/<env>/<email>`, and moved back when its account returns.
//! Nothing there is read, merged, pushed or deleted meanwhile.
//!
//! Each step is one rename, so a crash leaves the data in one place or the
//! other. At worst `data/<env>` is missing or empty; the next settling then
//! puts the right data there, exactly as it would have.

use anyhow::{Context, Result};
use log::{info, warn};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::owner::{read_state, state_path};
use super::{Store, set_aside};
use crate::core::entity::EntityKind;
use crate::core::sync_metadata::PersistentSyncState;
use crate::fs_security::{ensure_private_dir, set_private_file_permissions};
use crate::profile::ResolvedProfile;

const SHELF: &str = "other-accounts";

/// Preferences of this computer (theme, start view), none of an account.
const PREFERENCES: &str = "config.json";

/// The signed-in account, as the server and the sign-in name it.
pub(crate) struct Account<'a> {
    pub id: &'a str,
    pub email: &'a str,
    /// Another address of the same account.
    pub also: &'a str,
}

impl Account<'_> {
    fn is_called(&self, email: &str) -> bool {
        let email = email.trim();
        !email.is_empty()
            && [self.email, self.also]
                .iter()
                .any(|own| own.trim().eq_ignore_ascii_case(email))
    }
}

/// What [`AccountData::settle`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Settled {
    /// Another account's data that was moved away.
    pub put_away: Option<PutAway>,
    /// This account's own data came back, with so many unsynced changes.
    pub returned: Option<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PutAway {
    pub path: PathBuf,
    /// `None`: nothing says whose it is.
    pub email: Option<String>,
    pub unsynced: usize,
}

/// Where a profile keeps the data of its accounts, for one environment.
pub(crate) struct AccountData {
    live: PathBuf,
    shelf: PathBuf,
    /// Whom data that doesn't say so belongs to: the profile's username, as
    /// saved before the current sign-in.
    username: Option<String>,
}

impl AccountData {
    pub(crate) fn of(profile: &ResolvedProfile) -> Self {
        let shelf = profile.root_dir.join(SHELF);
        Self {
            live: profile.data_dir.clone(),
            shelf: shelf.join(profile.environment.label()),
            username: profile.config.username.clone(),
        }
    }

    /// Make `data/<env>` hold `account`'s data. Before the store is opened,
    /// and before anything is pushed or merged.
    pub(crate) fn settle(&self, account: &Account<'_>) -> Result<Settled> {
        if account.id.trim().is_empty() {
            anyhow::bail!("The server didn't say which account this is");
        }
        ensure_private_dir(&self.live)?;
        let state = read_state(&self.live)?.unwrap_or_default();
        let blank = state.owner.is_none() && is_blank(&self.live);
        let ours = state.owner.as_ref().map_or_else(
            || !blank && self.email_of(&state).is_some_and(|e| account.is_called(&e)),
            |owner| owner == account.id,
        );
        let mut mine = self.shelved(account);
        if ours {
            stamp(&self.live, state, account)?;
            // Data of this account in both places: an older version was used
            // in between. Changes that wait on the shelf get their turn once
            // nothing waits here.
            mine = mine.filter(|_| unsynced(&self.live) == 0);
            if mine.as_ref().is_none_or(|m| m.unsynced == 0) {
                return Ok(Settled::default());
            }
        } else if blank && mine.is_none() {
            stamp(&self.live, state, account)?;
            return Ok(Settled::default());
        }

        // An empty directory has nothing to keep.
        let away = if fs::remove_dir(&self.live).is_ok() {
            None
        } else {
            Some(self.put_away()?)
        };
        let returned = if let Some(mine) = mine {
            move_dir(&mine.path, &self.live)?;
            info!("Data of this account is back in {}", self.live.display());
            let state = read_state(&self.live)?.unwrap_or_default();
            stamp(&self.live, state, account)?;
            Some(mine.unsynced)
        } else {
            ensure_private_dir(&self.live)?;
            stamp(&self.live, PersistentSyncState::default(), account)?;
            if let Some(away) = &away {
                copy_preferences(&away.path, &self.live);
            }
            None
        };
        Ok(Settled {
            put_away: away.filter(|_| !ours && !blank),
            returned,
        })
    }

    /// Note whose the data is while the saved username still says so: a
    /// sign-in is about to replace it, and [`Self::settle`] couldn't run.
    pub(crate) fn note_username(&self) -> Result<()> {
        let mut state = read_state(&self.live)?.unwrap_or_default();
        if state.owner.is_some() || state.owner_email.is_some() || is_blank(&self.live) {
            return Ok(());
        }
        // Empty: known to be unknown.
        state.owner_email = Some(self.username.clone().unwrap_or_default());
        write_state(&self.live, &state)
    }

    /// Whose data is here, if that is known and isn't `email`.
    pub(crate) fn someone_elses(&self, email: &str) -> Result<Option<String>> {
        let state = read_state(&self.live)?.unwrap_or_default();
        if state.owner.is_none() && is_blank(&self.live) {
            return Ok(None);
        }
        let owner = self.email_of(&state);
        Ok(owner.filter(|owner| !owner.trim().eq_ignore_ascii_case(email.trim())))
    }

    fn email_of(&self, state: &PersistentSyncState) -> Option<String> {
        let known = state.owner_email.as_ref().or(self.username.as_ref());
        known.filter(|email| !email.trim().is_empty()).cloned()
    }

    /// Move the data here to the shelf.
    fn put_away(&self) -> Result<PutAway> {
        let mut state = read_state(&self.live)?.unwrap_or_default();
        let email = self.email_of(&state);
        if state.owner_email.is_none() {
            state.owner_email.clone_from(&email);
        }
        // Also dates it: of two, the latest is preferred.
        write_state(&self.live, &state)?;
        make_private(&self.live)?;
        // Its parent lists the accounts too.
        for dir in self.shelf.parent().into_iter().chain([&*self.shelf]) {
            ensure_private_dir(dir)?;
        }
        let unsynced = unsynced(&self.live);
        let path = self.free_name(email.as_deref());
        move_dir(&self.live, &path)?;
        info!("Another account's data was moved to {}", path.display());
        Ok(PutAway {
            path,
            email,
            unsynced,
        })
    }

    fn free_name(&self, email: Option<&str>) -> PathBuf {
        let name = folder_name(email);
        let mut path = self.shelf.join(&name);
        let mut n = 2;
        while path.symlink_metadata().is_ok() {
            path = self.shelf.join(format!("{name}-{n}"));
            n += 1;
        }
        path
    }

    /// The data of `account` on the shelf. Of several, the one with unsynced
    /// changes, then the latest.
    fn shelved(&self, account: &Account<'_>) -> Option<Shelved> {
        let entries = fs::read_dir(&self.shelf).ok()?;
        let found = entries.flatten().filter_map(|entry| {
            let path = entry.path();
            let state = read_state(&path)
                .inspect_err(|e| warn!("Left alone: {e:#}"))
                .ok()??;
            if state.owner.is_none() && is_blank(&path) {
                return None;
            }
            let ours = state.owner.as_ref().map_or_else(
                || {
                    let email = state.owner_email.as_deref();
                    email.is_some_and(|email| account.is_called(email))
                },
                |owner| owner == account.id,
            );
            ours.then(|| Shelved {
                unsynced: unsynced(&path),
                since: fs::metadata(state_path(&path))
                    .and_then(|meta| meta.modified())
                    .ok(),
                path,
            })
        });
        found.max_by_key(|s| (s.unsynced > 0, s.since))
    }
}

struct Shelved {
    path: PathBuf,
    unsynced: usize,
    since: Option<SystemTime>,
}

/// Characters every file system takes, and none that leads elsewhere.
fn folder_name(email: Option<&str>) -> String {
    let name: String = email
        .unwrap_or_default()
        .trim()
        .chars()
        .take(100)
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '@' | '.' | '_' | '+' => c,
            _ => '-',
        })
        .collect();
    let name = name.trim_matches(['.', '-']);
    if name.is_empty() {
        "unknown".to_string()
    } else {
        name.to_string()
    }
}

/// Nothing of anybody's: no rows, and no changes that were set aside. A file
/// that can't be read counts as something.
fn is_blank(dir: &Path) -> bool {
    let no_rows = EntityKind::ALL.iter().all(|kind| {
        let path = dir.join(format!("{}.json", kind.as_store_name()));
        match fs::read_to_string(path) {
            Ok(text) => serde_json::from_str::<Vec<serde_json::Value>>(&text)
                .is_ok_and(|rows| rows.is_empty()),
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        }
    });
    no_rows && fs::metadata(dir.join(set_aside::FILE_NAME)).is_err()
}

fn unsynced(dir: &Path) -> usize {
    Store::new_at(dir.to_path_buf()).map_or(1, |store| store.count_needing_sync())
}

fn write_state(dir: &Path, state: &PersistentSyncState) -> Result<()> {
    super::atomic_write_raw(&state_path(dir), state)
}

fn stamp(dir: &Path, mut state: PersistentSyncState, account: &Account<'_>) -> Result<()> {
    let named = (Some(account.id), Some(account.email));
    if (state.owner.as_deref(), state.owner_email.as_deref()) == named {
        return Ok(());
    }
    state.owner = Some(account.id.to_string());
    state.owner_email = Some(account.email.to_string());
    write_state(dir, &state)
}

fn move_dir(from: &Path, to: &Path) -> Result<()> {
    fs::rename(from, to)
        .with_context(|| format!("Failed to move {} to {}", from.display(), to.display()))
}

fn make_private(dir: &Path) -> Result<()> {
    ensure_private_dir(dir)?;
    for entry in fs::read_dir(dir)?.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_file()) {
            set_private_file_permissions(&entry.path())?;
        }
    }
    Ok(())
}

fn copy_preferences(from: &Path, to: &Path) {
    let (from, to) = (from.join(PREFERENCES), to.join(PREFERENCES));
    if let Ok(text) = fs::read(from)
        && let Err(e) = crate::fs_security::write_private_file(&to, text)
    {
        warn!("Preferences not carried over to {}: {e:#}", to.display());
    }
}

#[cfg(test)]
#[path = "accounts_tests.rs"]
mod tests;
