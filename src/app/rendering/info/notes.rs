//! The Info pane's notes section: lightweight markdown rendered to styled
//! lines, plus the scroll bookkeeping the pane needs to draw it.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::app::App;

impl App {
    /// Render a task's or project's notes to styled lines. Empty when there
    /// are none.
    pub(super) fn info_notes_lines<'a>(
        &self,
        notes: Option<&'a String>,
        available_width: usize,
    ) -> Vec<Line<'a>> {
        let mut notes_lines: Vec<Line<'a>> = Vec::new();
        if let Some(notes) = notes
            && !notes.trim().is_empty()
        {
            for line in notes.lines() {
                let (text, style) = if line.trim().starts_with("# ") {
                    (
                        line.to_string(),
                        Some(
                            Style::default()
                                .fg(self.current_theme.success)
                                .add_modifier(Modifier::BOLD),
                        ),
                    )
                } else if line.trim().starts_with("## ") {
                    (
                        line.to_string(),
                        Some(
                            Style::default()
                                .fg(self.current_theme.accent_primary)
                                .add_modifier(Modifier::BOLD),
                        ),
                    )
                } else if line.trim().starts_with("### ") {
                    (
                        line.to_string(),
                        Some(
                            Style::default()
                                .fg(self.current_theme.info)
                                .add_modifier(Modifier::BOLD),
                        ),
                    )
                } else if line.contains("**") || line.contains('*') || line.contains('`') {
                    notes_lines.push(Self::parse_markdown_line(line, self.current_theme));
                    continue;
                } else if line.trim().starts_with("> ") {
                    (
                        line.to_string(),
                        Some(
                            Style::default()
                                .fg(self.current_theme.warning)
                                .add_modifier(Modifier::ITALIC),
                        ),
                    )
                } else if line.trim().starts_with("- ") || line.trim().starts_with("* ") {
                    (
                        line.to_string(),
                        Some(Style::default().fg(self.current_theme.text_primary)),
                    )
                } else {
                    (
                        line.to_string(),
                        Some(Style::default().fg(self.current_theme.text_secondary)),
                    )
                };

                // Word-wrap
                let wrap_width = available_width;
                let mut rem = text.as_str();
                while !rem.is_empty() {
                    let (chunk, rest) = if rem.len() <= wrap_width {
                        (rem, "")
                    } else {
                        let mut boundary = wrap_width;
                        while boundary > 0 && !rem.is_char_boundary(boundary) {
                            boundary -= 1;
                        }
                        match rem[..boundary].rfind(' ') {
                            Some(pos) => (&rem[..pos], rem[pos + 1..].trim_start()),
                            None => (&rem[..boundary], &rem[boundary..]),
                        }
                    };
                    let line_content = if let Some(s) = style {
                        Line::from(Span::styled(chunk.to_string(), s))
                    } else {
                        Line::from(Span::styled(
                            chunk.to_string(),
                            Style::default().fg(self.current_theme.text_secondary),
                        ))
                    };
                    notes_lines.push(line_content);
                    rem = rest;
                }
            }
        }

        notes_lines
    }
}
