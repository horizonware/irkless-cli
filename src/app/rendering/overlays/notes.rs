//! The notes editor popup (`InputMode::EditingNotes`): a centred `edtui`
//! editor over the task's notes.

use super::super::super::App;

use edtui::{EditorTheme, EditorView};
use ratatui::{
    Frame,
    style::Style,
    widgets::{Block, Borders},
};

impl App {
    /// Render the notes editor as a centred popup.
    pub(crate) fn render_notes_popup(&mut self, f: &mut Frame) {
        let popup_area = Self::centered_rect(80, 60, f.area());
        // The list under it may have moved on.
        let task = self.info.editing.as_ref().map(|edit| edit.title.trim());
        let task = task.filter(|title| !title.is_empty());
        let task = task.map_or_else(String::new, |title| format!(": {title}"));
        let notes_block = Block::default()
            .borders(Borders::ALL)
            .title(format!(" Edit Notes (Ctrl+S=Save, Esc=Cancel){task} "))
            .border_style(Style::default().fg(self.current_theme.warning))
            .style(Style::default().bg(self.current_theme.bg_app));
        let notes_inner = notes_block.inner(popup_area);
        f.render_widget(ratatui::widgets::Clear, popup_area);
        f.render_widget(notes_block, popup_area);
        let theme = EditorTheme::default()
            .base(
                Style::default()
                    .bg(self.current_theme.bg_app)
                    .fg(self.current_theme.text_primary),
            )
            .cursor_style(
                Style::default()
                    .bg(self.current_theme.warning)
                    .fg(self.current_theme.bg_app),
            )
            .selection_style(
                Style::default()
                    .bg(self.current_theme.bg_selected)
                    .fg(self.current_theme.text_primary),
            )
            .hide_status_line();
        let editor = EditorView::new(&mut self.info.notes_state)
            .theme(theme)
            .wrap(true);
        f.render_widget(editor, notes_inner);
    }
}
