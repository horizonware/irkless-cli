//! Notes-editor key handler (`InputMode::EditingNotes`). Wraps the edtui
//! vim-style editor and adds Ctrl+S to save + Ctrl+E to open the emoji picker.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::forms::emoji_picker::EmojiPickerState;
use crate::app::forms::sent::SentForm;
use crate::app::{App, InputMode, PendingMutation};

impl App {
    pub(in crate::app::input) fn handle_editing_notes_key(&mut self, key: KeyEvent) {
        use edtui::EditorMode;
        match key.code {
            KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                // Ctrl+E opens emoji picker
                self.modals.emoji_return_mode = Some(InputMode::EditingNotes);
                self.modals.emoji_picker = Some(EmojiPickerState::new());
                self.input_mode = InputMode::EmojiPicker;
            }
            KeyCode::Char('s') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                // Save notes with Ctrl+S
                // For the task it was opened for, whatever is selected now.
                if let Some(mut edit) = self.info.editing.take() {
                    edit.text = self.info.notes_text();
                    // Unchanged, they may still have been changed elsewhere.
                    if edit.opened != edit.text {
                        self.enqueue_mutation(PendingMutation::UpdateNotes(
                            edit.task_id.clone(),
                            edit.text.clone(),
                        ));
                        self.keep_sent_form(SentForm::Notes(edit));
                    }
                }
                self.input_mode = InputMode::Normal;
            }
            KeyCode::Esc => {
                if self.info.notes_state.mode == EditorMode::Insert {
                    // Exit insert mode first — forward to edtui.
                    self.info
                        .notes_handler
                        .on_key_event(key, &mut self.info.notes_state);
                } else {
                    // In normal mode, cancel editing
                    self.info.editing = None;
                    self.input_mode = InputMode::Normal;
                }
            }
            _ => {
                self.info
                    .notes_handler
                    .on_key_event(key, &mut self.info.notes_state);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::forms::sent::NotesEdit;
    use crate::app::{App, InputMode, PendingMutation};
    use crate::models::Task;

    fn key(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    fn notes_app() -> App {
        let mut app = App::new(
            vec![],
            vec![],
            vec![Task {
                id: "t1".to_string(),
                title: "task".to_string(),
                is_in_inbox: true,
                ..Task::default()
            }],
            vec![],
            None,
        );
        app.task_list.state.select(Some(0));
        app.input_mode = InputMode::EditingNotes;
        app.info.editing = Some(NotesEdit {
            task_id: "t1".to_string(),
            opened: "as they were".to_string(),
            ..NotesEdit::default()
        });
        app
    }

    #[test]
    fn esc_in_normal_editor_mode_exits_to_normal_input_mode() {
        let mut app = notes_app();
        // editor starts in Normal mode by default — Esc should exit.
        app.handle_editing_notes_key(key(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(app.input_mode, InputMode::Normal));
    }

    #[test]
    fn ctrl_s_enqueues_update_notes_mutation_and_returns_to_normal() {
        let mut app = notes_app();
        app.handle_editing_notes_key(key(KeyCode::Char('s'), KeyModifiers::CONTROL));

        assert!(matches!(app.input_mode, InputMode::Normal));
        let m = app.take_next_mutation().expect("UpdateNotes queued");
        assert!(matches!(m, PendingMutation::UpdateNotes(ref id, _) if id == "t1"));
    }

    #[test]
    fn notes_left_as_they_were_are_not_saved() {
        let mut app = notes_app();
        app.info.editing.as_mut().unwrap().opened = app.info.notes_text();
        app.handle_editing_notes_key(key(KeyCode::Char('s'), KeyModifiers::CONTROL));
        assert!(app.take_next_mutation().is_none());
    }

    #[test]
    fn ctrl_e_opens_emoji_picker_with_return_to_editing_notes() {
        let mut app = notes_app();
        app.handle_editing_notes_key(key(KeyCode::Char('e'), KeyModifiers::CONTROL));

        assert!(matches!(app.input_mode, InputMode::EmojiPicker));
        assert!(matches!(
            app.modals.emoji_return_mode,
            Some(InputMode::EditingNotes)
        ));
        assert!(app.modals.emoji_picker.is_some());
    }
}
