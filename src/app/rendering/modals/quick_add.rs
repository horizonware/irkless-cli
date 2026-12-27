//! Quick-add modal: multi-line typeahead capture into the active location.
//! Submitted on a blank line; supports an inline location picker overlay.

use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph},
};

use crate::app::display::text_cursor::{floor_char_boundary, next_char_boundary};
use crate::app::nav::list_nav::scroll_offset;
use crate::app::{App, QuickAddField, QuickAddState, SidebarItem};
use crate::emoji::normalize_emoji_for_display;

impl App {
    pub(crate) fn render_quick_add_modal(&mut self, f: &mut ratatui::Frame) {
        let Some(qa) = &self.modals.quick_add else {
            return;
        };
        let t = self.current_theme;

        let popup_area = Self::centered_rect(60, 60, f.area());
        f.render_widget(ratatui::widgets::Clear, popup_area);

        // Outer border
        let border = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(t.accent_primary))
            .title(Span::styled(
                " 󰐕 Quick Add ",
                Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
            ))
            .title_bottom(
                Line::from(vec![
                    Span::styled(" Tab", Style::default().fg(t.warning)),
                    Span::styled("=indent/field  ", Style::default().fg(t.text_secondary)),
                    Span::styled("blank line", Style::default().fg(t.warning)),
                    Span::styled("=submit  ", Style::default().fg(t.text_secondary)),
                    Span::styled("indent", Style::default().fg(t.warning)),
                    Span::styled("=subtask  ", Style::default().fg(t.text_secondary)),
                    Span::styled("Esc", Style::default().fg(t.warning)),
                    Span::styled("=cancel ", Style::default().fg(t.text_secondary)),
                ])
                .centered(),
            )
            .style(Style::default().bg(t.bg_app));
        let inner = border.inner(popup_area);
        f.render_widget(border, popup_area);

        // Split inner: Location bar (3 lines) + Text area (rest)
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(3), Constraint::Min(1)])
            .split(inner);

        self.render_quick_add_location_bar(f, qa, chunks[0]);
        self.render_quick_add_text_area(f, qa, chunks[1]);
        self.render_quick_add_location_picker(f, qa, chunks[0], popup_area);
    }

    /// The location bar: which list/project/area the captured tasks land in.
    fn render_quick_add_location_bar(
        &self,
        f: &mut ratatui::Frame,
        qa: &QuickAddState,
        rect: Rect,
    ) {
        let t = self.current_theme;
        let loc_active = qa.active_field == QuickAddField::Location;
        let location_text = match &qa.location {
            Some(SidebarItem::Inbox) => "\u{F01FC} Inbox".to_string(),
            Some(SidebarItem::Today) => "\u{F04CE} Today".to_string(),
            Some(SidebarItem::Plan(id)) => {
                self.data.plans.iter().find(|p| p.id == *id).map_or_else(
                    || "\u{F04CE} Today".to_string(),
                    crate::app::task_logic::plan_view::plan_label,
                )
            }
            Some(SidebarItem::SomedayMaybe) => "\u{F0766} Someday/Maybe".to_string(),
            Some(SidebarItem::WaitingFor) => "\u{F0553} Waiting For".to_string(),
            Some(SidebarItem::Delegated) => "\u{F0004} Delegated".to_string(),
            Some(SidebarItem::Project(id)) => {
                self.data.projects.iter().find(|p| &p.id == id).map_or_else(
                    || "\u{F0927} Project".to_string(),
                    |p| format!("\u{F0927} {}", normalize_emoji_for_display(&p.name)),
                )
            }
            Some(SidebarItem::Area(id)) => {
                self.data.areas.iter().find(|a| &a.id == id).map_or_else(
                    || "\u{F0927} Area".to_string(),
                    |a| format!("\u{F0927} {}", normalize_emoji_for_display(&a.name)),
                )
            }
            _ => "\u{F01FC} Inbox".to_string(),
        };
        let loc_border_color = if loc_active {
            t.warning
        } else {
            t.accent_subtle
        };
        let loc_block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(loc_border_color))
            .title(Span::styled(
                " \u{F0927} Location ",
                Style::default().fg(t.text_tertiary),
            ))
            .style(Style::default().bg(t.bg_app));
        f.render_widget(
            Paragraph::new(format!(" {location_text}"))
                .style(Style::default().fg(t.text_primary))
                .block(loc_block),
            rect,
        );
    }

    /// The multi-line capture area, scrolled to keep the cursor line visible
    /// and drawing the cursor cell inline.
    fn render_quick_add_text_area(&self, f: &mut ratatui::Frame, qa: &QuickAddState, rect: Rect) {
        let t = self.current_theme;
        let text_active = qa.active_field == QuickAddField::Text;
        let text_border_color = if text_active {
            t.warning
        } else {
            t.accent_subtle
        };
        let line_count = qa.lines.len();
        let text_block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(text_border_color))
            .title(Span::styled(
                format!(
                    " Tasks ({} line{}) ",
                    line_count,
                    if line_count == 1 { "" } else { "s" }
                ),
                Style::default().fg(t.text_tertiary),
            ))
            .style(Style::default().bg(t.bg_app));
        let text_inner = text_block.inner(rect);
        f.render_widget(text_block, rect);
        // Render each line with cursor
        let visible_height = text_inner.height as usize;
        // Scroll: keep cursor_line visible
        let scroll_offset = if qa.cursor_line >= visible_height {
            qa.cursor_line - visible_height + 1
        } else {
            0
        };

        for (display_row, line_idx) in (scroll_offset..qa.lines.len()).enumerate() {
            if display_row >= visible_height {
                break;
            }
            let line_str = &qa.lines[line_idx];
            let y = text_inner.y + display_row as u16;

            if text_active && line_idx == qa.cursor_line {
                // Line with cursor: split into before/cursor/after
                // Byte cursor, clamped to a char boundary so a multi-byte
                // char under it is sliced whole.
                let col = floor_char_boundary(line_str, qa.cursor_col);
                let before = &line_str[..col];
                let (cursor_ch, after) = if col < line_str.len() {
                    let end = next_char_boundary(line_str, col);
                    (&line_str[col..end], &line_str[end..])
                } else {
                    (" ", "")
                };

                let line_widget = Line::from(vec![
                    Span::styled(format!(" {before}"), Style::default().fg(t.text_primary)),
                    Span::styled(
                        cursor_ch.to_string(),
                        Style::default().bg(t.warning).fg(t.bg_app),
                    ),
                    Span::styled(after.to_string(), Style::default().fg(t.text_primary)),
                ]);
                f.render_widget(
                    Paragraph::new(line_widget),
                    Rect::new(text_inner.x, y, text_inner.width, 1),
                );
            } else {
                f.render_widget(
                    Paragraph::new(format!(" {line_str}"))
                        .style(Style::default().fg(t.text_secondary)),
                    Rect::new(text_inner.x, y, text_inner.width, 1),
                );
            }
        }
    }

    /// The location picker overlay, anchored under the location bar.
    fn render_quick_add_location_picker(
        &self,
        f: &mut ratatui::Frame,
        qa: &QuickAddState,
        anchor: Rect,
        popup_area: Rect,
    ) {
        let t = self.current_theme;
        if qa.show_location_picker {
            let picker_w = anchor.width.max(35);
            let picker_h = (qa.location_filtered.len() as u16 + 5).min(20);
            let picker_x = anchor
                .x
                .min(popup_area.right().saturating_sub(picker_w + 1));
            let picker_y =
                (anchor.y + anchor.height).min(popup_area.bottom().saturating_sub(picker_h));
            let picker_area = Rect::new(picker_x, picker_y, picker_w, picker_h);
            f.render_widget(ratatui::widgets::Clear, picker_area);

            let picker_chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(3), Constraint::Min(0)])
                .split(picker_area);

            // Search input
            let search_text = format!("{}▏", qa.location_search);
            let search_input = Paragraph::new(search_text)
                .style(Style::default().fg(t.info))
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(t.accent_primary))
                        .title(" Move to… (type to filter) ")
                        .style(Style::default().bg(t.bg_app)),
                );
            f.render_widget(search_input, picker_chunks[0]);

            // Results list
            let loc_selected = qa.location_selected;
            let loc_filtered: Vec<usize> = qa.location_filtered.clone();
            let loc_count = loc_filtered.len();

            let sel_style = Style::default().bg(t.bg_surface).fg(t.text_primary);
            let list_items: Vec<ListItem> = loc_filtered
                .iter()
                .enumerate()
                .map(|(display_i, &item_i)| {
                    self.render_move_target_item(
                        item_i,
                        &self.move_modal.items[item_i],
                        display_i == loc_selected,
                        sel_style,
                    )
                })
                .collect();

            let list_inner_h = picker_chunks[1].height.saturating_sub(2) as usize;
            let visible_items: Vec<ListItem> = list_items
                .into_iter()
                .skip(scroll_offset(loc_selected, list_inner_h))
                .collect();

            let results_list = List::new(visible_items).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(t.accent_primary))
                    .title(format!(" {loc_count} items "))
                    .style(Style::default().bg(t.bg_app)),
            );
            f.render_widget(results_list, picker_chunks[1]);
        }
    }
}
