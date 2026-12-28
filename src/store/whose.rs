//! Whose data a directory holds, for data that may predate the `owner` field.
//!
//! The first line that applies decides. It is the same for the data in use
//! and for data that was set aside, so a wrong guess corrects itself once
//! better evidence is there.
//!
//! | # | Evidence | Theirs | Someone else's |
//! |---|---|---|---|
//! | 1 | `owner`, the account id | the same id, whatever the email | another id |
//! | 2 | ids of rows the server has or may have had, against the account's full snapshot | any in common | none in common |
//! | 3 | the email this environment was signed in with | the same | another |
//! | 4 | the profile's username | the same | another |
//! | 5 | nothing of the above, and nothing ever synced | always | – |
//! | 6 | nothing at all | – | always |
//!
//! * Line 2: row ids are unique across accounts on the server. Every row counts
//!   that was synced once, edited or deleted here since or not, or that was
//!   sent without an answer. Only one that never left this computer doesn't; a
//!   cache with nothing but those goes on to line 3. An older version may have signed another account in without
//!   touching the cache, so this comes before the email.
//! * An account whose snapshot had none of the rows is remembered
//!   (`mismatched`), and the signs are kept. Until a snapshot does match, no
//!   sign gives it the data. Only its user can, if both signs name the
//!   account: see [`AccountData::claims`](super::accounts::AccountData::claims).
//!   Those signs only say who signed in last, not who made the rows, so the
//!   user is told that, and a yes leaves an untouched copy of all of it.
//! * If the snapshot can't be had, line 3 decides when the account is locked,
//!   but line 4 doesn't: all environments share the username, and a sign-in
//!   to any of them replaces it. Otherwise it stays undecided, and nothing is
//!   moved, pushed or merged.
//! * Lines 3 and 4 are read from the sync state, where
//!   [`AccountData::note_signs`](super::accounts::AccountData::note_signs)
//!   writes them before a sign-in replaces them.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use super::set_aside;
use crate::core::entity::EntityKind;
use crate::core::sync_metadata::PersistentSyncState;

/// The signed-in account, as the server and the sign-in name it.
pub(crate) struct Account<'a> {
    pub id: &'a str,
    pub email: &'a str,
    /// Another address of the same account.
    pub also: &'a str,
}

impl Account<'_> {
    pub(super) fn is_called(&self, email: &str) -> bool {
        same_email(self.email, email) || same_email(self.also, email)
    }
}

pub(crate) fn same_email(a: &str, b: &str) -> bool {
    !a.trim().is_empty() && a.trim().eq_ignore_ascii_case(b.trim())
}

/// `None` for a missing or blank one.
pub(super) fn known(email: Option<&String>) -> Option<&str> {
    email.map(|e| e.trim()).filter(|e| !e.is_empty())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Verdict {
    Theirs,
    Others,
    /// Line 2 needs the snapshot. Without it: what line 3 says, if anything.
    Ask(Option<bool>),
}

impl Verdict {
    /// With all the evidence there is going to be; `None`: undecided.
    pub(super) const fn settled(self) -> Option<bool> {
        match self {
            Self::Theirs => Some(true),
            Self::Others => Some(false),
            Self::Ask(by_email) => by_email,
        }
    }
}

/// What the rows in a directory tell.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Rows {
    /// Ids of rows the server has or had, or may have had.
    sent: HashSet<String>,
    /// There are rows.
    any: bool,
    /// Not everything here was made here and never sent.
    sent_or_unknown: bool,
    /// Copies of changes the server refused.
    set_aside: bool,
}

impl Rows {
    pub(super) fn of(dir: &Path) -> Self {
        let mut rows = Self {
            set_aside: fs::metadata(dir.join(set_aside::FILE_NAME)).is_ok(),
            ..Self::default()
        };
        for kind in EntityKind::ALL {
            let path = dir.join(format!("{}.json", kind.as_store_name()));
            let text = match fs::read_to_string(path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                read => read.unwrap_or_default(),
            };
            if let Ok(found) = serde_json::from_str::<Vec<serde_json::Value>>(&text) {
                found.iter().for_each(|row| rows.add(row));
            } else {
                // Unreadable counts as something, of unknown origin.
                (rows.any, rows.sent_or_unknown) = (true, true);
            }
        }
        rows
    }

    fn add(&mut self, row: &serde_json::Value) {
        self.any = true;
        let sync = &row["_sync"];
        let never_sent = sync["syncState"].as_str() == Some("new")
            && sync["serverMayHave"].as_bool() != Some(true);
        if !never_sent {
            self.sent_or_unknown = true;
            self.sent.extend(row["id"].as_str().map(str::to_string));
        }
    }

    /// Line 2 has something to compare.
    pub(super) fn can_compare(&self) -> bool {
        !self.sent.is_empty()
    }

    /// Nothing of anybody's.
    pub(super) const fn is_empty(&self) -> bool {
        !self.any && !self.set_aside
    }
}

/// The table above. `server`: the ids in the account's full snapshot.
pub(super) fn judge(
    state: &PersistentSyncState,
    rows: &Rows,
    account: &Account<'_>,
    server: Option<&HashSet<String>>,
) -> Verdict {
    let verdict = |theirs| {
        if theirs {
            Verdict::Theirs
        } else {
            Verdict::Others
        }
    };
    if let Some(owner) = &state.owner {
        return verdict(owner == account.id);
    }
    let by_email = if state.mismatched.iter().any(|id| id == account.id) {
        Some(false)
    } else {
        known(state.owner_email.as_ref()).map(|email| account.is_called(email))
    };
    if rows.can_compare() {
        return server.map_or(Verdict::Ask(by_email), |server| {
            verdict(!rows.sent.is_disjoint(server))
        });
    }
    let by_username = || known(state.last_username.as_ref()).map(|name| account.is_called(name));
    verdict(
        by_email
            .or_else(by_username)
            .unwrap_or_else(|| never_synced(state, rows)),
    )
}

/// The data was never any account's.
pub(super) const fn never_synced(state: &PersistentSyncState, rows: &Rows) -> bool {
    !rows.sent_or_unknown
        && !rows.set_aside
        && state.last_sync_time.is_none()
        && state.last_full_fetch.is_none()
        && state.last_etag.is_none()
}

#[cfg(test)]
#[path = "whose_tests.rs"]
mod tests;
