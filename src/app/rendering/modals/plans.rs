//! The Today-slot picker and the create-plan popover (`cli-plans` D7).
//! Keys are handled in `input/plans.rs`, actions in `app/plans.rs`.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::app::App;
use crate::app::plans::{PickerEntry, PlanField};
use crate::core::plans;

impl App {
    pub(crate) fn render_plan_picker(&self, f: &mut ratatui::Frame) {
        let Some(picker) = self.modals.plan_picker.as_ref() else {
            return;
        };
        let t = self.current_theme;
        let entries = self.plan_picker_entries();
        let height = u16::try_from(entries.len() + 3).unwrap_or(u16::MAX);
        let popup_area = Self::centered_rect_fixed(40, height, f.area());
        f.render_widget(ratatui::widgets::Clear, popup_area);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                " Today slot ",
                Style::default()
                    .fg(t.accent_primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_bottom(Line::from(" Enter = choose  Esc = close ").centered())
            .border_style(Style::default().fg(t.accent_primary))
            .style(Style::default().bg(t.bg_app));
        let inner = block.inner(popup_area);
        f.render_widget(block, popup_area);

        let mut lines = Vec::with_capacity(entries.len() + 1);
        for (i, entry) in entries.iter().enumerate() {
            if *entry == PickerEntry::Create {
                lines.push(Line::from(Span::styled(
                    "─".repeat(usize::from(inner.width)),
                    Style::default().fg(t.text_secondary),
                )));
            }
            let mark = if self.picker_entry_is_current(entry) {
                "● "
            } else {
                "  "
            };
            let style = if i == picker.selected {
                Style::default()
                    .fg(t.accent_primary)
                    .add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                Style::default().fg(t.text_primary)
            };
            lines.push(Line::from(vec![
                Span::styled(mark, Style::default().fg(t.accent_primary)),
                Span::styled(self.picker_entry_label(entry), style),
            ]));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }

    pub(crate) fn render_plan_create(&self, f: &mut ratatui::Frame) {
        let Some(state) = self.modals.plan_create.as_ref() else {
            return;
        };
        let t = self.current_theme;
        let popup_area = Self::centered_rect_fixed(52, 8, f.area());
        f.render_widget(ratatui::widgets::Clear, popup_area);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                " New plan ",
                Style::default()
                    .fg(t.accent_primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_bottom(Line::from(" Tab = field  Enter = save  Esc = cancel ").centered())
            .border_style(Style::default().fg(t.accent_primary))
            .style(Style::default().bg(t.bg_app));
        let inner = block.inner(popup_area);
        f.render_widget(block, popup_area);

        let label = |field: PlanField, text: &'static str| {
            let style = if state.field == field {
                Style::default()
                    .fg(t.accent_primary)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(t.text_secondary)
            };
            Span::styled(text, style)
        };
        let cursor = if state.field == PlanField::Name {
            "\u{258F}"
        } else {
            ""
        };
        let mut lines = vec![
            Line::from(vec![
                label(PlanField::Name, "Name:  "),
                Span::styled(
                    format!("{}{cursor}", state.name),
                    Style::default().fg(t.text_primary),
                ),
            ]),
            Line::from(vec![
                label(PlanField::IncludeDue, "Include any due task:  "),
                Span::styled(
                    if state.include_due { "[x]" } else { "[ ]" },
                    Style::default().fg(t.text_primary),
                ),
                Span::styled("  Space", Style::default().fg(t.text_secondary)),
            ]),
            Line::from(vec![
                label(PlanField::Glyph, "Glyph: "),
                Span::styled(
                    format!("‹ {} ›", plans::glyph_for(Some(state.glyph))),
                    Style::default()
                        .fg(t.text_primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("  {}  ← / →", state.glyph),
                    Style::default().fg(t.text_secondary),
                ),
            ]),
        ];
        if let Some(error) = &state.error {
            lines.push(Line::from(Span::styled(
                error.clone(),
                Style::default().fg(t.error),
            )));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }
}
