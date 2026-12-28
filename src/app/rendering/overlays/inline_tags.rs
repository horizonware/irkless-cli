//! The inline tag picker: a small dropdown anchored under the selected task
//! row, listing tags with a tick against the ones already applied.

use super::super::super::{App, InputMode};
use crate::app::nav::list_nav::scroll_offset;

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    widgets::{Block, Borders, List, ListItem, Paragraph},
};

impl App {
    /// Render the inline tag picker over the task list, if it is open.
    pub(crate) fn render_inline_tag_picker(&mut self, f: &mut Frame) {
        let (InputMode::InlineTagPicker, Some(picker)) =
            (&self.input_mode, &self.modals.inline_tag_picker)
        else {
            return;
        };
        let t = self.current_theme;
        // Position the dropdown at the selected task row + 1
        let task_row = if let Some(selected) = self.task_list.state.selected() {
            let offset = self.task_list.state.offset();
            let visible_row = selected.saturating_sub(offset);
            self.rects.tasks.y + 1 + self.rects.tasks_header_height + visible_row as u16 + 1
        } else {
            self.rects.tasks.y + 2
        };

        let max_items = 8;
        let dropdown_height = (picker.filtered_tags.len().min(max_items) + 3) as u16; // +3 for borders + search line
        let dropdown_width = 30u16.min(self.rects.tasks.width.saturating_sub(2));
        let dropdown_x = self.rects.tasks.x + 1;
        let dropdown_y = task_row.min(
            (self.rects.tasks.y + self.rects.tasks.height).saturating_sub(dropdown_height + 1),
        );

        let popup = Rect::new(dropdown_x, dropdown_y, dropdown_width, dropdown_height);
        self.rects.inline_tag_picker = popup;

        f.render_widget(ratatui::widgets::Clear, popup);

        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(t.accent_primary))
            .title(" Tags ")
            .title_style(
                Style::default()
                    .fg(t.accent_primary)
                    .add_modifier(Modifier::BOLD),
            );
        let inner = block.inner(popup);
        f.render_widget(block, popup);

        // Search input line
        let search_line = Rect::new(inner.x, inner.y, inner.width, 1);
        let search_text = format!("{}▏", picker.search);
        f.render_widget(
            Paragraph::new(search_text).style(Style::default().fg(t.text_primary)),
            search_line,
        );

        // Tag list
        let list_area = Rect::new(
            inner.x,
            inner.y + 1,
            inner.width,
            inner.height.saturating_sub(1),
        );
        let visible_count = list_area.height as usize;

        let tag_items: Vec<ListItem> = picker
            .filtered_tags
            .iter()
            .enumerate()
            .skip(scroll_offset(picker.selected_index, visible_count))
            .take(visible_count)
            .map(|(i, tag)| {
                let is_applied = picker.current_tags.iter().any(|ct| ct.id == tag.id);
                let check = if is_applied { "✓ " } else { "  " };
                let style = if i == picker.selected_index {
                    Style::default().fg(t.bg_app).bg(t.accent_primary)
                } else if is_applied {
                    Style::default().fg(t.text_secondary)
                } else {
                    Style::default().fg(t.text_primary)
                };
                ListItem::new(format!("{}{}", check, tag.name)).style(style)
            })
            .collect();

        f.render_widget(List::new(tag_items), list_area);
    }
}
