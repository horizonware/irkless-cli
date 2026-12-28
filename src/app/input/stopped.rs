//! Forms in a window that has stopped because another account took over its
//! profile (`SyncUi::is_stopped`). None opens: what is typed there could never
//! be saved. One that was open when it happened stays on screen with its text,
//! to be read or copied, until Esc closes it. Keys that move around it still
//! do, except where they would change what is in it.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::forms::follow_up::FollowUpField;
use crate::app::plans::PlanField;
use crate::app::{App, InputMode, QuickAddField, TagFormField};

pub(crate) const STOPPED: &str = "Not saved: another account signed in on this profile, so this \
     window has stopped. Restart irkless";

impl InputMode {
    /// A form, prompt or picker whose result is saved.
    const fn is_form(&self) -> bool {
        match self {
            Self::Normal | Self::Search | Self::Leap | Self::TagJump | Self::AttachmentViewer => {
                false
            }
            Self::EditingNotes
            | Self::CreateTask
            | Self::Capture
            | Self::MoveTask
            | Self::EmojiPicker
            | Self::QuickAdd
            | Self::InlineTagPicker
            | Self::Reorder
            | Self::CreateArea
            | Self::CreateProject
            | Self::CreateHeader
            | Self::CollectionForm
            | Self::ConfirmDelete
            | Self::CompleteParent
            | Self::DeferPrompt
            | Self::PlanPicker
            | Self::PlanCreate
            | Self::ProjectForm
            | Self::TagForm
            | Self::AreaForm
            | Self::CompleteProject
            | Self::AttachPrompt
            | Self::RepeatForm => true,
        }
    }
}

impl App {
    /// Whether `key` only moves around the open form, or closes it.
    fn only_looks(&self, key: &KeyEvent) -> bool {
        // Shift-Tab arrives with its modifier.
        if key.code == KeyCode::BackTab {
            return self.tab_moves();
        }
        key.modifiers.is_empty()
            && match key.code {
                KeyCode::Esc
                | KeyCode::Up
                | KeyCode::Down
                | KeyCode::PageUp
                | KeyCode::PageDown
                | KeyCode::Home
                | KeyCode::End => true,
                KeyCode::Tab => self.tab_moves(),
                KeyCode::Left | KeyCode::Right => self.left_and_right_move(),
                _ => false,
            }
    }

    /// Tab goes to another field, rather than completing a path or a tag.
    const fn tab_moves(&self) -> bool {
        match self.input_mode {
            InputMode::CreateTask
            | InputMode::QuickAdd
            | InputMode::CreateArea
            | InputMode::CreateProject
            | InputMode::ProjectForm
            | InputMode::TagForm
            | InputMode::AreaForm
            | InputMode::PlanCreate
            | InputMode::RepeatForm => true,
            InputMode::CollectionForm => !self.in_collection_picker(),
            _ => false,
        }
    }

    /// Left and Right move in a text, rather than picking another value.
    fn left_and_right_move(&self) -> bool {
        match self.input_mode {
            InputMode::EditingNotes
            | InputMode::Capture
            | InputMode::QuickAdd
            | InputMode::CreateArea
            | InputMode::CreateProject
            | InputMode::CreateHeader
            | InputMode::ProjectForm
            | InputMode::AreaForm => true,
            InputMode::CollectionForm => !self.in_collection_picker(),
            InputMode::CreateTask => {
                let form = self.modals.task_form.as_ref();
                let follow_up = form.and_then(|f| f.follow_up.as_ref()?.editor.as_ref());
                follow_up.is_none_or(|editor| editor.field != FollowUpField::List)
            }
            InputMode::TagForm => {
                let form = self.modals.tag_form.as_ref();
                form.is_some_and(|f| f.field != TagFormField::Swatch)
            }
            InputMode::PlanCreate => {
                let form = self.modals.plan_create.as_ref();
                form.is_some_and(|f| f.field != PlanField::Glyph)
            }
            _ => false,
        }
    }

    const fn in_collection_picker(&self) -> bool {
        matches!(&self.modals.collection_form, Some(form) if form.picker.is_some())
    }

    /// In the text of quick add Tab indents: here it only leaves it.
    fn leave_quick_add_text(&mut self, key: &KeyEvent) -> bool {
        match &mut self.modals.quick_add {
            Some(form)
                if form.active_field == QuickAddField::Text
                    && matches!(key.code, KeyCode::Tab | KeyCode::BackTab) =>
            {
                form.active_field = QuickAddField::Location;
                true
            }
            _ => false,
        }
    }

    /// Run `input` (a key, click or paste) unless it would change or submit a
    /// form of a stopped window, and close again a form that it opened there.
    pub(super) fn with_forms_stopped(
        &mut self,
        key: Option<&KeyEvent>,
        input: impl FnOnce(&mut Self),
    ) {
        let in_form = self.input_mode.is_form();
        if in_form {
            // Submitting closes the form, so look now, not at the next tick.
            self.sync.look_at_owner();
        }
        if in_form && self.sync.is_stopped() {
            let looks = key.filter(|key| self.only_looks(key));
            let Some(key) = looks else {
                self.undo.feedback = Some(STOPPED.to_string());
                return;
            };
            if self.leave_quick_add_text(key) {
                return;
            }
        }
        input(self);
        if !in_form && self.input_mode.is_form() && !self.sync.look_at_owner() {
            self.close_new_form();
        }
    }

    /// Esc is how each form cleans up; one opened from another needs a second.
    fn close_new_form(&mut self) {
        for _ in 0..3 {
            if self.input_mode.is_form() {
                self.dispatch_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
            }
        }
        if self.input_mode.is_form() {
            self.input_mode = InputMode::Normal;
        }
        self.undo.feedback = Some(STOPPED.to_string());
    }
}

#[cfg(test)]
#[path = "stopped_tests.rs"]
mod tests;
