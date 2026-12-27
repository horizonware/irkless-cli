//! Forms in a window that has stopped because another account took over its
//! profile (`SyncUi::is_stopped`). None opens: what is typed there could never
//! be saved. One that was open when it happened stays on screen with its text,
//! to be read or copied, until Esc closes it.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{App, InputMode};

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

/// Keys that only move around a form or close it.
const fn only_looks(key: &KeyEvent) -> bool {
    matches!(
        key.code,
        KeyCode::Esc
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End
    ) && key.modifiers.is_empty()
}

impl App {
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
        if in_form && self.sync.is_stopped() && !key.is_some_and(only_looks) {
            self.undo.feedback = Some(STOPPED.to_string());
            return;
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
