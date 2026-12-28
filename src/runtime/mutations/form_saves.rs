//! What becomes of a saved form when the item it was opened for changed
//! meanwhile, in another window or on another device.

use crate::app::feedback::Feedback;
use crate::app::forms::sent::SentForm;
use crate::app::mutation_outcome::MutationOutcome;
use crate::app::{App, PendingMutation};
use crate::core::entity::EntityKind;
use crate::undo::{EntitySnapshot, UndoOp};

const GONE: &str = "Nothing done: that was deleted meanwhile, elsewhere";
const NOTES_REPLACED: &str =
    "Saved over notes that were changed elsewhere meanwhile. Ctrl+Z brings those back";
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
    if replaced_other_notes(app, &form, target.1) {
        app.undo.feedback = Some(NOTES_REPLACED.to_string());
    } else if is_in_trash(app, target) {
        app.undo.feedback = Some(IN_TRASH.to_string());
    }
}

/// The save wrote notes over ones the user hasn't seen. The undo entry has
/// the row as it was stored, so with those.
fn replaced_other_notes(app: &App, form: &SentForm, id: &str) -> bool {
    let Some((opened, saved)) = form.changed_notes() else {
        return false;
    };
    let Some(entry) = app.undo.history.peek_undo(&app.current_view_key()) else {
        return false;
    };
    let notes = entry.ops.iter().find_map(|op| match op {
        UndoOp::Update { before, after } if before.id() == id => {
            Some((notes_of(before)?.trim(), notes_of(after)?.trim()))
        }
        _ => None,
    });
    notes.is_some_and(|(before, after)| {
        after == saved.trim() && !before.is_empty() && before != opened.trim() && before != after
    })
}

fn notes_of(row: &EntitySnapshot) -> Option<&str> {
    let notes = match row {
        EntitySnapshot::Task(task) => &task.notes,
        EntitySnapshot::Project(project) => &project.description,
        EntitySnapshot::Area(area) => &area.notes,
        EntitySnapshot::Tag(_) | EntitySnapshot::Plan(_) => return None,
    };
    Some(notes.as_deref().unwrap_or_default())
}

fn is_in_trash(app: &App, (kind, id): (EntityKind, &str)) -> bool {
    match kind {
        EntityKind::Tasks => app.data.trashed_tasks.iter().any(|t| t.id == id),
        EntityKind::Projects => app.data.trashed_projects.iter().any(|p| p.id == id),
        _ => false,
    }
}
