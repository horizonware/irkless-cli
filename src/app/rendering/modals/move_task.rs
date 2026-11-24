//! Move-task modal: typeahead picker over `App::move_items` (mix of GTD lists,
//! areas, projects, "no project"). Driven by `MoveTask` input mode.

use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Modifier, Style},
    text::Span,
    widgets::{Block, Borders, List, ListItem, Paragraph},
};

use crate::app::App;

impl App {
    pub(crate) fn render_move_modal(&mut self, f: &mut ratatui::Frame) {
        let popup_area = Self::centered_rect(50, 60, f.area());
        self.move_modal.popup_rect = popup_area;
        f.render_widget(ratatui::widgets::Clear, popup_area);

        let t = self.current_theme;
        let popup_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Search input
                Constraint::Min(0),    // Results list
            ])
            .split(popup_area);

        // Search input
        let search_input = Paragraph::new(self.move_modal.search.clone())
            .style(Style::default().fg(t.info).bg(t.bg_app))
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(t.accent_primary))
                    .title(Span::styled(
                        match self.move_modal.for_convert {
                            Some(crate::app::ConvertPick::Promote(_)) => {
                                " Convert to project in… (type to filter, Enter select, Esc cancel) "
                            }
                            Some(crate::app::ConvertPick::Demote(_)) => {
                                " Convert to task in… (type to filter, Enter select, Esc cancel) "
                            }
                            None => {
                                " Move to… (type to filter, ↑↓ navigate, Enter select, Esc cancel) "
                            }
                        },
                        Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
                    ))
                    .style(Style::default().bg(t.bg_app)),
            );
        f.render_widget(search_input, popup_chunks[0]);

        // Build list items
        let list_items: Vec<ListItem> = self
            .move_modal
            .filtered
            .iter()
            .enumerate()
            .map(|(display_i, &item_i)| {
                let sel_style = Style::default().bg(t.bg_surface).fg(t.text_primary);
                self.render_move_target_item(
                    item_i,
                    &self.move_modal.items[item_i],
                    display_i == self.move_modal.selected,
                    sel_style,
                )
            })
            .collect();

        let results_list = List::new(list_items).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(t.accent_primary))
                .title(Span::styled(
                    format!(" {} items ", self.move_modal.filtered.len()),
                    Style::default().fg(t.text_secondary),
                ))
                .style(Style::default().bg(t.bg_app)),
        );
        f.render_widget(results_list, popup_chunks[1]);
    }
}
