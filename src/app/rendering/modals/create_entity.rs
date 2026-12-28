//! Create-entity modal — used by `InputMode::CreateArea`, `CreateProject`,
//! and `CreateHeader`. Headers use a compact single-field popup; areas and
//! projects show Name + Position/Area dropdown.

use ratatui::{
    layout::{Constraint, Direction, Layout, Margin},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph},
};

use crate::app::display::text_cursor::byte_cursor_to_char_index;
use crate::app::{App, CreateEntityField, InputMode};
use crate::emoji::normalize_emoji_for_display;

impl App {
    pub(crate) fn render_create_entity_modal(&mut self, f: &mut ratatui::Frame) {
        let Some(form) = &self.modals.create_entity else {
            return;
        };
        let t = self.current_theme;
        let is_area = matches!(self.input_mode, InputMode::CreateArea);
        let is_header = matches!(self.input_mode, InputMode::CreateHeader);
        let modal_title = if is_header {
            "  New Header "
        } else if is_area {
            " 󰃖 New Area "
        } else {
            "  New Project "
        };
        let position_label = if is_area { " Position " } else { " Area " };

        // Header modal is a simple single-field popup; area/project keep the taller form.
        let popup_area = if is_header {
            Self::centered_rect_fixed(60, 5, f.area())
        } else {
            Self::centered_rect(50, 60, f.area())
        };
        f.render_widget(ratatui::widgets::Clear, popup_area);

        let footer = if is_header {
            " Enter=save  Esc=cancel "
        } else {
            " Tab=next  Ctrl+S=save  Esc=cancel "
        };
        let main_block = Block::default()
            .borders(Borders::ALL)
            .title(modal_title)
            .title_bottom(Line::from(footer).centered())
            .border_style(Style::default().fg(t.accent_hover))
            .style(Style::default().bg(t.bg_app));
        f.render_widget(main_block, popup_area);

        let inner = popup_area.inner(Margin {
            horizontal: 1,
            vertical: 1,
        });

        // Headers: single 3-line Name field. Area/Project: Name + Position dropdown.
        let chunks = if is_header {
            Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(3)])
                .split(inner)
        } else {
            Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(3), Constraint::Min(3)])
                .split(inner)
        };

        // Helper: styled field block
        let field_block = |title: &str, active: bool| -> Block<'static> {
            let border_color = if active { t.warning } else { t.border_primary };
            let title_style = if active {
                Style::default().fg(t.warning).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(t.text_tertiary)
            };
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(border_color))
                .title(Span::styled(title.to_string(), title_style))
        };

        // Name field (with cursor)
        let name_active = form.active_field == CreateEntityField::Name;
        let name_inner_w = chunks[0].width.saturating_sub(2) as usize;
        // Byte cursor → char index for the char walk below.
        let cursor_pos = byte_cursor_to_char_index(&form.name, form.name_cursor);
        let scroll_offset = (cursor_pos + 1).saturating_sub(name_inner_w);
        let visible_name: String = form.name.chars().skip(scroll_offset).collect();
        let name_line = if name_active {
            let cursor_in_visible = cursor_pos.saturating_sub(scroll_offset);
            let before: String = visible_name.chars().take(cursor_in_visible).collect();
            let cursor_ch: String = visible_name
                .chars()
                .nth(cursor_in_visible)
                .map_or(" ".to_string(), |c| c.to_string());
            let after: String = visible_name.chars().skip(cursor_in_visible + 1).collect();
            Line::from(vec![
                Span::styled(before, Style::default().fg(t.text_primary)),
                Span::styled(cursor_ch, Style::default().bg(t.warning).fg(t.bg_app)),
                Span::styled(after, Style::default().fg(t.text_primary)),
            ])
        } else {
            Line::from(Span::styled(
                visible_name,
                Style::default().fg(t.text_primary),
            ))
        };
        let name_label = if is_header {
            " 󰏫 Title "
        } else {
            " 󰏫 Name "
        };
        f.render_widget(
            Paragraph::new(name_line).block(field_block(name_label, name_active)),
            chunks[0],
        );

        // Header mode: no Position dropdown — the header is placed immediately above
        // the selected task, inheriting its project/area.
        if is_header {
            return;
        }

        // Position/Area dropdown
        let pos_active = form.active_field == CreateEntityField::Position;
        let pos_block = field_block(position_label, pos_active);
        let pos_inner = pos_block.inner(chunks[1]);
        f.render_widget(pos_block, chunks[1]);

        let visible_count = pos_inner.height as usize;
        // Scroll to keep selection visible
        let scroll_offset = if form.selected_option >= visible_count {
            form.selected_option - visible_count + 1
        } else {
            0
        };

        let option_items: Vec<ListItem> = form
            .options
            .iter()
            .enumerate()
            .skip(scroll_offset)
            .take(visible_count)
            .map(|(i, (_id, label))| {
                let marker = if i == form.selected_option {
                    "› "
                } else {
                    "  "
                };
                let style = if i == form.selected_option {
                    Style::default().fg(t.bg_app).bg(t.accent_primary)
                } else {
                    Style::default().fg(t.text_primary)
                };
                ListItem::new(format!("{}{}", marker, normalize_emoji_for_display(label)))
                    .style(style)
            })
            .collect();

        f.render_widget(List::new(option_items), pos_inner);
    }
}
