//! Project edit form keys (`InputMode::ProjectForm`; openspec
//! `add-cli-project-area-edit`). Opened with `e` on a sidebar project or
//! Review project; areas have their own form (`area_form.rs`).

use chrono::Local;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::forms::sent::SentForm;
use crate::app::{App, InputMode, PendingMutation, ProjectFormField, ProjectFormState};
use crate::core::commands::FormEdit;

impl App {
    /// Opens the project form for a live project. Logged or trashed projects
    /// are not edited (they are not in the sidebar's live lists).
    pub(crate) fn open_project_form(&mut self, project_id: &str) {
        let Some(project) = self
            .data
            .projects
            .iter()
            .find(|p| p.id == project_id && !p.is_trashed)
        else {
            return;
        };
        self.modals.project_form = Some(ProjectFormState::from_project(project, &self.data.areas));
        self.input_mode = InputMode::ProjectForm;
    }

    pub(in crate::app::input) fn handle_project_form_key(&mut self, key: KeyEvent) {
        let Some(form) = self.modals.project_form.as_mut() else {
            self.input_mode = InputMode::Normal;
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('s') {
            self.save_project_form();
            return;
        }
        match key.code {
            KeyCode::Tab => return form.next_field(),
            KeyCode::BackTab => return form.prev_field(),
            _ => {}
        }
        if form.field == ProjectFormField::Notes {
            // Esc leaves the form only from the editor's Normal mode.
            if key.code == KeyCode::Esc && form.notes_state.mode == edtui::EditorMode::Normal {
                self.close_project_form();
            } else {
                form.notes_handler.on_key_event(key, &mut form.notes_state);
            }
            return;
        }
        match key.code {
            KeyCode::Esc => self.close_project_form(),
            KeyCode::Enter => self.save_project_form(),
            KeyCode::Char(' ') if form.field == ProjectFormField::Flagged => {
                form.flagged = !form.flagged;
            }
            KeyCode::Char(' ') if form.field == ProjectFormField::Someday => {
                form.toggle_someday();
            }
            KeyCode::Up | KeyCode::Char('k') if form.field == ProjectFormField::Area => {
                form.select_area(false);
            }
            KeyCode::Down | KeyCode::Char('j') if form.field == ProjectFormField::Area => {
                form.select_area(true);
            }
            code => {
                if let Some(field) = form.line_field() {
                    match code {
                        KeyCode::Char(c) => field.insert(c),
                        KeyCode::Backspace => field.backspace(),
                        KeyCode::Left => field.left(),
                        KeyCode::Right => field.right(),
                        KeyCode::Home => field.home(),
                        KeyCode::End => field.end(),
                        _ => {}
                    }
                }
            }
        }
    }

    fn close_project_form(&mut self) {
        self.modals.project_form = None;
        self.input_mode = InputMode::Normal;
    }

    /// Saves, or keeps the form open on the field to fix with the reason on
    /// the status line.
    fn save_project_form(&mut self) {
        let Some(form) = self.modals.project_form.as_mut() else {
            return;
        };
        match form.to_patch(Local::now().date_naive()) {
            Ok(saved) => {
                let id = form.project_id.clone();
                let sent = SentForm::Project(Box::new(form.clone()));
                let opened = form.opened.take();
                self.keep_sent_form(sent);
                self.close_project_form();
                self.enqueue_mutation(PendingMutation::EditProject(id, FormEdit { saved, opened }));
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

    use crate::app::{App, InputMode, PendingMutation, ProjectFormField};
    use crate::models::{Area, Project};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn app() -> App {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.data.projects = vec![Project {
            id: "p1".to_string(),
            name: "Website".to_string(),
            ..Project::default()
        }];
        app.data.areas = vec![Area {
            id: "a1".to_string(),
            name: "Wrok".to_string(),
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
    fn edit_flag_and_area_then_save_enqueues_one_edit() {
        let mut app = app();
        app.open_project_form("p1");
        assert!(matches!(app.input_mode, InputMode::ProjectForm));
        // Name → Notes → Start → Due → Flagged
        for _ in 0..4 {
            app.handle_key(key(KeyCode::Tab));
        }
        app.handle_key(key(KeyCode::Char(' ')));
        // Someday → Review → Area
        for _ in 0..3 {
            app.handle_key(key(KeyCode::Tab));
        }
        app.handle_key(key(KeyCode::Char('j')));
        app.handle_key(key(KeyCode::Enter));

        assert!(matches!(app.input_mode, InputMode::Normal));
        let Some(PendingMutation::EditProject(id, edit)) = app.take_next_mutation() else {
            panic!("one EditProject");
        };
        let patch = edit.saved;
        assert!(!app.has_pending_mutations());
        assert_eq!(id, "p1");
        assert!(patch.is_flagged);
        assert_eq!(patch.area_id.as_deref(), Some("a1"));
    }

    #[test]
    fn space_on_someday_toggles_it_and_save_sends_it() {
        let mut app = app();
        app.data.projects[0].start_date = Some("2026-11-01".to_string());
        app.open_project_form("p1");
        // Name → Notes → Start → Due → Flagged → Someday
        for _ in 0..5 {
            app.handle_key(key(KeyCode::Tab));
        }
        assert_eq!(
            app.modals.project_form.as_ref().unwrap().field,
            ProjectFormField::Someday
        );
        app.handle_key(key(KeyCode::Char(' ')));
        app.handle_key(key(KeyCode::Enter));
        let Some(PendingMutation::EditProject(_, edit)) = app.take_next_mutation() else {
            panic!("one EditProject");
        };
        let patch = edit.saved;
        assert!(patch.is_someday_maybe);
        assert_eq!(patch.start_date, None);
    }

    #[test]
    fn unreadable_date_keeps_the_form_open_on_that_field() {
        let mut app = app();
        app.open_project_form("p1");
        for _ in 0..3 {
            app.handle_key(key(KeyCode::Tab));
        }
        type_text(&mut app, "blursday");
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Enter));

        assert!(matches!(app.input_mode, InputMode::ProjectForm));
        let form = app.modals.project_form.as_ref().unwrap();
        assert_eq!(form.field, ProjectFormField::Due);
        assert!(!app.has_pending_mutations());
    }

    #[test]
    fn esc_discards() {
        let mut app = app();
        app.open_project_form("p1");
        type_text(&mut app, "zzz");
        app.handle_key(key(KeyCode::Esc));
        assert!(app.modals.project_form.is_none());
        assert!(!app.has_pending_mutations());
    }
}
