//! After a sign-in, and at every start: whose data the profile holds, and
//! whose it should.

use anyhow::{Context, Result};
use std::path::Path;

use crate::api::Client;
use crate::api::token_store::load_auth_session_at;
use crate::core::sanitize::sanitize_line;
use crate::profile::ResolvedProfile;
use crate::store::accounts::{Account, AccountData, PutAway, Settled};

/// The signed-in account, once the profile holds its data.
pub(crate) struct Settlement {
    pub account_id: String,
    /// What the user has to know about it.
    pub notice: Option<String>,
}

/// Ask the server which account `client` is signed in to, and make the
/// profile hold that account's data. On an error nothing may be pushed or
/// merged: the data can be another account's.
pub(crate) async fn settle_account(
    profile: &ResolvedProfile,
    client: &Client,
) -> Result<Settlement> {
    let user = client.get_current_user().await.context(
        "Couldn't check which account this is, so nothing was synced. \
         `irkless --offline` opens the data on this computer if it is this account's",
    )?;
    let signed_in = client.signed_in_email();
    let email = signed_in.as_deref().unwrap_or(&user.email);
    let account = Account {
        id: &user.id,
        email,
        also: &user.email,
    };
    let settled = AccountData::of(profile).settle(&account)?;
    Ok(Settlement {
        notice: notice(&settled, email),
        account_id: user.id,
    })
}

/// Fails if the profile is signed in to one account while its data is still
/// another's. That is so after a sign-in that couldn't reach the server
/// again, until the first sync that can.
pub(crate) fn check_shown_data(profile: &ResolvedProfile) -> Result<()> {
    if profile.is_offline() {
        return Ok(());
    }
    let session = load_auth_session_at(&profile.root_dir, &profile.environment);
    // A damaged sign-in says nothing about the data.
    let Ok(Some(session)) = session else {
        return Ok(());
    };
    let Some(owner) = AccountData::of(profile).someone_elses(&session.email)? else {
        return Ok(());
    };
    anyhow::bail!(
        "The data on this computer belongs to {}, but the profile is signed in as {}. \
         Run `irkless` once with a connection: it sets that data aside and fetches yours",
        sanitize_line(&owner),
        sanitize_line(&session.email)
    )
}

fn notice(settled: &Settled, email: &str) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(away) = &settled.put_away {
        parts.push(put_away_words(away));
    }
    if let Some(unsynced) = settled.returned {
        parts.push(format!(
            "The earlier data of {} is back{}.",
            sanitize_line(email),
            with_unsynced(unsynced)
        ));
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

fn put_away_words(away: &PutAway) -> String {
    let PutAway {
        path,
        email,
        unsynced,
    } = away;
    let (unsynced, path) = (with_unsynced(*unsynced), shown(path));
    match email.as_deref().map(sanitize_line) {
        Some(email) => format!(
            "This profile held the data of {email}{unsynced}. It was set aside unchanged in \
             {path} and comes back when {email} signs in here again."
        ),
        None => format!(
            "This profile held data that couldn't be matched to your account{unsynced}. It was \
             set aside unchanged in {path}."
        ),
    }
}

fn with_unsynced(n: usize) -> String {
    match n {
        0 => String::new(),
        1 => ", with 1 unsynced change".to_string(),
        n => format!(", with {n} unsynced changes"),
    }
}

fn shown(path: &Path) -> String {
    sanitize_line(&path.to_string_lossy())
}
