//! Modal theme picker: vertical list grouped by `dark`/`light`, with j/k
//! navigation and a preview applied to the live UI while open.

use ratatui::{
    Frame,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::app::App;
use crate::theme;

impl App {
    pub(crate) fn render_theme_picker(&self, f: &mut Frame) {
        let area = Self::centered_rect(28, 42, f.area());
        f.render_widget(ratatui::widgets::Clear, area);

        let t = self.current_theme;
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(t.accent_primary))
            .style(Style::default().bg(t.bg_app))
            .title(Span::styled(
                " \u{F1B0C} Theme ",
                Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
            ))
            .title_bottom(Line::from(vec![
                Span::styled(" j/k", Style::default().fg(t.warning)),
                Span::styled(" navigate  ", Style::default().fg(t.text_secondary)),
                Span::styled("Enter", Style::default().fg(t.warning)),
                Span::styled(" select  ", Style::default().fg(t.text_secondary)),
                Span::styled("Esc", Style::default().fg(t.warning)),
                Span::styled(" cancel ", Style::default().fg(t.text_secondary)),
            ]));

        let inner = block.inner(area);
        f.render_widget(block, area);

        // Build themed list
        let mut lines: Vec<Line> = Vec::new();
        let mut last_variant = "";

        for (i, theme_entry) in theme::ALL_THEMES.iter().enumerate() {
            // Section header
            if theme_entry.variant != last_variant {
                if !last_variant.is_empty() {
                    lines.push(Line::from(""));
                }
                let header = if theme_entry.variant == "dark" {
                    "▾ DARK"
                } else {
                    "▾ LIGHT"
                };
                lines.push(Line::from(Span::styled(
                    format!("  {header}"),
                    Style::default()
                        .fg(t.text_tertiary)
                        .add_modifier(Modifier::BOLD),
                )));
                last_variant = theme_entry.variant;
            }

            let is_selected = i == self.theme_picker.index;
            let prefix = if is_selected { " ▸ " } else { "   " };
            let swatch = Span::styled("⬤  ", Style::default().fg(theme_entry.accent_primary));
            let name_style = if is_selected {
                Style::default()
                    .fg(t.text_primary)
                    .bg(t.bg_selected)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(t.text_secondary)
            };
            let category_style = Style::default().fg(t.text_tertiary);

            lines.push(Line::from(vec![
                Span::styled(prefix.to_string(), name_style),
                swatch,
                Span::styled(theme_entry.name.to_string(), name_style),
                Span::raw("  "),
                Span::styled(theme_entry.category.to_string(), category_style),
            ]));
        }

        // Render with scroll to keep selected visible
        let visible_height = inner.height as usize;
        let scroll = if self.theme_picker.index + 3 > visible_height {
            // Account for section headers (roughly add 2 for dark header + spacing, 2 more for light)
            let header_offset = if self.theme_picker.index >= 14 { 4 } else { 1 }; // after light header
            (self.theme_picker.index + header_offset).saturating_sub(visible_height / 2)
        } else {
            0
        };

        let paragraph = Paragraph::new(lines).scroll((scroll as u16, 0));
        f.render_widget(paragraph, inner);
    }
}
