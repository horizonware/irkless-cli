//! Area edit form keys (`InputMode::AreaForm`; `area-notes`). Opened with `e`
//! on a sidebar area. Same keys as the project form: Tab/BackTab between
//! fields, Ctrl-S saves (Enter too, outside Notes), Esc cancels (from the
//! notes editor only in its Normal mode).

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::forms::sent::SentForm;
use crate::app::{App, AreaFormField, AreaFormState, InputMode, PendingMutation};
use crate::core::commands::FormEdit;

impl App {
    pub(crate) fn open_area_form(&mut self, area_id: &str) {
        let Some(area) = self.data.areas.iter().find(|a| a.id == area_id) else {
            return;
        };
        self.modals.area_form = Some(AreaFormState::from_area(area));
        self.input_mode = InputMode::AreaForm;
    }

    pub(in crate::app::input) fn handle_area_form_key(&mut self, key: KeyEvent) {
        let Some(form) = self.modals.area_form.as_mut() else {
            self.input_mode = InputMode::Normal;
            return;
        };
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('s') {
            self.save_area_form();
            return;
        }
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            return form.toggle_field();
        }
        if form.field == AreaFormField::Notes {
            // Esc leaves the form only from the editor's Normal mode.
            if key.code == KeyCode::Esc && form.notes_state.mode == edtui::EditorMode::Normal {
                self.close_area_form();
            } else {
                form.notes_handler.on_key_event(key, &mut form.notes_state);
            }
            return;
        }
        match key.code {
            KeyCode::Esc => self.close_area_form(),
            KeyCode::Enter => self.save_area_form(),
            KeyCode::Char(c) => form.name.insert(c),
            KeyCode::Backspace => form.name.backspace(),
            KeyCode::Left => form.name.left(),
            KeyCode::Right => form.name.right(),
            KeyCode::Home => form.name.home(),
            KeyCode::End => form.name.end(),
            _ => {}
        }
    }

    fn close_area_form(&mut self) {
        self.modals.area_form = None;
        self.input_mode = InputMode::Normal;
    }

    /// Saves, or keeps the form open with the reason on the status line.
    fn save_area_form(&mut self) {
        let Some(form) = self.modals.area_form.as_mut() else {
            return;
        };
        match form.to_patch() {
            Ok(saved) => {
                let id = form.area_id.clone();
                let sent = SentForm::Area(Box::new(form.clone()));
                let opened = form.opened.take();
                self.keep_sent_form(sent);
                self.close_area_form();
                self.enqueue_mutation(PendingMutation::EditArea(id, FormEdit { saved, opened }));
            }
            Err((field, reason)) => {
                form.field = field;
                form.error = Some((field, reason.clone()));
                self.undo.feedback = Some(reason);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, AreaFormField, InputMode, PendingMutation};
    use crate::models::Area;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn app() -> App {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.data.areas = vec![Area {
            id: "a1".to_string(),
            name: "Wrok".to_string(),
            notes: Some("old".to_string()),
            ..Area::default()
        }];
        app
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
    }

    #[test]
    fn edit_name_and_notes_then_save_enqueues_one_edit() {
        let mut app = app();
        app.open_area_form("a1");
        assert!(matches!(app.input_mode, InputMode::AreaForm));
        for _ in 0..4 {
            app.handle_key(key(KeyCode::Backspace));
        }
        type_text(&mut app, "Work ");
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(
            app.modals.area_form.as_ref().unwrap().field,
            AreaFormField::Notes
        );
        // The editor opens in Normal mode: `i` inserts, Esc returns to Normal
        // (and does not close the form).
        type_text(&mut app, "i");
        type_text(&mut app, "new ");
        app.handle_key(key(KeyCode::Esc));
        assert!(
            matches!(app.input_mode, InputMode::AreaForm),
            "Esc → Normal"
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));

        assert!(matches!(app.input_mode, InputMode::Normal));
        let Some(PendingMutation::EditArea(id, edit)) = app.take_next_mutation() else {
            panic!("one EditArea");
        };
        let patch = edit.saved;
        assert!(!app.has_pending_mutations());
        assert_eq!(id, "a1");
        assert_eq!(patch.name, "Work");
        assert_eq!(patch.notes.as_deref(), Some("new old"));
    }

    #[test]
    fn enter_in_name_saves_and_blank_name_stays_open() {
        let mut app = app();
        app.open_area_form("a1");
        for _ in 0..4 {
            app.handle_key(key(KeyCode::Backspace));
        }
        app.handle_key(key(KeyCode::Enter));
        assert!(matches!(app.input_mode, InputMode::AreaForm));
        assert!(!app.has_pending_mutations());
        type_text(&mut app, "Home");
        app.handle_key(key(KeyCode::Enter));
        let Some(PendingMutation::EditArea(_, edit)) = app.take_next_mutation() else {
            panic!("one EditArea");
        };
        let patch = edit.saved;
        assert_eq!(patch.name, "Home");
    }

    #[test]
    fn esc_discards() {
        let mut app = app();
        app.open_area_form("a1");
        type_text(&mut app, "zzz");
        app.handle_key(key(KeyCode::Esc));
        assert!(app.modals.area_form.is_none());
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(!app.has_pending_mutations());
    }
}
