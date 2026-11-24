//! Leap-mode key handler (`InputMode::Leap`). `;`-leap is vim-sneak style:
//! the user types two chars and the overlay jumps to the matching cell.

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::App;

impl App {
    pub(in crate::app::input) fn handle_leap_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.leap_cancel(),
            KeyCode::Backspace => {
                if let Some(ref mut st) = self.modals.leap {
                    st.typed.pop();
                    st.matches.clear();
                    if st.typed.is_empty() {
                        // Back out to Normal but preserve collapsed state
                        self.leap_cancel();
                    }
                }
            }
            KeyCode::Char(c) if c.is_ascii_graphic() => self.leap_push_char(c),
            _ => {} // Ignore modifiers, navigation keys etc.
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, InputMode};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn leap_app() -> App {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.enter_leap_mode();
        app
    }

    #[test]
    fn esc_cancels_leap_and_returns_to_normal() {
        let mut app = leap_app();
        app.handle_leap_key(key(KeyCode::Esc));
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(app.modals.leap.is_none());
    }

    #[test]
    fn ascii_graphic_char_appends_to_typed() {
        let mut app = leap_app();
        app.handle_leap_key(key(KeyCode::Char('a')));
        let st = app.modals.leap.as_ref().expect("leap state still active");
        assert_eq!(st.typed, "a");
    }

    #[test]
    fn non_ascii_graphic_chars_are_ignored() {
        let mut app = leap_app();
        // space is ascii but not graphic — it has the special "is_ascii_graphic"
        // exclusion in stdlib so the handler drops it.
        app.handle_leap_key(key(KeyCode::Char(' ')));
        let st = app.modals.leap.as_ref().expect("leap state still active");
        assert!(st.typed.is_empty(), "space should not be appended");
    }

    #[test]
    fn backspace_with_one_char_cancels_leap() {
        // Popping the last char drops typed to empty → handler exits leap.
        let mut app = leap_app();
        app.handle_leap_key(key(KeyCode::Char('a')));
        app.handle_leap_key(key(KeyCode::Backspace));
        assert!(app.modals.leap.is_none());
        assert!(matches!(app.input_mode, InputMode::Normal));
    }

    #[test]
    fn backspace_to_empty_cancels_leap() {
        let mut app = leap_app();
        app.handle_leap_key(key(KeyCode::Char('a')));
        app.handle_leap_key(key(KeyCode::Backspace));
        // Last backspace empties typed → handler calls leap_cancel.
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(app.modals.leap.is_none());
    }

    #[test]
    fn unrelated_keys_are_noops() {
        let mut app = leap_app();
        app.handle_leap_key(key(KeyCode::Up));
        app.handle_leap_key(key(KeyCode::Enter));
        let st = app.modals.leap.as_ref().expect("leap state still active");
        assert!(st.typed.is_empty());
        assert!(matches!(app.input_mode, InputMode::Leap));
    }
}
