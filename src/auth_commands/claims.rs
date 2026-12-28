//! The question about data that was last used by the signed-in account, but
//! has nothing in common with it any more (`store::accounts::claims`).

use anyhow::{Result, ensure};
use log::warn;
use std::collections::HashSet;
use std::io::{self, IsTerminal, Write};

use super::own_data::{shown, with_unsynced};
use crate::core::sanitize::sanitize_line;
use crate::store::accounts::{Account, AccountData, Claim, Settled};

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
    let mut told = vec![];
    let mut adopted = None;
    for claim in claims {
        if adopted.is_none() && asking != Asking::Never && confirm(&question(&claim, account.email))
        {
            // The answer may have taken a while.
            let _held = data.hold()?;
            ensure!(!replaced(), SIGNED_IN_ELSEWHERE);
            let left = AccountData::adopt(&claim, account)?;
            adopted = Some((claim, left));
        } else if !claim.live {
            // The data in use is about to be moved, and told about then.
            told.push(stays(&claim));
        }
    }
    let settled = {
        let _held = data.hold()?;
        ensure!(!replaced(), SIGNED_IN_ELSEWHERE);
        data.settle(account, server)?
    };
    if let Some((claim, left)) = adopted {
        told.extend(not_in_use_yet(&claim, left, &settled));
    }
    Ok((settled, told))
}

const SIGNED_IN_ELSEWHERE: &str = "Another irkless window or command has signed this profile in to \
     another account meanwhile, so nothing was changed for this one";

fn question(claim: &Claim, email: &str) -> String {
    let (last, email) = (sanitize_line(&claim.email), sanitize_line(email));
    let whose = format!(
        "There is data on this computer that was last used by {last}{}, but none of its synced \
         items are in your account now.",
        with_unsynced(claim.unsynced)
    );
    format!(
        "\n{whose} That's expected if the account was emptied, or restored from a backup. If \
         not, the data may be someone else's.\n\
         If you use it, what was only ever on this computer is added to {email}. Changes to \
         items that are gone from the account are copied to a file instead.\n\
         Use this data? [y/N] "
    )
}

/// No answer is a no.
pub(super) fn ask(question: &str) -> bool {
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
        "Data last used by {}{}, stays in {}, because none of its synced items are in your \
         account. {ASK_AGAIN}.",
        sanitize_line(&claim.email),
        with_unsynced(claim.unsynced),
        shown(&claim.path)
    )
}

/// Data from the shelf that [`AccountData::settle`] left there.
fn not_in_use_yet(claim: &Claim, left: usize, settled: &Settled) -> Option<String> {
    if claim.live || settled.returned.is_some() {
        return None;
    }
    if left > 0 {
        return Some(format!(
            "The data in {} comes back at the first start after what waits here is synced.",
            shown(&claim.path)
        ));
    }
    let copies = AccountData::copies_in(&claim.path)?;
    Some(format!(
        "Everything in it was a change to an item that is gone. Copies are in {}.",
        shown(&copies)
    ))
}

#[cfg(test)]
#[path = "claims_tests.rs"]
mod tests;
