//! Keys of the Repeat editor (`add-cli-repeat-rules`, `InputMode::RepeatForm`).
//!
//! `Tab`/`Shift-Tab`/`Down`/`Up` move between fields; `Left`/`Right` change
//! the field's choice; digits edit numbers; the first field takes free text.
//! `Enter` saves (nothing is sent when nothing changed), `Ctrl-X` asks to
//! stop repeating (then `y`/`Enter` confirms, anything else backs out), `Esc`
//! cancels.

use chrono::Local;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::App;

impl App {
    pub(in crate::app::input) fn handle_repeat_form_key(&mut self, key: KeyEvent) {
        let Some(form) = self.repeat.form.as_mut() else {
            self.input_mode = crate::app::InputMode::Normal;
            return;
        };
        let today = Local::now().date_naive();
        if form.confirm_stop {
            match key.code {
                KeyCode::Char('y' | 'Y') | KeyCode::Enter => self.confirm_stop_repeating(),
                _ => form.confirm_stop = false,
            }
            return;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.cancel_repeat_form(),
            KeyCode::Enter => self.submit_repeat_form(),
            KeyCode::Char('x') if ctrl => {
                if form.repeats() {
                    form.confirm_stop = true;
                } else {
                    form.error = Some("This task doesn't repeat".to_string());
                }
            }
            KeyCode::Tab | KeyCode::Down => form.move_field(1),
            KeyCode::BackTab | KeyCode::Up => form.move_field(-1),
            KeyCode::Left => form.nudge(-1, today),
            KeyCode::Right => form.nudge(1, today),
            KeyCode::Backspace => form.backspace(today),
            KeyCode::Char(c) if !ctrl => form.type_char(c, today),
            _ => {}
        }
    }
}
