//! Forms that were saved, kept until the save is done. If what one was opened
//! for is deleted meanwhile, elsewhere, it opens again with the text in it:
//! that text is written to no other item, and isn't lost.

use super::super::{
    App, AreaFormState, CollectionFormState, InputMode, PendingMutation, ProjectFormState,
    TagFormState, TaskFormState,
};
use crate::core::entity::EntityKind;
use edtui::{EditorEventHandler, EditorState, Lines};

/// The notes editor's text, and what it was opened for.
#[derive(Clone, Debug, Default)]
pub(crate) struct NotesEdit {
    pub task_id: String,
    pub title: String,
    /// The text it was opened with.
    pub opened: String,
    pub text: String,
}

/// A form as it was when it was saved.
#[derive(Clone)]
pub(crate) enum SentForm {
    Notes(NotesEdit),
    Task(Box<TaskFormState>),
    Project(Box<ProjectFormState>),
    Area(Box<AreaFormState>),
    Tag(Box<TagFormState>),
    Collection(Box<CollectionFormState>),
}

impl SentForm {
    /// What it was opened for. `None`: for something new.
    fn target(&self) -> Option<(EntityKind, &str)> {
        Some(match self {
            Self::Notes(edit) => (EntityKind::Tasks, &edit.task_id),
            Self::Task(form) => (EntityKind::Tasks, form.editing_task_id.as_deref()?),
            Self::Project(form) => (EntityKind::Projects, &form.project_id),
            Self::Area(form) => (EntityKind::Areas, &form.area_id),
            Self::Tag(form) => (EntityKind::Tags, form.tag_id.as_deref()?),
            Self::Collection(form) => (EntityKind::Collections, form.editing_id.as_deref()?),
        })
    }

    /// The notes it was opened with and the ones it saves. `None`: it has
    /// none, or they were left alone.
    pub(crate) fn changed_notes(&self) -> Option<(String, String)> {
        let text = |notes: Option<&String>| notes.cloned().unwrap_or_default();
        let (opened, saved) = match self {
            Self::Notes(edit) => (edit.opened.clone(), edit.text.clone()),
            Self::Task(form) => (
                text(form.opened.as_ref()?.notes.as_ref()),
                text(form.to_patch().notes.as_ref()),
            ),
            Self::Project(form) => (
                text(form.opened.as_ref()?.notes.as_ref()),
                form.notes_text(),
            ),
            Self::Area(form) => (
                text(form.opened.as_ref()?.notes.as_ref()),
                form.notes_text(),
            ),
            Self::Tag(_) | Self::Collection(_) => return None,
        };
        (opened.trim() != saved.trim()).then_some((opened, saved))
    }
}

impl PendingMutation {
    /// The item this changes. `None`: a new one, several, or none; or
    /// something the server or the handler looks up itself.
    pub(crate) fn target(&self) -> Option<(EntityKind, &str)> {
        use crate::core::commands::TrashEntity;
        Some(match self {
            Self::EditTask(form) => (EntityKind::Tasks, form.editing_task_id.as_deref()?),
            Self::ToggleCompletion(id)
            | Self::CompleteParent(id, _)
            | Self::MoveToStatusGroup(id, _)
            | Self::ToggleFlag(id)
            | Self::UpdateNotes(id, _)
            | Self::MoveTask(id, _)
            | Self::PromoteTask(id, _)
            | Self::UpdateTaskTags(id, _)
            | Self::SetGtdFlag(id, _)
            | Self::UncompleteLogbook(id)
            | Self::TrashTask(id)
            | Self::PermanentDelete(TrashEntity::Task(id))
            | Self::DeleteHeader(id) => (EntityKind::Tasks, id),
            Self::MarkReviewed(id)
            | Self::EditProject(id, _)
            | Self::CompleteProject(id, _)
            | Self::ReopenProject(id)
            | Self::DemoteProject(id, _)
            | Self::TrashProject(id, _)
            | Self::PermanentDelete(TrashEntity::Project(id)) => (EntityKind::Projects, id),
            Self::EditArea(id, _) | Self::DeleteArea(id, _) => (EntityKind::Areas, id),
            Self::SaveTag(id, _) => (EntityKind::Tags, id.as_deref()?),
            Self::DeleteTag(id) => (EntityKind::Tags, id),
            Self::SaveCollection(data) => (EntityKind::Collections, data.editing_id.as_deref()?),
            _ => return None,
        })
    }
}

impl App {
    /// Keep `form` until its save is done.
    pub(crate) fn keep_sent_form(&mut self, form: SentForm) {
        if form.target().is_some() {
            self.modals.sent_forms.push(form);
        }
    }

    /// The form that `mutation` saves.
    pub(crate) fn take_sent_form(&mut self, mutation: &PendingMutation) -> Option<SentForm> {
        if let PendingMutation::EditTask(form) = mutation {
            return Some(SentForm::Task(Box::new(form.clone())));
        }
        let saves_form = matches!(
            mutation,
            PendingMutation::UpdateNotes(..)
                | PendingMutation::EditProject(..)
                | PendingMutation::EditArea(..)
                | PendingMutation::SaveTag(..)
                | PendingMutation::SaveCollection(_)
        );
        let target = mutation.target().filter(|_| saves_form)?;
        let forms = &mut self.modals.sent_forms;
        let at = forms.iter().position(|f| f.target() == Some(target))?;
        Some(forms.remove(at))
    }

    /// Whether there is still such an item here, in the Trash or not.
    pub(crate) fn is_known(&self, (kind, id): (EntityKind, &str)) -> bool {
        let data = &self.data;
        match kind {
            EntityKind::Tasks => {
                let mut all = data.tasks.iter().chain(&data.trashed_tasks);
                all.any(|row| row.id == id)
            }
            EntityKind::Projects => {
                let mut all = data.projects.iter().chain(&data.trashed_projects);
                all.any(|row| row.id == id)
            }
            EntityKind::Areas => data.areas.iter().any(|row| row.id == id),
            EntityKind::Tags => data.tags.iter().any(|row| row.id == id),
            EntityKind::Collections => data.collections.iter().any(|row| row.id == id),
            EntityKind::Plans => data.plans.iter().any(|row| row.id == id),
        }
    }

    /// Open `form` again: what it was for is gone. Not over something else
    /// that is open: then as soon as that closes. An app that is quitting
    /// stays.
    pub(crate) fn give_form_back(&mut self, form: SentForm) {
        self.modals.forms_to_give_back.push(form);
        self.loop_flags.should_quit = false;
        self.show_form_given_back();
    }

    pub(crate) fn show_form_given_back(&mut self) {
        let is_free = matches!(self.input_mode, InputMode::Normal);
        if !is_free || self.modals.forms_to_give_back.is_empty() {
            return;
        }
        let (what, mode) = match self.modals.forms_to_give_back.remove(0) {
            SentForm::Notes(edit) => {
                self.info.notes_state = EditorState::new(Lines::from(edit.text.as_str()));
                self.info.notes_handler = EditorEventHandler::default();
                self.info.editing = Some(edit);
                ("task", InputMode::EditingNotes)
            }
            SentForm::Task(form) => {
                self.build_location_items();
                self.modals.task_form = Some(*form);
                ("task", InputMode::CreateTask)
            }
            SentForm::Project(form) => {
                self.modals.project_form = Some(*form);
                ("project", InputMode::ProjectForm)
            }
            SentForm::Area(form) => {
                self.modals.area_form = Some(*form);
                ("area", InputMode::AreaForm)
            }
            SentForm::Tag(form) => {
                self.modals.tag_form = Some(*form);
                ("tag", InputMode::TagForm)
            }
            SentForm::Collection(form) => {
                self.modals.collection_form = Some(*form);
                ("collection", InputMode::CollectionForm)
            }
        };
        self.input_mode = mode;
        self.undo.feedback = Some(format!(
            "Not saved: this {what} was deleted elsewhere. Your text is still here to copy"
        ));
    }
}
