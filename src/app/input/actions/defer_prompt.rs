//! The defer prompt of a move into the Upcoming status group
//! (`cli-gtd-status-grouping` *Moving A Task Into The Upcoming Group*): one
//! line, the natural-language dates capture and the task form read
//! (`tue`, `in 3 days`, ISO). Enter applies a readable date; an empty or
//! unreadable entry shows an inline error; `Esc` writes nothing.

use chrono::Local;
use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::{App, InputMode, PendingMutation};
use crate::core::nl_date::{self, DateInput};
use crate::core::status_groups::GroupMove;

impl App {
    pub(in crate::app::input) fn handle_defer_prompt_key(&mut self, key: KeyEvent) {
        let Some(prompt) = self.modals.defer_prompt.as_mut() else {
            self.input_mode = InputMode::Normal;
            return;
        };
        match key.code {
            KeyCode::Esc => {
                self.modals.defer_prompt = None;
                self.input_mode = InputMode::Normal;
            }
            KeyCode::Enter => match nl_date::interpret(&prompt.input, Local::now().date_naive()) {
                DateInput::Resolved(date) => {
                    let task_id = prompt.task_id.clone();
                    self.modals.defer_prompt = None;
                    self.input_mode = InputMode::Normal;
                    self.enqueue_mutation(PendingMutation::MoveToStatusGroup(
                        task_id,
                        GroupMove::Upcoming(nl_date::to_iso(date)),
                    ));
                }
                DateInput::Empty => prompt.error = Some("Enter a date".to_string()),
                DateInput::Unparsed => {
                    prompt.error = Some(format!("Can't read \"{}\"", prompt.input.trim()));
                }
            },
            KeyCode::Backspace => {
                prompt.input.pop();
                prompt.error = None;
            }
            KeyCode::Char(c) => {
                prompt.input.push(c);
                prompt.error = None;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, DeferPromptState, InputMode, PendingMutation};
    use crate::core::status_groups::GroupMove;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn prompting() -> App {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.modals.defer_prompt = Some(DeferPromptState {
            task_id: "t".to_string(),
            input: String::new(),
            error: None,
        });
        app.input_mode = InputMode::DeferPrompt;
        app
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            app.handle_defer_prompt_key(key(KeyCode::Char(c)));
        }
    }

    /// Spec "Choosing a future date".
    #[test]
    fn a_readable_date_queues_the_upcoming_move() {
        let mut app = prompting();
        type_text(&mut app, "2026-09-22");
        app.handle_defer_prompt_key(key(KeyCode::Enter));
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(matches!(
            app.take_next_mutation(),
            Some(PendingMutation::MoveToStatusGroup(id, GroupMove::Upcoming(date)))
                if id == "t" && date == "2026-09-22"
        ));
    }

    /// Spec "Cancelling the prompt".
    #[test]
    fn esc_writes_nothing() {
        let mut app = prompting();
        type_text(&mut app, "tue");
        app.handle_defer_prompt_key(key(KeyCode::Esc));
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(app.modals.defer_prompt.is_none());
        assert!(!app.has_pending_mutations());
    }

    #[test]
    fn an_empty_or_unreadable_entry_stays_open_with_an_error() {
        let mut app = prompting();
        app.handle_defer_prompt_key(key(KeyCode::Enter));
        assert_eq!(
            app.modals
                .defer_prompt
                .as_ref()
                .and_then(|p| p.error.as_deref()),
            Some("Enter a date")
        );
        type_text(&mut app, "whenever");
        app.handle_defer_prompt_key(key(KeyCode::Enter));
        let prompt = app.modals.defer_prompt.as_ref().expect("still open");
        assert_eq!(prompt.error.as_deref(), Some("Can't read \"whenever\""));
        assert!(!app.has_pending_mutations());
    }
}
