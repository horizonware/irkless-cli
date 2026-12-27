//! Edits that must not be made at all: the account may not write, or the
//! data isn't this window's any more.

use crate::app::mutation_outcome::MutationOutcome;
use crate::app::{App, PendingMutation, STOPPED};

/// Whether `mutation` was refused. Nothing is written then, what is on screen
/// is kept, and the status line says why. An automatic sweep the user never
/// asked for is dropped without the notice. Reads still run.
pub(super) fn refused(app: &mut App, mutation: &PendingMutation) -> bool {
    // The fetch opens the Repeat editor, and no form opens in a stopped window.
    let only_reads = mutation.is_read() && !matches!(mutation, PendingMutation::FetchTemplateOf(_));
    if only_reads || (mutation.is_read() && app.sync.look_at_owner()) {
        return false;
    }
    // Another account's data comes first: it would get this write. A lost
    // sign-in to the same account is no reason to refuse one.
    let notice = if !app.sync.look_at_owner() {
        STOPPED.to_string()
    } else if let Some(notice) = app.sync.account.notice() {
        // A lapsed account (`billing-entitlement-guide`, "Client notes").
        notice
    } else {
        return false;
    };
    if !matches!(mutation, PendingMutation::AutoLogbook(_)) {
        app.apply_outcome(MutationOutcome::notice(notice));
    }
    true
}
