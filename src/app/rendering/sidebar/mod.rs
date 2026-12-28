//! Left-pane sidebar: list of navigable items for the active `SidebarView`
//! (Lists / Tags / Review / Logbook / Forecast). Renders count badges, the
//! current-view status line, the bottom shortcut bar, and the in-line month
//! calendar for the Forecast view.

mod calendar;
mod chrome;
mod rows;

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    widgets::{ListItem, ListState},
};
use unicode_width::UnicodeWidthStr;

use super::super::{App, SidebarItem, SidebarView};
use super::on_screen::OnScreen;
use crate::core::tag_tree::TagTree;
use crate::models::Tag;

impl App {
    pub(crate) fn render_sidebar(&mut self, f: &mut Frame, area: Rect) {
        let tags: &[Tag] = match self.sidebar.view {
            SidebarView::Tags => &self.data.tags,
            _ => &[],
        };
        let tree = TagTree::new(tags);
        // The Forecast's calendar is one row of many lines, so every row counts
        // there; its list is short.
        let one_line_rows = self.sidebar.view != SidebarView::Forecast;
        let state = self.sidebar_list_state();
        let on_screen = OnScreen::of(&state, self.sidebar.items.len(), area);
        let items: Vec<ListItem> = self
            .sidebar
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                if one_line_rows && !on_screen.may_show(i) {
                    return ListItem::new("");
                }
                self.sidebar_row(i, item, area.width, &tree)
            })
            .collect();
        self.draw_sidebar_chrome(f, area, items);
    }

    /// The list widget's own state, new each frame: the index is ours.
    fn sidebar_list_state(&self) -> ListState {
        ListState::default().with_selected(Some(self.sidebar.index))
    }

    /// One row: the special layouts get first refusal, in the order they were
    /// tried when this all lived in one closure; everything else falls through
    /// to the padded plain label.
    fn sidebar_row(
        &self,
        i: usize,
        item: &SidebarItem,
        area_width: u16,
        tree: &TagTree<'_>,
    ) -> ListItem<'static> {
        let content = self.sidebar_item_content(item, area_width);
        // Available display width inside the sidebar (minus border chars)
        let pane_width = area_width.saturating_sub(2) as usize;

        if let Some(row) = self
            .logbook_filter_row(i, item, pane_width)
            .or_else(|| self.trash_row(i, item, pane_width))
            .or_else(|| self.tag_row(i, item, pane_width, tree))
            .or_else(|| self.review_header_row(item, &content, pane_width))
            .or_else(|| self.lists_count_row(i, item, &content, pane_width))
            .or_else(|| self.forecast_calendar_row(item))
        {
            return row;
        }

        // Pad content to full width using display-width to avoid wide-emoji ghost chars
        let content_display_width = content.width();
        let pad = pane_width.saturating_sub(content_display_width);
        let padded_content = format!("{}{}", content, " ".repeat(pad));

        let style = if matches!(item, SidebarItem::Divider) {
            Style::default().fg(self.current_theme.text_tertiary)
        } else if i == self.sidebar.index {
            Style::default()
                .add_modifier(Modifier::BOLD)
                .fg(self.current_theme.text_primary)
        } else if self.reorder.sidebar_dimming || self.is_someday_project_row(item) {
            Style::default().add_modifier(Modifier::DIM)
        } else {
            Style::default().fg(self.current_theme.text_secondary)
        };

        ListItem::new(padded_content).style(style)
    }
}
