//! After a sign-in, and at every start: whose data the profile holds, and
//! whose it should.

use anyhow::Result;
use log::warn;
use std::collections::HashSet;
use std::path::Path;

use super::claims::{ASK_AGAIN, Asking, ask, settle_claims};
use crate::api::token_store::load_auth_session_at;
use crate::api::wire::SyncData;
use crate::api::{Client, HttpStatusError, account_refusal};
use crate::core::sanitize::sanitize_line;
use crate::profile::ResolvedProfile;
use crate::store::Store;
use crate::store::accounts::{Account, AccountData, PutAway, Question, Settled, Shown};
use crate::sync::RemoteSyncApi;

/// The signed-in account, once the profile holds its data.
pub(crate) struct Settlement {
    pub account_id: String,
    /// What the user has to know about it.
    pub notice: Option<String>,
}

/// Write down what tells whose the data is, before a sign-in replaces it.
pub(crate) fn note_signs(profile: &ResolvedProfile) -> Result<()> {
    AccountData::of(profile).note_signs(session_email(profile))
}

/// The email this environment is signed in with. A damaged session names
/// nobody.
fn session_email(profile: &ResolvedProfile) -> Option<String> {
    let session = load_auth_session_at(&profile.root_dir, &profile.environment);
    Some(session.ok()??.email)
}

/// Ask the server which account `client` is signed in to, and make the
/// profile hold that account's data. On an error nothing may be pushed or
/// merged: the data can be another account's. [`note_signs`] comes first.
/// `asking`: whether the user can decide what the evidence leaves open.
pub(crate) async fn settle_account(
    profile: &ResolvedProfile,
    client: &Client,
    asking: Asking,
) -> Result<Settlement> {
    let user = client.get_current_user().await.map_err(|e| {
        refused_or(
            e,
            "Couldn't check which account this is, so nothing was synced. \
             `irkless --offline` opens the data on this computer if it is this account's",
        )
    })?;
    let signed_in = client.signed_in_email();
    let email = signed_in.as_deref().unwrap_or(&user.email);
    let account = Account {
        id: &user.id,
        email,
        also: &user.email,
    };
    let data = AccountData::of(profile);
    let snapshot = match data.question(&account)? {
        Question::None => None,
        question => match RemoteSyncApi::fetch_full_snapshot(client).await {
            Ok(snapshot) => Some(snapshot),
            // A locked account's snapshot can't be had however long we wait.
            Err(e) if question == Question::Shelf || account_refusal(&e, true).is_some() => {
                warn!("Whose the older data is was judged without the snapshot: {e:#}");
                None
            }
            Err(e) => {
                return Err(refused_or(
                    e,
                    "Couldn't check whether the data on this computer is this account's, so \
                     nothing was synced or changed",
                ));
            }
        },
    };
    let ids = snapshot.as_ref().map(row_ids);
    let (settled, told) = settle_claims(
        &data,
        &account,
        ids.as_ref(),
        asking.at_terminal(),
        || client.is_replaced(),
        ask,
    )?;
    Ok(Settlement {
        notice: notice(&settled, told, email),
        account_id: user.id,
    })
}

/// `e` with what it means here: `otherwise`, unless the server refused the
/// sign-in, which only signing in again gets past.
fn refused_or(e: anyhow::Error, otherwise: &'static str) -> anyhow::Error {
    let refused = e
        .downcast_ref::<HttpStatusError>()
        .is_some_and(|e| e.status == reqwest::StatusCode::UNAUTHORIZED);
    e.context(if refused {
        "The server doesn't accept this sign-in, so nothing was synced. Run `irkless login` to \
         sign in again; `irkless --offline` opens the data on this computer if it is this \
         account's"
    } else {
        otherwise
    })
}

fn row_ids(snapshot: &SyncData) -> HashSet<String> {
    let tasks = snapshot.tasks.iter().map(|row| &row.id);
    let plans = snapshot.plans.iter().flatten().map(|row| &row.id);
    tasks
        .chain(snapshot.projects.iter().map(|row| &row.id))
        .chain(snapshot.areas.iter().map(|row| &row.id))
        .chain(snapshot.tags.iter().map(|row| &row.id))
        .chain(snapshot.collections.iter().map(|row| &row.id))
        .chain(plans)
        .cloned()
        .collect()
}

/// Open the store without asking the server whose data it is.
pub(crate) fn open_shown_store(profile: &ResolvedProfile) -> Result<Store> {
    // Until it is open, a sign-in elsewhere must not put other data there.
    let _held = AccountData::of(profile).hold()?;
    let email = session_email(profile);
    check_shown_data(profile, email.as_deref())?;
    let store = Store::new_at(profile.data_dir.clone())?;
    // Whose it is for all that is known offline, if no owner is recorded.
    if let Some(email) = email.or_else(|| profile.config.username.clone()) {
        store.expect_owner(email);
    }
    Ok(store)
}

/// Fails if the profile is signed in to one account while its data is still
/// another's, or may be. That is so after a sign-in that couldn't reach the
/// server again, until the first sync that can.
fn check_shown_data(profile: &ResolvedProfile, signed_in: Option<&str>) -> Result<()> {
    if profile.is_offline() {
        return Ok(());
    }
    let Some(email) = signed_in else {
        return Ok(());
    };
    let whose = match AccountData::of(profile).may_show(email)? {
        Shown::Yes => return Ok(()),
        Shown::BelongsTo(owner) => format!("belongs to {}", sanitize_line(&owner)),
        Shown::Unclear => "may be another account's".to_string(),
    };
    let email = sanitize_line(email);
    let way_out = if profile.data_dir.is_symlink() {
        format!(
            "{} is a link, so irkless can't set the data aside. Make a separate profile for \
             {email} with `irkless --new-profile <name>`, and sign in here with the account the \
             data belongs to (`irkless login`)",
            shown(&profile.data_dir)
        )
    } else {
        "Run `irkless` once with a connection: it sorts out whose it is, and sets it aside if it \
         isn't yours"
            .to_string()
    };
    anyhow::bail!(
        "The data on this computer {whose}, but the profile is signed in as {email}. {way_out}"
    )
}

fn notice(settled: &Settled, mut parts: Vec<String>, email: &str) -> Option<String> {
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
        claimable,
    } = away;
    let (unsynced, path) = (with_unsynced(*unsynced), shown(path));
    if *claimable {
        return format!(
            "This profile held data{unsynced}, that may not be yours: none of its synced items \
             are in your account. It was set aside unchanged in {path}. {ASK_AGAIN}."
        );
    }
    match email.as_deref().map(sanitize_line) {
        Some(email) => format!(
            "This profile held the data of {email}{unsynced}. It was set aside unchanged in \
             {path} and comes back when {email} signs in here again."
        ),
        None => format!(
            "This profile held data that couldn't be matched to your account{unsynced}. It was \
             set aside unchanged in {path}. The README says how to get it back."
        ),
    }
}

pub(super) fn with_unsynced(n: usize) -> String {
    match n {
        0 => String::new(),
        1 => ", with 1 unsynced change".to_string(),
        n => format!(", with {n} unsynced changes"),
    }
}

pub(super) fn shown(path: &Path) -> String {
    sanitize_line(&path.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::test_server::{client_for, serve_once};
    use crate::environment::Environment;
    use crate::profile::{ProfileConfig, ProfileMode, profile_data_dir};

    /// What starting up says when `/users/me` answers `status`.
    async fn start_answered(status: &'static str) -> String {
        let (base, server) = serve_once(status, r#"{"error":"no"}"#).await;
        let (client, _auth) = client_for(base);
        let root = tempfile::TempDir::new().unwrap();
        let profile = ResolvedProfile {
            config: ProfileConfig {
                slug: "default".to_string(),
                name: "Default".to_string(),
                mode: ProfileMode::Online,
                environment: Some(Environment::Qa),
                username: None,
            },
            root_dir: root.path().to_path_buf(),
            data_dir: profile_data_dir(root.path(), Environment::Qa),
            environment: Environment::Qa,
        };
        let settled = settle_account(&profile, &client, Asking::Never).await;
        server.await.unwrap();
        format!("{:#}", settled.err().unwrap())
    }

    #[tokio::test]
    async fn a_start_with_a_refused_sign_in_says_to_sign_in_again() {
        let said = start_answered("401 Unauthorized").await;
        assert!(said.contains("irkless login"), "{said}");
        assert!(said.contains("irkless --offline"), "{said}");
    }

    #[tokio::test]
    async fn a_start_that_fails_otherwise_does_not() {
        let said = start_answered("503 Service Unavailable").await;
        assert!(!said.contains("irkless login"), "{said}");
        assert!(said.contains("irkless --offline"), "{said}");
    }
}
