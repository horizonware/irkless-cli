//! Emoji picker modal for terminal UI.
//!
//! Provides a searchable grid of emoji organised by Unicode category,
//! triggered via Ctrl+E in text input contexts. Uses the `emojis` crate
//! for data (names, groups, shortcodes).

use emojis::{Emoji, Group};
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};
use std::time::Instant;

/// Groups with representative emoji and display name for tab display
const GROUP_TABS: &[(Group, &str, &str)] = &[
    (Group::SmileysAndEmotion, "😀", "Smileys"),
    (Group::PeopleAndBody, "👋", "People"),
    (Group::AnimalsAndNature, "🐻", "Nature"),
    (Group::FoodAndDrink, "🍔", "Food"),
    (Group::TravelAndPlaces, "✈️", "Travel"),
    (Group::Activities, "⚽", "Activities"),
    (Group::Objects, "💡", "Objects"),
    (Group::Symbols, "❤️", "Symbols"),
    (Group::Flags, "🏁", "Flags"),
];

/// Result of handling a key event in the emoji picker
pub(crate) enum EmojiPickerResult {
    /// User selected an emoji — contains the emoji string
    Selected(String),
    /// User cancelled (Esc)
    Cancelled,
    /// Key was consumed by the picker (no action needed by caller)
    Consumed,
}

/// State for the emoji picker modal
pub(crate) struct EmojiPickerState {
    pub search_query: String,
    pub selected_group: usize,
    pub selected_index: usize,
    filtered: Vec<&'static Emoji>,
    grid_cols: usize,
    /// Stored rects for mouse hit-testing
    popup_rect: Rect,
    tabs_rect: Rect,
    grid_rect: Rect,
    /// Per-tab rect for click detection
    tab_rects: Vec<Rect>,
    /// Grid scroll offset (row-based)
    scroll_offset: usize,
    /// Double-click detection
    last_click_time: Option<Instant>,
    last_click_index: Option<usize>,
}

impl EmojiPickerState {
    pub(crate) fn new() -> Self {
        let mut state = Self {
            search_query: String::new(),
            selected_group: 0,
            selected_index: 0,
            filtered: Vec::new(),
            grid_cols: 8,
            popup_rect: Rect::default(),
            tabs_rect: Rect::default(),
            grid_rect: Rect::default(),
            tab_rects: Vec::new(),
            scroll_offset: 0,
            last_click_time: None,
            last_click_index: None,
        };
        state.update_filter();
        state
    }

    /// Rebuild the filtered emoji list based on search query and selected group
    fn update_filter(&mut self) {
        let query = self.search_query.to_lowercase();
        if query.is_empty() {
            let group = GROUP_TABS[self.selected_group].0;
            self.filtered = group
                .emojis()
                .filter(|e| e.skin_tone().is_none_or(|t| t == emojis::SkinTone::Default))
                .collect();
        } else {
            self.filtered = emojis::iter()
                .filter(|e| e.skin_tone().is_none_or(|t| t == emojis::SkinTone::Default))
                .filter(|e| {
                    e.name().to_lowercase().contains(&query)
                        || e.shortcode()
                            .is_some_and(|sc| sc.to_lowercase().contains(&query))
                })
                .collect();
        }
        if self.filtered.is_empty() {
            self.selected_index = 0;
        } else {
            self.selected_index = self.selected_index.min(self.filtered.len() - 1);
        }
    }

    /// Handle a mouse click. Returns true if a double-click selected an emoji.
    pub(crate) fn handle_mouse_click(&mut self, col: u16, row: u16) -> EmojiPickerResult {
        // Click outside popup = cancel
        if !in_rect(col, row, self.popup_rect) {
            return EmojiPickerResult::Cancelled;
        }

        // Click on a tab
        for (i, tab_rect) in self.tab_rects.iter().enumerate() {
            if in_rect(col, row, *tab_rect) {
                self.selected_group = i;
                self.search_query.clear();
                self.selected_index = 0;
                self.update_filter();
                self.last_click_time = None;
                return EmojiPickerResult::Consumed;
            }
        }

        // Click on grid
        if in_rect(col, row, self.grid_rect) {
            let grid_row = (row - self.grid_rect.y) as usize + self.scroll_offset;
            let grid_col = (col - self.grid_rect.x) as usize / 3; // each emoji cell = 3 chars
            let idx = grid_row * self.grid_cols + grid_col;
            if idx < self.filtered.len() {
                // Double-click detection
                let is_double = if let (Some(prev_time), Some(prev_idx)) =
                    (self.last_click_time, self.last_click_index)
                {
                    prev_idx == idx && prev_time.elapsed().as_millis() < 400
                } else {
                    false
                };

                if is_double {
                    self.last_click_time = None;
                    self.last_click_index = None;
                    return EmojiPickerResult::Selected(self.filtered[idx].as_str().to_string());
                }
                self.selected_index = idx;
                self.last_click_time = Some(Instant::now());
                self.last_click_index = Some(idx);
            }
        }

        EmojiPickerResult::Consumed
    }

    /// Handle mouse scroll in the grid area
    pub(crate) fn handle_mouse_scroll(&mut self, col: u16, row: u16, up: bool) {
        if in_rect(col, row, self.grid_rect) || in_rect(col, row, self.popup_rect) {
            if up {
                if self.selected_index >= self.grid_cols {
                    self.selected_index -= self.grid_cols;
                }
            } else if !self.filtered.is_empty() {
                self.selected_index =
                    (self.selected_index + self.grid_cols).min(self.filtered.len() - 1);
            }
        }
    }

    /// Handle a key event. Returns the result for the caller to act on.
    pub(crate) fn handle_key(&mut self, key: KeyEvent) -> EmojiPickerResult {
        match key.code {
            KeyCode::Esc => return EmojiPickerResult::Cancelled,
            KeyCode::Enter => {
                if let Some(emoji) = self.filtered.get(self.selected_index) {
                    return EmojiPickerResult::Selected(emoji.as_str().to_string());
                }
                return EmojiPickerResult::Cancelled;
            }
            KeyCode::Tab => {
                self.selected_group = (self.selected_group + 1) % GROUP_TABS.len();
                self.search_query.clear();
                self.selected_index = 0;
                self.update_filter();
            }
            KeyCode::BackTab => {
                if self.selected_group == 0 {
                    self.selected_group = GROUP_TABS.len() - 1;
                } else {
                    self.selected_group -= 1;
                }
                self.search_query.clear();
                self.selected_index = 0;
                self.update_filter();
            }
            KeyCode::Left => {
                self.selected_index = self.selected_index.saturating_sub(1);
            }
            KeyCode::Right => {
                if !self.filtered.is_empty() {
                    self.selected_index = (self.selected_index + 1).min(self.filtered.len() - 1);
                }
            }
            KeyCode::Up => {
                if self.selected_index >= self.grid_cols {
                    self.selected_index -= self.grid_cols;
                }
            }
            KeyCode::Down => {
                if !self.filtered.is_empty() {
                    self.selected_index =
                        (self.selected_index + self.grid_cols).min(self.filtered.len() - 1);
                }
            }
            KeyCode::Backspace => {
                self.search_query.pop();
                self.selected_index = 0;
                self.update_filter();
            }
            KeyCode::Char(c) => {
                self.search_query.push(c);
                self.selected_index = 0;
                self.update_filter();
            }
            _ => {}
        }
        EmojiPickerResult::Consumed
    }

    /// Render the emoji picker overlay.
    /// If `anchor` is provided, position the picker immediately below that rect.
    /// Otherwise, centre on screen.
    pub(crate) fn render(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        theme_fg: Color,
        theme_bg: Color,
        theme_border: Color,
        anchor: Option<Rect>,
    ) {
        let popup = if let Some(a) = anchor {
            // Position below the anchor field, same x, 38% of screen width, 30% of screen height
            let w = (area.width * 38 / 100).max(40).min(area.width);
            let h = (area.height * 30 / 100).max(8).min(area.height);
            let x = a.x.min(area.width.saturating_sub(w));
            let mut y = a.y + a.height;
            // If it would overflow the bottom, place it above the anchor
            if y + h > area.height {
                y = a.y.saturating_sub(h);
            }
            Rect::new(x, y, w, h)
        } else {
            centered_rect(38, 30, area)
        };
        self.popup_rect = popup;

        // Recalculate grid columns: each emoji = 3 chars (2 wide + 1 space)
        let inner_width = popup.width.saturating_sub(2) as usize;
        self.grid_cols = (inner_width / 3).max(1);

        // Clear behind popup
        frame.render_widget(Clear, popup);

        // Build selected emoji preview for block title (top-right)
        let title_right = if let Some(emoji) = self.filtered.get(self.selected_index) {
            Line::from(vec![
                Span::styled(
                    format!(" {} ", emoji.as_str()),
                    Style::default().fg(theme_fg).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "Ent",
                    Style::default()
                        .fg(theme_border)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled("=insert ", Style::default().fg(Color::DarkGray)),
            ])
        } else {
            Line::from("")
        };

        let block = Block::default()
            .title(" Emoji Picker ")
            .title(title_right.alignment(Alignment::Right))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme_border))
            .style(Style::default().bg(theme_bg).fg(theme_fg));

        let inner = block.inner(popup);
        frame.render_widget(block, popup);

        // Layout: tabs (2) + spacer (1) + search (1) + spacer (1) + grid (remaining)
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2), // Category tabs (2 rows)
                Constraint::Length(1), // Spacer
                Constraint::Length(1), // Search field
                Constraint::Length(1), // Spacer
                Constraint::Min(2),    // Emoji grid
            ])
            .split(inner);

        self.tabs_rect = chunks[0];
        self.grid_rect = chunks[4];

        self.render_tabs(frame, chunks[0], theme_fg, theme_bg);
        self.render_search(frame, chunks[2], theme_fg);
        self.render_grid(frame, chunks[4], theme_fg, theme_bg);
    }

    /// The two rows of category tabs, recording each tab's rect for clicks.
    fn render_tabs(&mut self, frame: &mut Frame, area: Rect, theme_fg: Color, theme_bg: Color) {
        self.tab_rects.clear();
        let split_at = 5; // first row: 5 tabs, second row: 4 tabs
        let mut row1_spans: Vec<Span> = Vec::new();
        let mut row2_spans: Vec<Span> = Vec::new();
        let mut x_offset = area.x;
        for (i, (_, icon, name)) in GROUP_TABS.iter().enumerate() {
            let label = format!(" {icon} {name} ");
            let label_width = label.len() as u16;
            let style = if i == self.selected_group && self.search_query.is_empty() {
                Style::default()
                    .fg(theme_bg)
                    .bg(theme_fg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme_fg)
            };
            if i < split_at {
                row1_spans.push(Span::styled(label, style));
                self.tab_rects
                    .push(Rect::new(x_offset, area.y, label_width, 1));
                x_offset += label_width;
            } else {
                if i == split_at {
                    x_offset = area.x;
                } // reset for row 2
                row2_spans.push(Span::styled(label, style));
                self.tab_rects
                    .push(Rect::new(x_offset, area.y + 1, label_width, 1));
                x_offset += label_width;
            }
        }
        frame.render_widget(
            Paragraph::new(vec![Line::from(row1_spans), Line::from(row2_spans)]),
            area,
        );
    }

    /// The search line, or its placeholder when no query has been typed.
    fn render_search(&self, frame: &mut Frame, area: Rect, theme_fg: Color) {
        let search_display = if self.search_query.is_empty() {
            Span::styled("  🔍 Search emoji…", Style::default().fg(Color::DarkGray))
        } else {
            Span::styled(
                format!("  🔍 {}", self.search_query),
                Style::default().fg(theme_fg),
            )
        };
        frame.render_widget(Paragraph::new(Line::from(search_display)), area);
    }

    /// The emoji grid, scrolled to keep the selection visible.
    fn render_grid(&mut self, frame: &mut Frame, area: Rect, theme_fg: Color, theme_bg: Color) {
        let grid_area = area;
        let visible_rows = grid_area.height as usize;
        let cols = self.grid_cols;

        // Calculate scroll offset to keep selection visible
        let selected_row = if cols > 0 {
            self.selected_index / cols
        } else {
            0
        };
        self.scroll_offset = if selected_row >= visible_rows {
            selected_row - visible_rows + 1
        } else {
            0
        };

        let mut grid_lines: Vec<Line> = Vec::new();
        let total_rows = if cols > 0 {
            self.filtered.len().div_ceil(cols)
        } else {
            0
        };

        for row in self.scroll_offset..(self.scroll_offset + visible_rows).min(total_rows) {
            let mut spans: Vec<Span> = Vec::new();
            for col in 0..cols {
                let idx = row * cols + col;
                if idx < self.filtered.len() {
                    let emoji = self.filtered[idx];
                    let style = if idx == self.selected_index {
                        Style::default().fg(theme_bg).bg(theme_fg)
                    } else {
                        Style::default()
                    };
                    spans.push(Span::styled(format!("{} ", emoji.as_str()), style));
                }
            }
            grid_lines.push(Line::from(spans));
        }

        if grid_lines.is_empty() {
            grid_lines.push(Line::from(Span::styled(
                "  No matching emoji",
                Style::default().fg(Color::DarkGray),
            )));
        }

        frame.render_widget(Paragraph::new(grid_lines), grid_area);
    }
}

const fn in_rect(col: u16, row: u16, rect: Rect) -> bool {
    col >= rect.x && col < rect.x + rect.width && row >= rect.y && row < rect.y + rect.height
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyModifiers;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn enter_selects_current_filtered_emoji() {
        let mut picker = EmojiPickerState::new();
        let expected = picker.filtered[picker.selected_index].as_str().to_string();

        match picker.handle_key(key(KeyCode::Enter)) {
            EmojiPickerResult::Selected(actual) => assert_eq!(actual, expected),
            _ => panic!("enter should select the current emoji"),
        }
    }

    #[test]
    fn escape_cancels_picker() {
        let mut picker = EmojiPickerState::new();

        assert!(matches!(
            picker.handle_key(key(KeyCode::Esc)),
            EmojiPickerResult::Cancelled
        ));
    }
}
