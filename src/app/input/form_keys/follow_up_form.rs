//! Follow-up editor keys (`cli-task-options` design D6): the sub-modal
//! swallows every key while open. Tab / Shift-Tab / ↑↓ move, Space toggles
//! a switch (and types in text fields), ←/→ cycle the list or move the
//! caret, Enter confirms into the task form's draft, Esc discards.

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::App;

impl App {
    /// Returns `true` when the editor is open (the key is always consumed).
    pub(in crate::app::input) fn follow_up_editor_key(&mut self, key: KeyEvent) -> bool {
        let Some(state) = self
            .modals
            .task_form
            .as_mut()
            .and_then(|f| f.follow_up.as_mut())
            .filter(|s| s.editor.is_some())
        else {
            return false;
        };
        if key.code == KeyCode::Enter {
            if let Err(message) = state.confirm_editor() {
                self.undo.feedback = Some(format!("Follow-up: {message}"));
            }
            return true;
        }
        if key.code == KeyCode::Esc {
            state.editor = None;
            return true;
        }
        let Some(editor) = state.editor.as_mut() else {
            return true;
        };
        match key.code {
            KeyCode::Tab | KeyCode::Down => editor.move_field(true),
            KeyCode::BackTab | KeyCode::Up => editor.move_field(false),
            KeyCode::Left => editor.left_right(false),
            KeyCode::Right => editor.left_right(true),
            KeyCode::Backspace => editor.backspace(),
            KeyCode::Char(' ') if !editor.field.is_text() => editor.toggle(),
            KeyCode::Char(c) if editor.field.is_text() => editor.insert(c),
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, PendingMutation, TaskFormField};
    use crate::core::task_options::{CreateTaskAction, FollowUpList};
    use crate::models::Task;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn press(app: &mut App, codes: &[KeyCode]) {
        for code in codes {
            app.handle_create_task_key(key(*code));
        }
    }

    fn open_form() -> App {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.open_create_task_modal();
        app
    }

    #[test]
    fn the_field_follows_today_and_opens_the_editor() {
        let mut app = open_form();
        let form = app.modals.task_form.as_mut().unwrap();
        form.active_field = TaskFormField::Today;
        press(&mut app, &[KeyCode::Tab]);
        let form = app.modals.task_form.as_ref().unwrap();
        assert!(form.active_field == TaskFormField::FollowUp);
        assert_eq!(form.follow_up.as_ref().unwrap().summary(), "Off");

        press(&mut app, &[KeyCode::Enter]);
        let state = app.modals.task_form.as_ref().unwrap().follow_up.as_ref();
        assert!(state.unwrap().editor.is_some());
        // Keys go to the editor now: Tab moves its field, not the form's.
        press(&mut app, &[KeyCode::Tab]);
        let form = app.modals.task_form.as_ref().unwrap();
        assert!(form.active_field == TaskFormField::FollowUp);
    }

    #[test]
    fn creating_a_task_with_a_follow_up_writes_the_action() {
        let mut app = open_form();
        let form = app.modals.task_form.as_mut().unwrap();
        form.title = "Send proposal".into();
        form.active_field = TaskFormField::FollowUp;
        // On, list → Today → Anytime → Someday → Waiting For, confirm.
        press(
            &mut app,
            &[KeyCode::Char(' '), KeyCode::Char(' '), KeyCode::Tab],
        );
        press(&mut app, &[KeyCode::Right; 4]);
        press(&mut app, &[KeyCode::Tab]);
        press(&mut app, &[KeyCode::Char('!'), KeyCode::Enter]);
        let state = app
            .modals
            .task_form
            .as_ref()
            .unwrap()
            .follow_up
            .as_ref()
            .unwrap();
        assert!(state.editor.is_none());
        assert_eq!(state.summary(), "→ Waiting For · {title}!");

        app.handle_create_task_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        let Some(PendingMutation::CreateTask(form)) = app.take_next_mutation() else {
            panic!("saved");
        };
        let action = form.follow_up.and_then(|s| s.result()).unwrap();
        assert_eq!(action.gtd, FollowUpList::WaitingFor);
        assert_eq!(action.title, "{title}!");
    }

    #[test]
    fn escape_in_the_editor_leaves_the_draft_and_the_form() {
        let mut app = open_form();
        app.modals.task_form.as_mut().unwrap().active_field = TaskFormField::FollowUp;
        press(
            &mut app,
            &[KeyCode::Enter, KeyCode::Char(' '), KeyCode::Esc],
        );
        let form = app.modals.task_form.as_ref().expect("form still open");
        let state = form.follow_up.as_ref().unwrap();
        assert!(state.editor.is_none() && !state.enabled);
    }

    #[test]
    fn an_invalid_follow_up_cannot_be_confirmed() {
        let mut app = open_form();
        app.modals.task_form.as_mut().unwrap().active_field = TaskFormField::FollowUp;
        press(
            &mut app,
            &[
                KeyCode::Enter,
                KeyCode::Char(' '),
                KeyCode::Tab,
                KeyCode::Tab,
            ],
        );
        press(&mut app, &[KeyCode::Backspace; 7]);
        press(&mut app, &[KeyCode::Enter]);
        let state = app
            .modals
            .task_form
            .as_ref()
            .unwrap()
            .follow_up
            .as_ref()
            .unwrap();
        assert!(state.editor.is_some(), "refused");
        assert_eq!(
            app.undo.feedback.as_deref(),
            Some("Follow-up: Title is required")
        );
    }

    #[test]
    fn edit_seeds_the_draft_and_an_untouched_save_sends_no_options() {
        let mut task = Task {
            id: "t".into(),
            title: "T".into(),
            ..Task::default()
        };
        task.set_on_complete_action(Some(&CreateTaskAction {
            gtd: FollowUpList::WaitingFor,
            title: "Chase: {title}".into(),
            ..CreateTaskAction::default()
        }));
        task.options_edited = false;
        let state = crate::app::forms::follow_up::FollowUpState::for_task(Some(&task));
        assert_eq!(state.summary(), "→ Waiting For · Chase: {title}");

        let mut edited = task.clone();
        edited.set_on_complete_action(state.result().as_ref());
        assert!(!edited.options_edited, "no change → options not sent");
        edited.set_on_complete_action(None);
        assert_eq!(edited.options, None, "off → null");
        assert!(edited.options_edited);
    }
}
