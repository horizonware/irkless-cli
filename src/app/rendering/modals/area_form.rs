//! Area edit form (`InputMode::AreaForm`): name and notes (vim-style editor).
//! Field blocks and the caret come from the task form so the forms look alike.

use edtui::{EditorTheme, EditorView};
use ratatui::{
    layout::{Constraint, Direction, Layout, Margin},
    style::Style,
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use super::task_form::input_cursor_spans;
use crate::app::display::text_cursor::byte_cursor_to_char_index;
use crate::app::{App, AreaFormField};

impl App {
    pub(crate) fn render_area_form_modal(&mut self, f: &mut ratatui::Frame) {
        let Some(mut form) = self.modals.area_form.take() else {
            return;
        };
        let t = self.current_theme;
        let popup = Self::centered_rect_fixed(72, 16, f.area());
        f.render_widget(ratatui::widgets::Clear, popup);
        f.render_widget(
            Block::default()
                .borders(Borders::ALL)
                .title(" \u{F0645} Edit Area ")
                .title_bottom(Line::from(" Tab=next  Enter/Ctrl+S=save  Esc=cancel ").centered())
                .border_style(Style::default().fg(t.accent_hover))
                .style(Style::default().bg(t.bg_app)),
            popup,
        );
        let inner = popup.inner(Margin {
            horizontal: 1,
            vertical: 1,
        });
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(3), Constraint::Min(4)])
            .split(inner);

        let name_active = form.field == AreaFormField::Name;
        let line = if name_active {
            let cursor = byte_cursor_to_char_index(&form.name.text, form.name.cursor);
            Line::from(input_cursor_spans(
                &form.name.text,
                cursor,
                t,
                t.text_primary,
            ))
        } else {
            Line::from(Span::styled(
                form.name.text.clone(),
                Style::default().fg(t.text_primary),
            ))
        };
        let mut name_block = self.task_form_field_block(" Name ", name_active);
        if form.error.is_some() {
            name_block = name_block.border_style(Style::default().fg(t.error));
        }
        f.render_widget(Paragraph::new(line).block(name_block), rows[0]);

        let active = form.field == AreaFormField::Notes;
        let title = if active {
            let mode = match form.notes_state.mode {
                edtui::EditorMode::Normal => "NORMAL",
                edtui::EditorMode::Insert => "INSERT",
                edtui::EditorMode::Visual => "VISUAL",
                edtui::EditorMode::Search => "SEARCH",
            };
            format!(" \u{F09A8} Notes [{mode}] ")
        } else {
            " \u{F09A8} Notes ".to_string()
        };
        let block = self.task_form_field_block(&title, active);
        let notes_inner = block.inner(rows[1]);
        f.render_widget(block, rows[1]);
        let theme = EditorTheme::default()
            .base(Style::default().bg(t.bg_app).fg(t.text_primary))
            .cursor_style(Style::default().bg(t.warning).fg(t.bg_app))
            .selection_style(Style::default().bg(t.bg_selected).fg(t.text_primary))
            .hide_status_line();
        f.render_widget(
            EditorView::new(&mut form.notes_state)
                .theme(theme)
                .wrap(true),
            notes_inner,
        );

        self.modals.area_form = Some(form);
    }
}
