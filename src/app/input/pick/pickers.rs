//! Theme-picker + emoji-picker overlay handlers. Both are mode-independent
//! overlays (theme picker activated by `T`, emoji picker by `Ctrl+E` from a
//! text field) and share this submodule so the dispatch from
//! `handle_key`/`handle_mouse_event` stays in one place per overlay.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};

use crate::app::display::text_cursor::insert_str_at;
use crate::app::forms::emoji_picker::EmojiPickerResult;
use crate::app::{App, InputMode, TaskFormField};
use crate::theme;

impl App {
    pub(in crate::app::input) fn handle_theme_picker_mouse(
        &mut self,
        mouse: ratatui::crossterm::event::MouseEvent,
    ) {
        match mouse.kind {
            MouseEventKind::ScrollDown => {
                if self.theme_picker.index < theme::ALL_THEMES.len() - 1 {
                    self.theme_picker.index += 1;
                    self.current_theme = &theme::ALL_THEMES[self.theme_picker.index];
                }
            }
            MouseEventKind::ScrollUp => {
                if self.theme_picker.index > 0 {
                    self.theme_picker.index -= 1;
                    self.current_theme = &theme::ALL_THEMES[self.theme_picker.index];
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.theme_picker.visible = false;
                self.theme_picker.pre_picker = None;
            }
            _ => {}
        }
    }

    pub(in crate::app::input) fn handle_emoji_picker_mouse(
        &mut self,
        mouse: ratatui::crossterm::event::MouseEvent,
    ) {
        if let Some(ref mut picker) = self.modals.emoji_picker {
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    match picker.handle_mouse_click(mouse.column, mouse.row) {
                        EmojiPickerResult::Selected(emoji) => self.insert_selected_emoji(emoji),
                        EmojiPickerResult::Cancelled => {
                            self.input_mode = self
                                .modals
                                .emoji_return_mode
                                .take()
                                .unwrap_or(InputMode::Normal);
                            self.modals.emoji_picker = None;
                        }
                        EmojiPickerResult::Consumed => {}
                    }
                }
                MouseEventKind::ScrollUp => {
                    picker.handle_mouse_scroll(mouse.column, mouse.row, true);
                }
                MouseEventKind::ScrollDown => {
                    picker.handle_mouse_scroll(mouse.column, mouse.row, false);
                }
                _ => {}
            }
        }
    }

    pub(in crate::app::input) fn handle_theme_picker_key(&mut self, key: KeyEvent) -> bool {
        if !self.theme_picker.visible {
            return false;
        }
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                if self.theme_picker.index < theme::ALL_THEMES.len() - 1 {
                    self.theme_picker.index += 1;
                    self.current_theme = &theme::ALL_THEMES[self.theme_picker.index];
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if self.theme_picker.index > 0 {
                    self.theme_picker.index -= 1;
                    self.current_theme = &theme::ALL_THEMES[self.theme_picker.index];
                }
            }
            KeyCode::Enter => {
                self.theme_picker.visible = false;
                self.theme_picker.pre_picker = None;
                self.save_config();
            }
            KeyCode::Esc => {
                if let Some(prev) = self.theme_picker.pre_picker.take() {
                    self.current_theme = prev;
                }
                self.theme_picker.visible = false;
            }
            _ => {}
        }
        true
    }

    pub(in crate::app::input) fn handle_emoji_picker_key(&mut self, key: KeyEvent) -> bool {
        if !matches!(self.input_mode, InputMode::EmojiPicker) {
            return false;
        }
        if let Some(ref mut picker) = self.modals.emoji_picker {
            match picker.handle_key(key) {
                EmojiPickerResult::Selected(emoji) => self.insert_selected_emoji(emoji),
                EmojiPickerResult::Cancelled => {
                    self.input_mode = self
                        .modals
                        .emoji_return_mode
                        .take()
                        .unwrap_or(InputMode::Normal);
                    self.modals.emoji_picker = None;
                }
                EmojiPickerResult::Consumed => {}
            }
        }
        true
    }

    pub(in crate::app::input) fn insert_selected_emoji(&mut self, emoji: String) {
        if let Some(ref return_mode) = self.modals.emoji_return_mode {
            match return_mode {
                InputMode::CreateTask => {
                    if let Some(ref mut form) = self.modals.task_form {
                        match form.active_field {
                            TaskFormField::Title => {
                                form.title_cursor =
                                    insert_str_at(&mut form.title, form.title_cursor, &emoji);
                            }
                            TaskFormField::Tags => {
                                form.tag_input_cursor = insert_str_at(
                                    &mut form.tag_input,
                                    form.tag_input_cursor,
                                    &emoji,
                                );
                                self.update_tag_filter();
                            }
                            TaskFormField::Notes => {
                                for c in emoji.chars() {
                                    let insert_key =
                                        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
                                    form.notes_handler
                                        .on_key_event(insert_key, &mut form.notes_state);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                InputMode::EditingNotes => {
                    for c in emoji.chars() {
                        let insert_key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
                        self.info
                            .notes_handler
                            .on_key_event(insert_key, &mut self.info.notes_state);
                    }
                }
                _ => {}
            }
        }
        self.input_mode = self
            .modals
            .emoji_return_mode
            .take()
            .unwrap_or(InputMode::Normal);
        self.modals.emoji_picker = None;
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::App;
    use crate::theme;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn picker_app() -> App {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.theme_picker.visible = true;
        app.theme_picker.index = 0;
        app.theme_picker.pre_picker = Some(app.current_theme);
        app
    }

    #[test]
    fn theme_picker_key_returns_false_when_picker_not_showing() {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        let handled = app.handle_theme_picker_key(key(KeyCode::Char('j')));
        assert!(!handled, "no-op when picker is hidden");
    }

    #[test]
    fn j_and_down_advance_theme_and_apply_it_live() {
        let mut app = picker_app();
        app.handle_theme_picker_key(key(KeyCode::Char('j')));
        assert_eq!(app.theme_picker.index, 1);
        assert_eq!(app.current_theme.id, theme::ALL_THEMES[1].id);

        app.handle_theme_picker_key(key(KeyCode::Down));
        assert_eq!(app.theme_picker.index, 2);
    }

    #[test]
    fn k_and_up_retreat_theme_and_clamp_at_zero() {
        let mut app = picker_app();
        app.theme_picker.index = 2;
        app.current_theme = &theme::ALL_THEMES[2];

        app.handle_theme_picker_key(key(KeyCode::Char('k')));
        assert_eq!(app.theme_picker.index, 1);

        app.handle_theme_picker_key(key(KeyCode::Up));
        assert_eq!(app.theme_picker.index, 0);

        // Already at 0 — no underflow.
        app.handle_theme_picker_key(key(KeyCode::Up));
        assert_eq!(app.theme_picker.index, 0);
    }

    #[test]
    fn enter_confirms_theme_and_closes_picker() {
        let mut app = picker_app();
        app.handle_theme_picker_key(key(KeyCode::Char('j')));
        let chosen = app.current_theme.id;

        app.handle_theme_picker_key(key(KeyCode::Enter));

        assert!(!app.theme_picker.visible);
        assert!(
            app.theme_picker.pre_picker.is_none(),
            "preview anchor cleared"
        );
        assert_eq!(app.current_theme.id, chosen);
    }

    #[test]
    fn esc_reverts_to_pre_picker_theme_and_closes_picker() {
        let mut app = picker_app();
        let original = app.current_theme.id;
        app.handle_theme_picker_key(key(KeyCode::Char('j')));
        assert_ne!(app.current_theme.id, original);

        app.handle_theme_picker_key(key(KeyCode::Esc));

        assert!(!app.theme_picker.visible);
        assert_eq!(app.current_theme.id, original, "preview reverted");
    }

    #[test]
    fn emoji_picker_key_returns_false_when_not_in_emoji_mode() {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        let handled = app.handle_emoji_picker_key(key(KeyCode::Char('a')));
        assert!(!handled, "no-op outside EmojiPicker mode");
    }
}
