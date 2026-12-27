//! Global-search key handler (`InputMode::Search`). Typeahead over the
//! entity index; Enter navigates to the selected result.

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::display::text_cursor::{
    delete_char_before, floor_char_boundary, next_char_boundary, prev_char_boundary,
};
use crate::app::{App, InputMode};

impl App {
    pub(in crate::app::input) fn handle_search_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Enter => {
                // Navigate to selected result
                if let Some(result) = self.search.results.get(self.search.selected) {
                    self.navigate_to_search_result(result.clone());
                }
                self.input_mode = InputMode::Normal;
                self.search.query.clear();
                self.search.cursor = 0;
                self.search.results.clear();
            }
            KeyCode::Esc => {
                self.input_mode = InputMode::Normal;
                self.search.query.clear();
                self.search.cursor = 0;
                self.search.results.clear();
            }
            KeyCode::Down => {
                if !self.search.results.is_empty() {
                    self.search.selected =
                        (self.search.selected + 1).min(self.search.results.len() - 1);
                }
            }
            KeyCode::Up => {
                self.search.selected = self.search.selected.saturating_sub(1);
            }
            // `cursor` is a byte offset on a char boundary (`text_cursor`).
            KeyCode::Left => {
                self.search.cursor = prev_char_boundary(&self.search.query, self.search.cursor);
            }
            KeyCode::Right => {
                self.search.cursor = next_char_boundary(&self.search.query, self.search.cursor);
            }
            KeyCode::Home => {
                self.search.cursor = 0;
            }
            KeyCode::End => {
                self.search.cursor = self.search.query.len();
            }
            KeyCode::Char(c) => {
                let at = floor_char_boundary(&self.search.query, self.search.cursor);
                self.search.query.insert(at, c);
                self.search.cursor = at + c.len_utf8();
                self.update_search_results();
            }
            KeyCode::Backspace => {
                if self.search.cursor > 0 {
                    let at = floor_char_boundary(&self.search.query, self.search.cursor);
                    self.search.cursor = delete_char_before(&mut self.search.query, at);
                    self.update_search_results();
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, InputMode, SearchResult, SidebarItem};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn search_app() -> App {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.input_mode = InputMode::Search;
        app
    }

    #[test]
    fn left_and_right_move_cursor_within_query() {
        let mut app = search_app();
        app.search.query = "abc".to_string();
        app.search.cursor = 3;

        app.handle_search_key(key(KeyCode::Left));
        assert_eq!(app.search.cursor, 2);
        app.handle_search_key(key(KeyCode::Left));
        app.handle_search_key(key(KeyCode::Left));
        app.handle_search_key(key(KeyCode::Left));
        assert_eq!(app.search.cursor, 0, "clamps at zero");

        app.handle_search_key(key(KeyCode::Right));
        assert_eq!(app.search.cursor, 1);
    }

    #[test]
    fn home_and_end_jump_to_query_extremes() {
        let mut app = search_app();
        app.search.query = "hello".to_string();
        app.search.cursor = 2;

        app.handle_search_key(key(KeyCode::Home));
        assert_eq!(app.search.cursor, 0);
        app.handle_search_key(key(KeyCode::End));
        assert_eq!(app.search.cursor, 5);
    }

    #[test]
    fn enter_with_no_results_returns_to_normal_without_navigating() {
        let mut app = search_app();
        app.search.results = vec![]; // no results
        app.handle_search_key(key(KeyCode::Enter));
        assert!(matches!(app.input_mode, InputMode::Normal));
    }

    #[test]
    fn enter_with_results_navigates_to_selected_view() {
        let mut app = search_app();
        app.search.results = vec![SearchResult::View(SidebarItem::Inbox)];
        app.search.selected = 0;

        app.handle_search_key(key(KeyCode::Enter));

        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(app.search.query.is_empty(), "query cleared on commit");
        // Sidebar landed on Inbox.
        assert!(matches!(
            app.sidebar.items.get(app.sidebar.index),
            Some(SidebarItem::Inbox)
        ));
    }
}
