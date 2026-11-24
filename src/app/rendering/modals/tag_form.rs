//! Tag create / edit form (`InputMode::TagForm`): name, colour (swatch row,
//! hex field), parent picker. Field blocks and the caret come from the task
//! form so all forms look alike.

use ratatui::{
    layout::{Constraint, Direction, Layout, Margin},
    style::Style,
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use super::task_form::input_cursor_spans;
use crate::app::display::text_cursor::byte_cursor_to_char_index;
use crate::app::forms::project_form::LineField;
use crate::app::hex_to_color;
use crate::app::{App, SWATCHES, TagFormField, TagFormState};

impl App {
    pub(crate) fn render_tag_form_modal(&mut self, f: &mut ratatui::Frame) {
        let Some(form) = self.modals.tag_form.take() else {
            return;
        };
        let t = self.current_theme;
        let popup = Self::centered_rect_fixed(72, 19, f.area());
        f.render_widget(ratatui::widgets::Clear, popup);
        let title = if form.tag_id.is_some() {
            " \u{F02B} Edit Tag "
        } else {
            " \u{F02B} New Tag "
        };
        f.render_widget(
            Block::default()
                .borders(Borders::ALL)
                .title(title)
                .title_bottom(
                    Line::from(
                        " Tab=next  \u{2190}\u{2192}=colour  j/k=parent  Enter/Ctrl+S=save  Esc=cancel ",
                    )
                    .centered(),
                )
                .border_style(Style::default().fg(t.accent_hover))
                .style(Style::default().bg(t.bg_app)),
            popup,
        );
        let inner = popup.inner(Margin {
            horizontal: 1,
            vertical: 1,
        });
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Length(3),
                Constraint::Length(3),
                Constraint::Min(5),
            ])
            .split(inner);

        let name = self.tag_line(&form, TagFormField::Name, &form.name, String::new());
        self.tag_field(f, &form, TagFormField::Name, " Name ", name, rows[0]);

        // Swatch row: [none] then the fifteen, the chosen one bracketed.
        let slot = form.swatch_slot();
        let mut spans = vec![Span::styled(
            if slot == Some(0) { "[none]" } else { " none " },
            Style::default().fg(t.text_tertiary),
        )];
        for (i, (_, hex)) in SWATCHES.iter().enumerate() {
            let color = hex_to_color(hex).unwrap_or(t.text_tertiary);
            let chosen = slot == Some(i + 1);
            spans.push(Span::raw(if chosen { "[" } else { " " }));
            spans.push(Span::styled("\u{25CF}", Style::default().fg(color)));
            spans.push(Span::raw(if chosen { "]" } else { " " }));
        }
        self.tag_field(
            f,
            &form,
            TagFormField::Swatch,
            " Colour ",
            Line::from(spans),
            rows[1],
        );

        let hint = match (slot, form.hex.text.trim().is_empty()) {
            (Some(i), false) if i > 0 => format!("  {}", SWATCHES[i - 1].0),
            (None, _) => "  custom".to_string(),
            _ => "  #RRGGBB, or blank for none".to_string(),
        };
        let hex = self.tag_line(&form, TagFormField::Hex, &form.hex, hint);
        self.tag_field(f, &form, TagFormField::Hex, " Hex ", hex, rows[2]);

        // Parent: a window of the picker around the selection.
        let visible = usize::from(rows[3].height.saturating_sub(2)).max(1);
        let start = form
            .parent_index
            .saturating_sub(visible - 1)
            .min(form.parents.len().saturating_sub(visible));
        let lines: Vec<Line> = form
            .parents
            .iter()
            .enumerate()
            .skip(start)
            .take(visible)
            .map(|(i, (_, label))| {
                let selected = i == form.parent_index;
                Line::from(Span::styled(
                    format!("{} {label}", if selected { "\u{203A}" } else { " " }),
                    if selected {
                        Style::default().fg(t.text_primary).bg(t.bg_surface)
                    } else {
                        Style::default().fg(t.text_secondary)
                    },
                ))
            })
            .collect();
        self.tag_field(
            f,
            &form,
            TagFormField::Parent,
            " Parent ",
            Line::default(),
            rows[3],
        );
        f.render_widget(
            Paragraph::new(lines),
            rows[3].inner(Margin {
                horizontal: 1,
                vertical: 1,
            }),
        );

        self.modals.tag_form = Some(form);
    }

    /// One bordered field; a field a refused save pointed at gets the error
    /// colour.
    fn tag_field(
        &self,
        f: &mut ratatui::Frame,
        form: &TagFormState,
        field: TagFormField,
        title: &str,
        line: Line<'static>,
        rect: ratatui::layout::Rect,
    ) {
        let mut block = self.task_form_field_block(title, form.field == field);
        if form.error.as_ref().is_some_and(|(bad, _)| *bad == field) {
            block = block.border_style(Style::default().fg(self.current_theme.error));
        }
        f.render_widget(Paragraph::new(line).block(block), rect);
    }

    fn tag_line(
        &self,
        form: &TagFormState,
        field: TagFormField,
        value: &LineField,
        hint: String,
    ) -> Line<'static> {
        let t = self.current_theme;
        let mut spans = if form.field == field {
            let cursor = byte_cursor_to_char_index(&value.text, value.cursor);
            input_cursor_spans(&value.text, cursor, t, t.text_primary)
        } else {
            vec![Span::styled(
                value.text.clone(),
                Style::default().fg(t.text_primary),
            )]
        };
        if !hint.is_empty() {
            spans.push(Span::styled(hint, Style::default().fg(t.accent_subtle)));
        }
        Line::from(spans)
    }
}
