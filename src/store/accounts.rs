//! One profile, several accounts: each account's data stays its own.
//!
//! `data/<env>` holds the data of the account that signed in last. When a
//! different one signs in, the whole directory is moved to
//! `other-accounts/<env>/<email>`, and moved back when its account returns.
//! Nothing there is shown, merged, pushed or deleted meanwhile. [`super::whose`]
//! tells whose it is; the folder's name plays no part in that.
//!
//! Each step is one rename, so a crash leaves the data in one place or the
//! other. At worst `data/<env>` is missing or empty; the next settling then
//! puts the right data there, exactly as it would have. The data lock is held
//! over all steps of one decision, so two processes that settle at once do it
//! one after the other, the second on what the first one left.

use anyhow::{Context, Result};
use log::{info, warn};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::owner::{read_state, state_path};
pub(crate) use super::whose::Account;
use super::whose::{Rows, Verdict, judge, known, never_synced, same_email};
use super::{Store, set_aside};
use crate::core::sync_metadata::PersistentSyncState;
use crate::file_lock::{FileLock, Held};
use crate::fs_security::{ensure_private_dir, set_private_file_permissions};
use crate::profile::ResolvedProfile;

mod claims;
mod cut;
pub(crate) use claims::{Adopted, Claim};

pub(crate) const SHELF: &str = "other-accounts";

/// Preferences of this computer (theme, start view), none of an account.
const PREFERENCES: &str = "config.json";

/// What [`AccountData::settle`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Settled {
    /// Another account's data that was moved away.
    pub put_away: Option<PutAway>,
    /// This account's own data came back, with so many unsynced changes.
    pub returned: Option<usize>,
}

/// Whether data may be shown before the account is known.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Shown {
    Yes,
    BelongsTo(String),
    /// A sign-in happened that couldn't be matched to the data yet.
    Unclear,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PutAway {
    pub path: PathBuf,
    /// Whom it comes back to by itself. `None`: nothing says whose it is, or
    /// the row ids contradict what does.
    pub email: Option<String>,
    pub unsynced: usize,
    /// The signed-in account may claim it.
    pub claimable: bool,
}

/// Whether [`AccountData::settle`] needs the ids in the account's snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Question {
    None,
    /// Only to tell whose some of the data set aside is: that can wait.
    Shelf,
    /// To tell whose the data in use is.
    Live,
}

/// Where a profile keeps the data of its accounts, for one environment.
pub(crate) struct AccountData {
    live: PathBuf,
    shelf: PathBuf,
    /// The profile's username, whatever environment set it.
    pub(super) username: Option<String>,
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

    /// One lock for the data here and on the shelf.
    pub(crate) fn hold(&self) -> Result<Held> {
        FileLock::of_data(&self.live).hold()
    }

    /// Write down what tells whose the data is while it is still there: a
    /// sign-in replaces both `session_email`, the email this environment is
    /// signed in with, and the username. Call it before one.
    pub(crate) fn note_signs(&self, session_email: Option<String>) -> Result<()> {
        let _held = self.hold()?;
        let mut state = read_state(&self.live)?.unwrap_or_default();
        if state.owner.is_some() || state.owner_email.is_some() || Rows::of(&self.live).is_empty() {
            return Ok(());
        }
        self.add_signs(&mut state, session_email);
        write_state(&self.live, &state)
    }

    fn add_signs(&self, state: &mut PersistentSyncState, session_email: Option<String>) {
        state.owner_email = Some(session_email.unwrap_or_default());
        state.last_username.clone_from(&self.username);
    }

    /// What [`Self::settle`] needs to know before it can decide.
    pub(crate) fn question(&self, account: &Account<'_>) -> Result<Question> {
        let _held = self.hold()?;
        let state = read_state(&self.live)?.unwrap_or_default();
        let verdict = judge(&state, &Rows::of(&self.live), account, None);
        if matches!(verdict, Verdict::Ask(_)) {
            return Ok(Question::Live);
        }
        let asks = self.on_shelf().iter().any(|(path, state)| {
            // Next to data of this account only unsynced changes matter.
            matches!(
                judge(state, &Rows::of(path), account, None),
                Verdict::Ask(_)
            ) && (verdict != Verdict::Theirs || unsynced(path) > 0)
        });
        Ok(if asks {
            Question::Shelf
        } else {
            Question::None
        })
    }

    /// Make `data/<env>` hold `account`'s data. Before the store is opened,
    /// and before anything is pushed or merged. `server`: the ids in the
    /// account's full snapshot, if [`Self::question`] asked and they could be
    /// had.
    pub(crate) fn settle(
        &self,
        account: &Account<'_>,
        server: Option<&HashSet<String>>,
    ) -> Result<Settled> {
        if account.id.trim().is_empty() {
            anyhow::bail!("The server didn't say which account this is");
        }
        let _held = self.hold()?;
        ensure_private_dir(&self.live)?;
        let state = read_state(&self.live)?.unwrap_or_default();
        let rows = Rows::of(&self.live);
        let blank = state.owner.is_none() && rows.is_empty();
        let verdict = judge(&state, &rows, account, server).settled();
        let ours = !blank
            && verdict.with_context(|| {
                format!(
                    "The server didn't send this account's data, so it isn't clear whether the \
                     data in {} belongs to it. Nothing was changed",
                    self.live.display()
                )
            })?;
        // Told apart by the row ids alone, which the signs may contradict.
        let mismatch = state.owner.is_none() && server.is_some() && rows.can_compare();
        let mut mine = self.shelved(account, server);
        if ours {
            stamp(&self.live, state, account)?;
            // Data of this account in both places: an older version was used
            // in between, or whose it is has only come out now. Changes that
            // wait on the shelf get their turn once nothing waits here.
            mine = mine
                .filter(|m| m.unsynced > 0 && unsynced(&self.live) == 0 && !self.live.is_symlink());
            if mine.is_none() {
                return Ok(Settled::default());
            }
        } else if blank && mine.is_none() {
            stamp(&self.live, state, account)?;
            return Ok(Settled::default());
        }
        if self.live.is_symlink() {
            anyhow::bail!(
                "{} is a link, and data can't be set aside through one. Put the folder it \
                 points to in its place, then try again. Nothing was changed",
                self.live.display()
            );
        }

        // An empty directory has nothing to keep.
        let away = if fs::remove_dir(&self.live).is_ok() {
            None
        } else {
            Some(self.put_away((!ours && mismatch).then_some(account))?)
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

    /// Whether the data here may be shown to whoever is signed in as `email`.
    /// Without the server the ids can't be compared, so this only objects to
    /// what is known to be wrong or was left open by a sign-in.
    pub(crate) fn may_show(&self, email: &str) -> Result<Shown> {
        let _held = self.hold()?;
        let state = read_state(&self.live)?.unwrap_or_default();
        let objection = if let Some(owner) = known(state.owner_email.as_ref()) {
            (!same_email(owner, email)).then(|| Shown::BelongsTo(owner.to_string()))
        } else {
            let was_named =
                known(state.last_username.as_ref()).is_some_and(|u| same_email(u, email));
            (state.owner_email.is_some() && !was_named).then_some(Shown::Unclear)
        };
        let Some(objection) = objection else {
            return Ok(Shown::Yes);
        };
        // The rows come last: every command asks this, and reading them all
        // takes as long as the command itself.
        if state.owner.is_none() {
            let rows = Rows::of(&self.live);
            if rows.is_empty() || never_synced(&state, &rows) {
                return Ok(Shown::Yes);
            }
        }
        Ok(objection)
    }

    /// Move the data here to the shelf. None of it is in `not_of`'s snapshot:
    /// signs that name them are kept, but don't bring it back to them.
    fn put_away(&self, not_of: Option<&Account<'_>>) -> Result<PutAway> {
        let mut state = read_state(&self.live)?.unwrap_or_default();
        if state.owner.is_none() && state.owner_email.is_none() {
            self.add_signs(&mut state, None);
        }
        if let Some(account) = not_of {
            note_mismatch(&mut state, account);
        }
        // Also dates it: of two, the latest is preferred.
        write_state(&self.live, &state)?;
        let email =
            known(state.owner_email.as_ref()).or_else(|| known(state.last_username.as_ref()));
        make_private(&self.live)?;
        // Its parent lists the accounts too.
        for dir in self.shelf.parent().into_iter().chain([&*self.shelf]) {
            ensure_private_dir(dir)?;
        }
        let unsynced = unsynced(&self.live);
        let contradicted = |email: &str| not_of.is_some_and(|a| a.is_called(email));
        let claimable = unsynced > 0 && not_of.is_some_and(|a| claims::both_signs_name(&state, a));
        let path = free_name(&self.shelf, email);
        move_dir(&self.live, &path)?;
        info!("Another account's data was moved to {}", path.display());
        Ok(PutAway {
            path,
            email: email.filter(|e| !contradicted(e)).map(str::to_string),
            unsynced,
            claimable,
        })
    }

    /// Everything on the shelf that can be read.
    fn on_shelf(&self) -> Vec<(PathBuf, PersistentSyncState)> {
        let entries = fs::read_dir(&self.shelf).into_iter().flatten().flatten();
        let read = entries.filter_map(|entry| {
            let path = entry.path();
            let state = read_state(&path).inspect_err(|e| warn!("Left alone: {e:#}"));
            state.ok()?.map(|state| (path, state))
        });
        read.collect()
    }

    /// The data of `account` on the shelf. Of several, the one with unsynced
    /// changes, then one with changes the server refused, then the latest.
    fn shelved(&self, account: &Account<'_>, server: Option<&HashSet<String>>) -> Option<Shelved> {
        let found = self.on_shelf().into_iter().filter_map(|(path, mut state)| {
            let rows = Rows::of(&path);
            if state.owner.is_none() && rows.is_empty() {
                return None;
            }
            let ours = judge(&state, &rows, account, server).settled() == Some(true);
            if !ours
                && state.owner.is_none()
                && server.is_some()
                && rows.can_compare()
                && note_mismatch(&mut state, account)
                && let Err(e) = write_state(&path, &state)
            {
                warn!("That the ids don't match wasn't noted: {e:#}");
            }
            ours.then(|| Shelved {
                unsynced: unsynced(&path),
                refused: path.join(set_aside::FILE_NAME).exists(),
                since: fs::metadata(state_path(&path))
                    .and_then(|meta| meta.modified())
                    .ok(),
                path,
            })
        });
        found.max_by_key(|s| (s.unsynced > 0, s.refused, s.since))
    }
}

struct Shelved {
    path: PathBuf,
    unsynced: usize,
    refused: bool,
    since: Option<SystemTime>,
}

fn free_name(dir: &Path, email: Option<&str>) -> PathBuf {
    let name = folder_name(email);
    let mut path = dir.join(&name);
    let mut n = 2;
    while path.symlink_metadata().is_ok() {
        path = dir.join(format!("{name}-{n}"));
        n += 1;
    }
    path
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

fn unsynced(dir: &Path) -> usize {
    Store::new_at(dir.to_path_buf()).map_or(1, |store| store.count_needing_sync())
}

fn write_state(dir: &Path, state: &PersistentSyncState) -> Result<()> {
    super::write_durably(&state_path(dir), state)
}

/// Whether that is news.
fn note_mismatch(state: &mut PersistentSyncState, account: &Account<'_>) -> bool {
    let known = state.mismatched.iter().any(|id| id == account.id);
    if !known {
        state.mismatched.push(account.id.to_string());
    }
    !known
}

fn stamp(dir: &Path, mut state: PersistentSyncState, account: &Account<'_>) -> Result<()> {
    let named = (Some(account.id), Some(account.email));
    if (state.owner.as_deref(), state.owner_email.as_deref()) == named {
        return Ok(());
    }
    state.last_username = None;
    state.mismatched.clear();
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
