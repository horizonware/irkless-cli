//! Sidebar chrome: the bordered block (title + bottom shortcut bar), the
//! background blanking pass, and the centred current-view status row that sits
//! just above the bottom border.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::super::super::{App, InputMode, SIDEBAR_VIEW_BOTTOM_BAR, SidebarView};
use super::super::drag_hint_line;

impl App {
    /// Draw the sidebar block, its rows, and the current-view status row.
    pub(super) fn draw_sidebar_chrome(
        &mut self,
        f: &mut Frame,
        area: Rect,
        items: Vec<ListItem<'static>>,
    ) {
        let sidebar_title = match self.sidebar.view {
            SidebarView::Lists => "Lists",
            SidebarView::Tags => "Tags",
            SidebarView::Review => "Review",
            SidebarView::Collections => "Collections",
            SidebarView::Logbook => "Logbook",
            SidebarView::Forecast => "Forecast",
            SidebarView::Trash => "Trash",
        };

        let is_sidebar_drag = matches!(self.input_mode, InputMode::Reorder)
            && self.reorder.drag.as_ref().is_some_and(|d| d.is_sidebar);
        let sidebar_bottom = if is_sidebar_drag {
            drag_hint_line(self.current_theme)
        } else {
            Line::from({
                // Bottom border: all views as `<number> <glyph>` only.
                let mut spans = Vec::new();
                let key_style = Style::default().fg(self.current_theme.warning);
                let icon_style = Style::default().fg(self.current_theme.text_secondary);
                let n = SIDEBAR_VIEW_BOTTOM_BAR.len();
                for (i, &(key, icon)) in SIDEBAR_VIEW_BOTTOM_BAR.iter().enumerate() {
                    spans.push(Span::styled(format!(" {key}"), key_style));
                    spans.push(Span::styled(" ", Style::default()));
                    spans.push(Span::styled(icon, icon_style));
                    if i + 1 < n {
                        spans.push(Span::raw(" "));
                    }
                }
                spans
            })
        };

        let block = Block::default()
            .title(Span::styled(
                sidebar_title,
                Style::default()
                    .fg(self.current_theme.warning)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_bottom(sidebar_bottom)
            .borders(Borders::ALL)
            .border_style(if self.selected_column == 0 {
                Style::default().fg(self.current_theme.border_focus)
            } else {
                Style::default().fg(self.current_theme.border_primary)
            });

        let list = List::new(items).block(block).highlight_style(
            Style::default()
                .add_modifier(Modifier::BOLD)
                .fg(self.current_theme.text_primary)
                .bg(self.current_theme.bg_selected),
        );

        // We need a state for the list widget to render correctly, even though we manage index manually
        let mut state = ListState::default();
        state.select(Some(self.sidebar.index));
        // Blank every cell in the sidebar area to prevent wide-emoji ghost chars
        // (ratatui miscalculates cell widths for regional indicator sequences)
        {
            let buf = f.buffer_mut();
            let blank_style = Style::default().bg(self.current_theme.bg_sidebar);
            for y in area.top()..area.bottom() {
                for x in area.left()..area.right() {
                    let cell = &mut buf[(x, y)];
                    cell.set_char(' ');
                    cell.set_style(blank_style);
                }
            }
        }
        f.render_stateful_widget(list, area, &mut state);

        // Row above bottom border: current view as `<glyph> <name>`, centred in the inner width.
        {
            let y = area.bottom().saturating_sub(2);
            let inner_left = area.x + 1;
            let max_x = area.right().saturating_sub(1);
            let inner_w = max_x.saturating_sub(inner_left) as usize;
            let buf = f.buffer_mut();
            for cx in inner_left..max_x {
                if cx < buf.area().right() && y < buf.area().bottom() {
                    let cell = &mut buf[(cx, y)];
                    cell.set_char(' ');
                    cell.set_style(Style::default().bg(self.current_theme.bg_sidebar));
                }
            }
            let (icon, title) = self.sidebar.view.icon_and_title();
            let status = format!("{icon} {title}");
            let status_w = status.width();
            let pad_left = if status_w >= inner_w {
                0
            } else {
                (inner_w - status_w) / 2
            };
            let mut x = inner_left + pad_left as u16;
            let style = Style::default()
                .fg(self.current_theme.warning)
                .add_modifier(Modifier::BOLD)
                .bg(self.current_theme.bg_sidebar);
            for ch in status.chars() {
                if x >= max_x {
                    break;
                }
                let w = UnicodeWidthChar::width(ch).unwrap_or(1) as u16;
                if x + w > max_x {
                    break;
                }
                if x < buf.area().right() && y < buf.area().bottom() {
                    let cell = &mut buf[(x, y)];
                    cell.set_char(ch);
                    cell.set_style(style);
                }
                x += w;
            }
        }
    }
}
