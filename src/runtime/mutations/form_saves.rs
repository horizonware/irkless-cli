//! What becomes of a saved form when the item it was opened for changed
//! meanwhile, in another window or on another device.

use crate::app::feedback::Feedback;
use crate::app::forms::sent::SentForm;
use crate::app::mutation_outcome::MutationOutcome;
use crate::app::{App, PendingMutation};
use crate::core::entity::EntityKind;

const GONE: &str = "Nothing done: that was deleted meanwhile, elsewhere";
const IN_TRASH: &str = "Saved, but this was moved to the Trash meanwhile";

/// `mutation` is for something that is gone: whether that was so. A form
/// comes back with its text; anything else says that nothing was done.
pub(super) fn is_for_nothing(
    app: &mut App,
    mutation: &PendingMutation,
    form: Option<&SentForm>,
) -> bool {
    if mutation.target().is_none_or(|target| app.is_known(target)) {
        return false;
    }
    match form {
        Some(form) => app.give_form_back(form.clone()),
        None => app.apply_outcome(MutationOutcome {
            feedback: Some(Feedback::Gone(GONE.to_string())),
            ..MutationOutcome::default()
        }),
    }
    true
}

/// The save of `form`, for `target`, has run.
pub(super) fn done(app: &mut App, form: SentForm, target: (EntityKind, &str)) {
    if !app.is_known(target) {
        app.give_form_back(form);
        return;
    }
    if is_in_trash(app, target) {
        app.undo.feedback = Some(IN_TRASH.to_string());
    }
}

fn is_in_trash(app: &App, (kind, id): (EntityKind, &str)) -> bool {
    match kind {
        EntityKind::Tasks => app.data.trashed_tasks.iter().any(|t| t.id == id),
        EntityKind::Projects => app.data.trashed_projects.iter().any(|p| p.id == id),
        _ => false,
    }
}
