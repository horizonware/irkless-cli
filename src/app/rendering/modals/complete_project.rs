//! Project completion choice modal: `"<name>" has N open tasks` and the keys
//! (complete all, move open to Trash, cancel). Keys are handled in
//! `input/complete_project.rs`.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::app::App;
use crate::core::project_state::open_tasks;
use crate::emoji::normalize_emoji_for_display;

impl App {
    pub(crate) fn render_complete_project_modal(&self, f: &mut ratatui::Frame) {
        let Some(project_id) = self.modals.complete_project.as_deref() else {
            return;
        };
        let t = self.current_theme;
        let name = self
            .data
            .projects
            .iter()
            .find(|p| p.id == project_id)
            .map_or_else(String::new, |p| normalize_emoji_for_display(&p.name));
        let open = open_tasks(&self.data.tasks, project_id).len();

        let popup_area = Self::centered_rect_fixed(64, 8, f.area());
        f.render_widget(ratatui::widgets::Clear, popup_area);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                "  Complete project ",
                Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
            ))
            .title_bottom(Line::from(" c / t = choose  Esc = cancel ").centered())
            .border_style(Style::default().fg(t.warning))
            .style(Style::default().bg(t.bg_app));
        let inner = block.inner(popup_area);
        f.render_widget(block, popup_area);

        let option = |key: &'static str, label: &'static str| -> Line<'static> {
            Line::from(vec![
                Span::styled(
                    format!("  [{key}] "),
                    Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
                ),
                Span::styled(label, Style::default().fg(t.text_primary)),
            ])
        };
        let lines = vec![
            Line::from(vec![
                Span::styled(
                    format!("\"{name}\""),
                    Style::default()
                        .fg(t.text_primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(" has {open} open task{}", if open == 1 { "" } else { "s" }),
                    Style::default().fg(t.text_secondary),
                ),
            ]),
            Line::from(""),
            option("c", "Complete all tasks"),
            option("t", "Move remaining to Trash"),
            option("Esc", "Cancel"),
        ];
        f.render_widget(Paragraph::new(lines), inner);
    }
}
