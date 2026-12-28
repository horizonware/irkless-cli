//! Centre-pane task list.
//!
//! This file is the glue only: it builds the row list, stacks whatever header
//! lines the current view contributes, and renders the block. The four concerns
//! it composes each own a submodule:
//!
//! - `rows`            — one `DisplayItem` → one `ListItem` (the bulk of it)
//! - `header`          — area/project/review/collection context header
//! - `forecast_strip`  — the Forecast view's date strip
//! - `ghost_row`       — a Forecast repeat projection (display-only row)
//! - `chrome`          — pane title, filter indicator, bottom shortcut bar
//! - `empty_state`     — centred copy when the list has no rows

mod chrome;
mod empty_state;
mod forecast_strip;
mod ghost_row;
mod header;
mod rows;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::Line,
    widgets::{Block, Borders, List, ListItem, Paragraph},
};

use self::rows::RowCtx;
use super::super::{App, DisplayItem};
use super::on_screen::OnScreen;

impl App {
    /// Draw the list, and return its rows for the panes that go with it.
    pub(crate) fn render_tasks(&mut self, f: &mut Frame, area: Rect) -> Vec<DisplayItem> {
        let items = self.get_display_tasks();

        let drag_task_id = self
            .reorder
            .drag
            .as_ref()
            .filter(|d| !d.is_sidebar)
            .map(|d| d.dragged_task_id.clone());

        let available_width = area.width.saturating_sub(2) as usize;
        let inbox_view = self.is_inbox_view();
        let trash_view = self.is_trash_view();
        let logbook_view = self.sidebar.view == super::super::SidebarView::Logbook;
        let grouped_context = self.status_grouping_active()
            && matches!(
                self.get_current_sidebar_item(),
                Some(
                    super::super::SidebarItem::Area(_)
                        | super::super::SidebarItem::Collection(_)
                        | super::super::SidebarItem::Tag(_)
                )
            );
        let flat_context = self.is_flat_grouped_view();
        let on_screen = OnScreen::of(&self.task_list.state, items.len(), area);
        let list_items: Vec<ListItem> = items
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                if !on_screen.may_show(idx) {
                    return ListItem::new("");
                }
                self.render_row(
                    item,
                    &RowCtx {
                        available_width,
                        drag_task_id: drag_task_id.as_deref(),
                        inbox_view,
                        trash_view,
                        logbook_view,
                        grouped_context,
                        flat_context,
                        items: &items,
                        idx,
                    },
                )
            })
            .collect();

        // Header lines are rendered separately, above the List.
        let available_w = area.width.saturating_sub(4) as usize;
        let mut header_lines = self.context_header_lines(area, available_w);
        header_lines.extend(self.forecast_strip_lines(area, available_w));

        let empty_copy = if items.is_empty() {
            self.empty_state_copy()
        } else {
            None
        };

        let header_height = header_lines.len() as u16;
        self.rects.tasks_header_height = header_height;

        let block = Block::default()
            .title(self.tasks_pane_title(area))
            .title(
                self.tasks_filter_title()
                    .alignment(ratatui::layout::Alignment::Right),
            )
            .title_bottom(self.tasks_bottom_line())
            .borders(Borders::ALL)
            .border_style(if self.selected_column == 1 {
                Style::default().fg(self.current_theme.border_focus)
            } else {
                Style::default().fg(self.current_theme.border_primary)
            });

        let highlight = Style::default()
            .add_modifier(Modifier::BOLD)
            .fg(self.current_theme.text_primary)
            .bg(self.current_theme.bg_surface);

        if header_height > 0 {
            // Render block first to get inner area, then split for header + list
            let inner = block.inner(area);
            f.render_widget(block, area);

            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(header_height), Constraint::Min(0)])
                .split(inner);

            f.render_widget(Paragraph::new(header_lines), chunks[0]);

            self.fill_blank(f, chunks[1]);
            if let Some(copy) = empty_copy {
                self.render_empty_state(f, chunks[1], copy);
            } else {
                let list = List::new(list_items).highlight_style(highlight);
                f.render_stateful_widget(list, chunks[1], &mut self.task_list.state);
            }
        } else if let Some(copy) = empty_copy {
            let inner = block.inner(area);
            self.fill_blank(f, area);
            f.render_widget(block, area);
            self.render_empty_state(f, inner, copy);
        } else {
            let list = List::new(list_items)
                .block(block)
                .highlight_style(highlight);
            self.fill_blank(f, area);
            f.render_stateful_widget(list, area, &mut self.task_list.state);
        }
        items
    }

    /// Paint every cell of `rect` with the app background, clearing stale
    /// content out of ratatui's diff buffer before the list is drawn over it.
    fn fill_blank(&self, f: &mut Frame, rect: Rect) {
        let blank_lines: Vec<Line> = (0..rect.height).map(|_| Line::from("")).collect();
        f.render_widget(
            Paragraph::new(blank_lines).style(Style::default().bg(self.current_theme.bg_app)),
            rect,
        );
    }
}
