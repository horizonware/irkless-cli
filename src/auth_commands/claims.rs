//! The question about data that was in use when the signed-in account last
//! signed in, but has nothing in common with it (`store::accounts::claims`).

use anyhow::{Result, ensure};
use chrono::{DateTime, Local, NaiveDate};
use log::warn;
use ratatui::crossterm::event;
use ratatui::crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use std::collections::HashSet;
use std::io::{self, IsTerminal, Write};
use std::time::{Duration, Instant};

use super::own_data::{shown, with_unsynced};
use crate::core::sanitize::sanitize_line;
use crate::store::accounts::{Account, AccountData, Adopted, Claim, Settled};

/// Whether the user can be asked, and about what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asking {
    Never,
    /// About data they haven't been told about yet.
    Once,
    /// Also about data they were told about, or said no to.
    Again,
}

impl Asking {
    /// `self` if someone sits at a terminal to answer.
    pub(crate) fn at_terminal(self) -> Self {
        if io::stdin().is_terminal() && io::stdout().is_terminal() {
            self
        } else {
            Self::Never
        }
    }
}

/// [`AccountData::settle`], after asking about what the user has to decide.
/// Also what to tell them about it. `replaced`: whether another process has
/// signed in to another account since; then this one's data must not come
/// back.
pub(super) fn settle_claims(
    data: &AccountData,
    account: &Account<'_>,
    server: Option<&HashSet<String>>,
    asking: Asking,
    replaced: impl Fn() -> bool,
    mut confirm: impl FnMut(&str) -> bool,
) -> Result<(Settled, Vec<String>)> {
    let claims = match server {
        Some(server) => data.claims(account, server, asking == Asking::Again)?,
        None => vec![],
    };
    let mut adopted = None;
    let mut left_there = vec![];
    for claim in claims {
        let asked = adopted.is_none() && asking != Asking::Never;
        if let Some(server) = server.filter(|_| asked)
            && confirm(&question(&claim, account.email))
        {
            // The answer may have taken a while.
            let _held = data.hold()?;
            ensure!(!replaced(), SIGNED_IN_ELSEWHERE);
            let done = data.adopt(&claim, account, server)?;
            adopted = Some((claim, done));
        } else if !claim.live {
            // The data in use is about to be moved, and told about then.
            left_there.push(claim);
        }
    }
    let _held = data.hold()?;
    ensure!(!replaced(), SIGNED_IN_ELSEWHERE);
    if let (Some((taken, _)), Some(server)) = (&adopted, server) {
        // One at a time. Also those they weren't asked about at this start.
        left_there = data.claims(account, server, true)?;
        left_there.retain(|claim| !claim.live && claim.path != taken.path);
    }
    let settled = data.settle(account, server)?;
    let mut told = vec![];
    if let Some((claim, done)) = &adopted {
        told.push(added(claim, done, account.email));
    }
    told.extend(left_there.iter().map(stays));
    Ok((settled, told))
}

const SIGNED_IN_ELSEWHERE: &str = "Another irkless window or command has signed this profile in to \
     another account meanwhile, so nothing was changed for this one";

/// Only what is known: that this account signed in last doesn't mean that the
/// data is its user's, and what is in it could be another's.
fn question(claim: &Claim, email: &str) -> String {
    let email = sanitize_line(email);
    let synced = claim.last_synced.as_deref().and_then(day);
    let synced = synced.map_or_else(String::new, |day| format!(" It last synced on {day}."));
    format!(
        "\nThe data in {}{}, may not be yours.{synced} This account ({email}) was the last to \
         sign in while the data was in use, but none of the data's synced items are in the \
         account.\n\n\
         That's expected if you emptied the account, or restored it from a backup. But if anyone \
         else has used irkless on this computer, the data may be theirs, and Yes adds it to YOUR \
         account, {email}.\n\n\
         Yes adds only what never left this computer, not changes to synced items. A copy of all \
         the data as it is now stays on this computer.\n\
         Use this data? [y/N] ",
        shown(&claim.path),
        with_unsynced(claim.unsynced),
    )
}

/// The local day of a time in either of the forms that are written down.
fn day(time: &str) -> Option<String> {
    let day = DateTime::parse_from_rfc3339(time).map_or_else(
        |_| NaiveDate::parse_from_str(time.get(..10)?, "%Y-%m-%d").ok(),
        |time| Some(time.with_timezone(&Local).date_naive()),
    )?;
    Some(day.format("%-d %B %Y").to_string())
}

/// [`ask_at_terminal`], if what was typed before the question can be told from
/// an answer to it. If not, that's a no.
pub(super) fn ask(question: &str) -> bool {
    match discard_typed() {
        Ok(()) => ask_at_terminal(question),
        Err(e) => {
            warn!("Didn't ask about the data on this computer: {e}");
            false
        }
    }
}

/// Forget what was typed so far. Raw mode also hands over a line that wasn't
/// finished with Enter, which would otherwise begin the answer.
fn discard_typed() -> io::Result<()> {
    enable_raw_mode()?;
    let discarded = read_typed(Instant::now() + Duration::from_secs(2));
    disable_raw_mode()?;
    discarded
}

fn read_typed(latest: Instant) -> io::Result<()> {
    while event::poll(Duration::from_millis(50))? {
        event::read()?;
        if Instant::now() > latest {
            return Err(io::Error::other("the typing didn't stop"));
        }
    }
    Ok(())
}

/// No answer is a no.
fn ask_at_terminal(question: &str) -> bool {
    print!("{question}");
    let mut answer = String::new();
    let read = io::stdout()
        .flush()
        .and_then(|()| io::stdin().read_line(&mut answer));
    if let Err(e) = read {
        warn!("No answer about the data on this computer: {e}");
        return false;
    }
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// For after "set aside in …" and the like.
pub(super) const ASK_AGAIN: &str = "`irkless login` asks whether to use it";

fn stays(claim: &Claim) -> String {
    format!(
        "Other data that may be yours{}, is waiting in {}. None of its synced items are in your \
         account. {ASK_AGAIN}.",
        with_unsynced(claim.unsynced),
        shown(&claim.path)
    )
}

/// After a yes.
fn added(claim: &Claim, done: &Adopted, email: &str) -> String {
    let what = if done.left == 0 {
        let what = match done.loose_headers {
            0 => "changes to synced items",
            n if n >= claim.unsynced => "headers whose project or area is gone",
            _ => "changes to synced items, or headers whose project or area is gone",
        };
        format!("Nothing in that data could be added: all of it was {what}.")
    } else if claim.live || !claim.path.exists() {
        format!(
            "What never left this computer is now part of the data of {}.",
            sanitize_line(email)
        )
    } else {
        format!(
            "The data in {} comes back at the first start after what waits here is synced.",
            shown(&claim.path)
        )
    };
    format!(
        "{what} A copy of all the data as it was is in {}, with any changes the server refused \
         earlier. If the data turns out to be someone else's, that copy has all of it.",
        shown(&done.copy)
    )
}

#[cfg(test)]
#[path = "claims_tests.rs"]
mod tests;
