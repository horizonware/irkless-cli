//! The search popup (`InputMode::Search`): the query line plus the ranked
//! result list.

use super::super::super::{App, SearchResult, SidebarItem};
use crate::app::display::text_cursor::byte_cursor_to_char_index;
use crate::emoji::normalize_emoji_for_display;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
};

impl App {
    /// Render the search popup — query box on top, results below.
    pub(crate) fn render_search_popup(&mut self, f: &mut Frame) {
        // Size the popup in rows, not as a percentage of the screen: the query
        // block is 3 rows, the results block spends 2 rows on its borders, and
        // every result needs a row of its own. Sizing by percentage used to
        // clip results on any terminal that wasn't ~33 rows tall.
        const INPUT_ROWS: u16 = 3;
        const RESULT_BORDERS: u16 = 2;
        const MIN_POPUP_ROWS: u16 = 6;

        let frame = f.area();
        let result_rows = u16::try_from(self.search.results.len()).unwrap_or(u16::MAX);
        let popup_rows = result_rows
            .saturating_add(INPUT_ROWS + RESULT_BORDERS)
            .max(MIN_POPUP_ROWS)
            .min(frame.height);
        let popup_width = u16::try_from(u32::from(frame.width) * 60 / 100).unwrap_or(frame.width);
        let popup_area = Self::centered_rect_fixed(popup_width, popup_rows, frame);

        // Clear area behind popup
        f.render_widget(ratatui::widgets::Clear, popup_area);

        // Split popup into search box and results
        let popup_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Search input
                Constraint::Min(0),    // Results
            ])
            .split(popup_area);

        // Search input with block cursor
        // Byte cursor → char index for the char walk below.
        let cursor = byte_cursor_to_char_index(&self.search.query, self.search.cursor);
        let before: String = self.search.query.chars().take(cursor).collect();
        let cursor_ch: String = self
            .search
            .query
            .chars()
            .nth(cursor)
            .map_or(" ".to_string(), |c| c.to_string());
        let after: String = self.search.query.chars().skip(cursor + 1).collect();
        let search_line = Line::from(vec![
            Span::styled("/", Style::default().fg(self.current_theme.info)),
            Span::styled(before, Style::default().fg(self.current_theme.info)),
            Span::styled(
                cursor_ch,
                Style::default()
                    .bg(self.current_theme.warning)
                    .fg(self.current_theme.bg_app),
            ),
            Span::styled(after, Style::default().fg(self.current_theme.info)),
        ]);
        let t = self.current_theme;
        let search_input = Paragraph::new(search_line).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(t.accent_primary))
                .title(Span::styled(
                    " Search (↑↓ navigate, Enter select, Esc cancel) ",
                    Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
                ))
                .style(Style::default().bg(t.bg_app)),
        );
        f.render_widget(search_input, popup_chunks[0]);

        // Search results
        let result_items: Vec<ListItem> = self
            .search
            .results
            .iter()
            .enumerate()
            .map(|(i, result)| {
                let (icon, name, type_label) = match result {
                    SearchResult::View(item) => {
                        let (icon, label) = match item {
                            SidebarItem::Inbox => ("\u{F01FC}", "Inbox"),
                            SidebarItem::Today => ("\u{F00ED}", "Today"),
                            SidebarItem::Scheduled => ("\u{F00E4}", "Upcoming"),
                            SidebarItem::Anytime => ("\u{F054B}", "Anytime"),
                            SidebarItem::SomedayMaybe => ("\u{F0543}", "Someday / Maybe"),
                            SidebarItem::WaitingFor => ("\u{F03E4}", "Waiting For"),
                            SidebarItem::Delegated => ("\u{F0004}", "Delegated"),
                            _ => ("\u{F024B}", "View"),
                        };
                        (icon, label.to_string(), "view")
                    }
                    SearchResult::Task(t) => {
                        let status = if t.is_completed {
                            "\u{F0134}"
                        } else {
                            "\u{F0130}"
                        };
                        (status, t.title.clone(), "task")
                    }
                    SearchResult::Project(p) => {
                        ("\u{F024B}", normalize_emoji_for_display(&p.name), "project")
                    } // nf-md-folder
                    SearchResult::Area(a) => {
                        ("\u{F015}", normalize_emoji_for_display(&a.name), "area")
                    } // nf-fa-home
                    SearchResult::Tag(t) => ("\u{F02B}", t.name.clone(), "tag"),
                    SearchResult::TrashedTask(t) => ("\u{F01B4}", t.title.clone(), "Trashed task"),
                    SearchResult::TrashedProject(p) => (
                        "\u{F01B4}",
                        normalize_emoji_for_display(&p.name),
                        "Trashed project",
                    ),
                };
                let is_trashed = matches!(
                    result,
                    SearchResult::TrashedTask(_) | SearchResult::TrashedProject(_)
                );
                let text = if is_trashed {
                    self.current_theme.text_tertiary
                } else {
                    self.current_theme.text_primary
                };

                let style = if i == self.search.selected {
                    Style::default().bg(self.current_theme.bg_surface).fg(text)
                } else {
                    Style::default().fg(text)
                };

                ListItem::new(Line::from(vec![
                    Span::raw(format!(" {icon} ")),
                    Span::styled(name, style),
                    Span::styled(
                        format!(" ({type_label})"),
                        Style::default().fg(self.current_theme.text_tertiary),
                    ),
                ]))
                .style(style)
            })
            .collect();

        let results_list = List::new(result_items).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(t.accent_primary))
                .title(Span::styled(
                    format!(" {} results ", self.search.results.len()),
                    Style::default().fg(t.text_secondary),
                ))
                .style(Style::default().bg(t.bg_app)),
        );
        // Stateful so the list scrolls to keep the selection on screen — a
        // plain `List` never scrolls, leaving the highlighted row invisible
        // (but still selectable) once the results outgrow the popup.
        let mut list_state = ListState::default();
        if !self.search.results.is_empty() {
            list_state.select(Some(
                self.search.selected.min(self.search.results.len() - 1),
            ));
        }
        f.render_stateful_widget(results_list, popup_chunks[1], &mut list_state);
    }
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use crate::models::{Area, Project};
    use ratatui::{Terminal, backend::TestBackend};

    fn app_with(query: &str) -> App {
        let mut app = App::new(
            vec![Area {
                id: "a1".to_string(),
                name: "Holidays & Outings".to_string(),
                ..Area::default()
            }],
            vec![Project {
                id: "p1".to_string(),
                name: "Summer Outing with Da Lads".to_string(),
                area_id: Some("a1".to_string()),
                ..Project::default()
            }],
            vec![],
            vec![],
            None,
        );
        app.search.query = query.to_string();
        app.update_search_results();
        app
    }

    fn rendered(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|f| app.render_search_popup(f))
            .expect("draw search popup");
        terminal
            .backend()
            .buffer()
            .content()
            .chunks(width as usize)
            .map(|row| {
                row.iter()
                    .map(ratatui::buffer::Cell::symbol)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Two matches used to collapse to one visible row: the popup height was a
    /// *percentage* of the screen derived from the result count, with a floor
    /// that made 0/1/2 results the same size. The hidden row stayed selectable.
    #[test]
    fn every_result_is_visible_at_any_terminal_size() {
        let mut app = app_with("outin");
        assert_eq!(app.search.results.len(), 2);

        for height in [12u16, 24, 33, 44, 60] {
            let screen = rendered(&mut app, 120, height);
            assert!(
                screen.contains("Summer Outing with Da Lads"),
                "project result missing at height {height}:\n{screen}"
            );
            assert!(
                screen.contains("Holidays & Outings"),
                "area result missing at height {height}:\n{screen}"
            );
        }
    }

    /// More results than the popup can show: the list must scroll so the
    /// selected row is on screen, rather than selecting something invisible.
    #[test]
    fn selection_beyond_the_visible_window_scrolls_into_view() {
        let projects: Vec<Project> = (0..30)
            .map(|i| Project {
                id: format!("p{i}"),
                name: format!("Outing number {i:02}"),
                ..Project::default()
            })
            .collect();
        let mut app = App::new(vec![], projects, vec![], vec![], None);
        app.search.query = "outing number".to_string();
        app.update_search_results();
        // The result list is capped upstream; take whatever the cap allows.
        let last = app.search.results.len() - 1;
        assert!(last >= 10, "expected a long result list, got {}", last + 1);

        app.search.selected = last;
        let screen = rendered(&mut app, 120, 14);
        assert!(
            screen.contains(&format!("Outing number {last:02}")),
            "selected result not scrolled into view:\n{screen}"
        );
    }
}
