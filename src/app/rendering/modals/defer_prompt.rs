//! The one-line "Defer until:" prompt of a move into the Upcoming status
//! group. Keys are handled in `input/defer_prompt.rs`.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::app::App;

impl App {
    pub(crate) fn render_defer_prompt(&self, f: &mut ratatui::Frame) {
        let Some(prompt) = self.modals.defer_prompt.as_ref() else {
            return;
        };
        let t = self.current_theme;
        let popup_area = Self::centered_rect_fixed(52, 5, f.area());
        f.render_widget(ratatui::widgets::Clear, popup_area);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                " Move to Upcoming ",
                Style::default()
                    .fg(t.accent_primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_bottom(Line::from(" tue · in 3 days · 2026-10-01   Esc = cancel ").centered())
            .border_style(Style::default().fg(t.accent_primary))
            .style(Style::default().bg(t.bg_app));
        let inner = block.inner(popup_area);
        f.render_widget(block, popup_area);
        let mut lines = vec![Line::from(vec![
            Span::styled("Defer until: ", Style::default().fg(t.text_secondary)),
            Span::styled(
                format!("{}\u{258F}", prompt.input),
                Style::default().fg(t.text_primary),
            ),
        ])];
        if let Some(error) = &prompt.error {
            lines.push(Line::from(Span::styled(
                error.clone(),
                Style::default().fg(t.error),
            )));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }
}
