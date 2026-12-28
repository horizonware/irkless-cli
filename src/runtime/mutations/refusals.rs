//! Edits that must not be made at all: the account may not write, or the
//! data isn't this window's any more.

use crate::app::mutation_outcome::MutationOutcome;
use crate::app::{App, PendingMutation, STOPPED};

const NOT_DOWNLOADED: &str = "Can't download that: another account signed in on this profile, so \
     this window has stopped. Restart irkless";

/// Whether `mutation` was refused. Nothing is written then, what is on screen
/// is kept, and the status line says why. An automatic sweep the user never
/// asked for is dropped without the notice. Reads still run.
pub(super) fn refused(app: &mut App, mutation: &PendingMutation) -> bool {
    // Another account's data comes first: it would get this write. A lost
    // sign-in to the same account is no reason to refuse one.
    let notice = if !app.sync.look_at_owner() {
        match in_stopped_window(app, mutation) {
            Some(notice) => notice.to_string(),
            None => return false,
        }
    } else if mutation.is_read() {
        return false;
    } else if let Some(notice) = app.sync.account.notice() {
        // A lapsed account (`billing-entitlement-guide`, "Client notes").
        notice
    } else {
        return false;
    };
    let unasked = matches!(
        mutation,
        PendingMutation::AutoLogbook(_) | PendingMutation::ReconcileMissingAttachment(_)
    );
    if !unasked {
        if app.loop_flags.should_quit && matches!(mutation, PendingMutation::SaveAttachment(..)) {
            // The status line of an app that is closing is never read.
            app.attach.exit_notes.push(notice.clone());
        }
        app.apply_outcome(MutationOutcome::notice(notice));
    }
    true
}

/// Why a stopped window doesn't do this. `None`: it does. A file it already
/// has can be opened and saved, but a download needs the sign-in that was
/// replaced.
fn in_stopped_window(app: &App, mutation: &PendingMutation) -> Option<&'static str> {
    match mutation {
        PendingMutation::OpenAttachment(_, attachment)
        | PendingMutation::SaveAttachment(_, attachment, _) => {
            let here = app.cached_file(attachment).is_some()
                || app.attach.files.existing(&attachment.id).is_some();
            (!here).then_some(NOT_DOWNLOADED)
        }
        // The template fetch is a read, but it opens the Repeat editor, and
        // what became of a file is for the account's own data only.
        _ => Some(STOPPED),
    }
}
