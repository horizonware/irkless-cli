//! Keys of the `g t` tag picker (`nav::tag_jump`): `j`/`k` move, `Enter`
//! opens the highlighted tag's view, `Esc` closes. Nothing is written.

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::{App, InputMode};

impl App {
    pub(in crate::app::input) fn handle_tag_jump_key(&mut self, key: KeyEvent) {
        let Some(picker) = self.modals.tag_jump.as_mut() else {
            self.input_mode = InputMode::Normal;
            return;
        };
        let last = picker.entries.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc => {
                self.modals.tag_jump = None;
                self.input_mode = InputMode::Normal;
            }
            KeyCode::Char('j') | KeyCode::Down => picker.selected = (picker.selected + 1).min(last),
            KeyCode::Char('k') | KeyCode::Up => picker.selected = picker.selected.saturating_sub(1),
            KeyCode::Enter => {
                let target = picker.entries.get(picker.selected).map(|e| e.id.clone());
                self.modals.tag_jump = None;
                self.input_mode = InputMode::Normal;
                if let Some(id) = target {
                    self.open_tag_view(&id);
                }
            }
            _ => {}
        }
    }
}
