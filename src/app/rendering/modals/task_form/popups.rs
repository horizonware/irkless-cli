//! The pop-ups drawn over the task form: the tag suggestion dropdown, the
//! date-picker calendar and the location picker.

use chrono::Datelike;
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph, calendar},
};

use super::CreateTaskModalLayout;
use crate::app::nav::list_nav::scroll_offset;
use crate::app::{App, CalendarTarget, TaskFormField, TaskFormState, hex_to_color};

impl App {
    /// Tag autocomplete under the tags field: matching tag chips while the
    /// user is typing, or a "n tags available" hint before they start.
    pub(super) fn render_task_form_tag_dropdown(
        &self,
        f: &mut ratatui::Frame,
        form: &TaskFormState,
        layout: CreateTaskModalLayout,
    ) {
        let popup_area = layout.popup;
        let tags_active = form.active_field == TaskFormField::Tags;
        if tags_active && !form.filtered_tags.is_empty() && !form.tag_input.is_empty() {
            let mut cursor_offset: u16 = 1;
            for tag in &form.selected_tags {
                cursor_offset += (tag.name.len() + 3) as u16;
            }
            let dx = layout.tags.x + cursor_offset;
            let dy = layout.tags.y + 3;
            let dw = 25u16.min(popup_area.right().saturating_sub(dx).saturating_sub(1));
            let dh = (form.filtered_tags.len() as u16 + 2).min(8);
            let dd_area = Rect::new(
                dx.min(popup_area.right().saturating_sub(dw + 1)),
                dy,
                dw,
                dh,
            );
            f.render_widget(ratatui::widgets::Clear, dd_area);
            let items: Vec<ListItem> = form
                .filtered_tags
                .iter()
                .enumerate()
                .take(6)
                .map(|(i, tag)| {
                    let bg = hex_to_color(tag.display_color().unwrap_or("#6b7280"))
                        .unwrap_or(self.current_theme.text_tertiary);
                    let fg = hex_to_color(tag.text_color.as_deref().unwrap_or("#ffffff"))
                        .unwrap_or(self.current_theme.text_primary);
                    let sel = if i == form.tag_select_index {
                        Style::default().bg(self.current_theme.bg_selected)
                    } else {
                        Style::default()
                    };
                    ListItem::new(Line::from(vec![Span::styled(
                        format!(" {} ", tag.name),
                        Style::default().bg(bg).fg(fg),
                    )]))
                    .style(sel)
                })
                .collect();
            f.render_widget(
                List::new(items).block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(self.current_theme.accent_primary))
                        .style(Style::default().bg(self.current_theme.bg_app)),
                ),
                dd_area,
            );
        } else if tags_active && form.tag_input.is_empty() && !form.filtered_tags.is_empty() {
            let hint_area = Rect::new(
                layout.tags.x + 1,
                layout.tags.y + 3,
                layout.tags.width.saturating_sub(2),
                1,
            );
            f.render_widget(
                Paragraph::new(Span::styled(
                    format!(
                        "  {} tags available - start typing",
                        form.filtered_tags.len()
                    ),
                    Style::default().fg(self.current_theme.accent_subtle),
                )),
                hint_area,
            );
        }
    }

    /// The month calendar overlay anchored under whichever date field is
    /// being edited.
    pub(super) fn render_task_form_calendar(
        &self,
        f: &mut ratatui::Frame,
        form: &TaskFormState,
        layout: CreateTaskModalLayout,
    ) {
        let popup_area = layout.popup;
        if form.show_calendar {
            let cal_anchor = match form.calendar_target {
                CalendarTarget::Defer => layout.defer_until,
                CalendarTarget::Due => layout.due_by,
            };
            let cal_area = Rect::new(
                cal_anchor.x.min(popup_area.right().saturating_sub(25)),
                (cal_anchor.y + cal_anchor.height).min(popup_area.bottom().saturating_sub(10)),
                cal_anchor.width.max(24),
                9,
            );
            f.render_widget(ratatui::widgets::Clear, cal_area);

            use time::{Date, Month as TimeMonth};
            let time_month =
                TimeMonth::try_from(form.calendar_date.month() as u8).unwrap_or(TimeMonth::January);
            let display_date = Date::from_calendar_date(
                form.calendar_date.year(),
                time_month,
                form.calendar_date.day() as u8,
            )
            .unwrap_or_else(|_| time::OffsetDateTime::now_utc().date());

            let mut events = calendar::CalendarEventStore::default();
            events.add(
                display_date,
                Style::default()
                    .bg(self.current_theme.warning)
                    .fg(self.current_theme.bg_app)
                    .add_modifier(Modifier::BOLD),
            );

            let cal_title = form.calendar_date.format("%B %Y").to_string();
            let cal = calendar::Monthly::new(display_date, events)
                .show_month_header(
                    Style::default()
                        .fg(self.current_theme.text_primary)
                        .add_modifier(Modifier::BOLD),
                )
                .show_weekdays_header(Style::default().fg(self.current_theme.text_tertiary))
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(self.current_theme.accent_primary))
                        .title(format!(" {cal_title} "))
                        .title_bottom(
                            Line::styled(
                                " hjkl=day H/L=month Enter=select ",
                                Style::default().fg(self.current_theme.text_secondary),
                            )
                            .centered(),
                        )
                        .style(Style::default().bg(self.current_theme.bg_app)),
                );
            f.render_widget(cal, cal_area);
        }
    }

    /// The location picker overlay: a filter box over the move-target list.
    pub(super) fn render_task_form_location_picker(
        &mut self,
        f: &mut ratatui::Frame,
        form: &TaskFormState,
        layout: CreateTaskModalLayout,
    ) {
        let popup_area = layout.popup;
        if form.show_location_picker {
            let loc_anchor = layout.location;
            let picker_w = loc_anchor.width.max(35);
            let picker_h = (form.location_filtered.len() as u16 + 5).min(25);
            let picker_x = loc_anchor
                .x
                .min(popup_area.right().saturating_sub(picker_w + 1));
            let picker_y = (loc_anchor.y + loc_anchor.height)
                .min(popup_area.bottom().saturating_sub(picker_h));
            let picker_area = Rect::new(picker_x, picker_y, picker_w, picker_h);
            self.modals.task_form_rects.location_picker = picker_area;
            f.render_widget(ratatui::widgets::Clear, picker_area);

            let picker_chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(3), Constraint::Min(0)])
                .split(picker_area);

            // Search input
            let search_text = format!("{}▏", form.location_search);
            let search_input = Paragraph::new(search_text)
                .style(Style::default().fg(self.current_theme.info))
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(self.current_theme.accent_primary))
                        .title(" Move to… (type to filter) ")
                        .style(Style::default().bg(self.current_theme.bg_app)),
                );
            f.render_widget(search_input, picker_chunks[0]);

            // Results list — build with for loop to avoid borrow conflicts
            let loc_selected = form.location_selected;
            let loc_filtered: Vec<usize> = form.location_filtered.clone();
            let loc_count = loc_filtered.len();
            let sel_style = Style::default()
                .bg(self.current_theme.bg_surface)
                .fg(self.current_theme.text_primary);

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

            // Scroll offset: keep selected item visible
            let list_inner_h = picker_chunks[1].height.saturating_sub(2) as usize; // minus borders
            let visible_items: Vec<ListItem> = list_items
                .into_iter()
                .skip(scroll_offset(loc_selected, list_inner_h))
                .collect();

            let results_list = List::new(visible_items).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(self.current_theme.accent_primary))
                    .title(format!(" {loc_count} items "))
                    .style(Style::default().bg(self.current_theme.bg_app)),
            );
            f.render_widget(results_list, picker_chunks[1]);
        }
    }
}
