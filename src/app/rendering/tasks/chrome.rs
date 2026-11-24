//! The task pane's border furniture: the context title on the top-left, the
//! active-filter indicator on the top-right, and the shortcut bar along the
//! bottom (which the leap and drag hints temporarily replace).

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::app::rendering::{drag_hint_line, leap_hint_line};
use crate::app::{App, InputMode};

impl App {
    /// Top-left title: `" Tasks ── <context> "`, with the context name clipped
    /// to whatever the pane width leaves.
    pub(super) fn tasks_pane_title(&self, area: Rect) -> Line<'static> {
        let mut context_name = self.get_current_context_name();
        if self.status_grouping_active() {
            // Project / area / review titles are otherwise empty.
            context_name = if context_name.is_empty() {
                "grouped by status".to_string()
            } else {
                format!("{context_name} · grouped")
            };
        }
        if let Some(name) = self.focus_scope().and(self.focus_area_name()) {
            let label = format!("Focus: {}", crate::emoji::normalize_emoji_for_display(name));
            context_name = if context_name.is_empty() {
                label
            } else {
                format!("{context_name} · {label}")
            };
        }
        let pane_width = area.width.saturating_sub(2) as usize; // minus border chars

        if context_name.is_empty() {
            Line::from(Span::styled(
                " Tasks ",
                Style::default()
                    .fg(self.current_theme.warning)
                    .add_modifier(Modifier::BOLD),
            ))
        } else {
            // Format: " Tasks ── Context Name "
            // Truncate context name if needed
            let prefix = " Tasks ── ";
            let suffix = " ";
            let max_context_len = pane_width.saturating_sub(prefix.len() + suffix.len());

            let truncated_name = if context_name.len() > max_context_len && max_context_len > 3 {
                // Find a valid char boundary
                let mut end = max_context_len - 1;
                while end > 0 && !context_name.is_char_boundary(end) {
                    end -= 1;
                }
                format!("{}…", &context_name[..end])
            } else if max_context_len == 0 {
                String::new()
            } else {
                context_name
            };

            if truncated_name.is_empty() {
                Line::from(Span::styled(
                    " Tasks ",
                    Style::default()
                        .fg(self.current_theme.warning)
                        .add_modifier(Modifier::BOLD),
                ))
            } else {
                Line::from(vec![
                    Span::styled(
                        " Tasks ",
                        Style::default()
                            .fg(self.current_theme.warning)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("── ", Style::default().fg(self.current_theme.text_tertiary)),
                    Span::styled(truncated_name, Style::default().fg(self.current_theme.info)),
                    Span::raw(" "),
                ])
            }
        }
    }

    /// Top-right indicator naming the filters currently narrowing the list.
    pub(super) fn tasks_filter_title(&self) -> Line<'static> {
        let mut filter_spans: Vec<Span> = Vec::new();

        // "Mark Reviewed" button is now rendered inline in the header bar
        // (no longer in the border filter spans)

        {
            let (icon, label) = self.filters.status.filter_label();
            if !filter_spans.is_empty() {
                filter_spans.push(Span::styled(
                    "\u{F444} ",
                    Style::default().fg(self.current_theme.text_tertiary),
                ));
            }
            filter_spans.push(Span::styled(
                format!("{icon} "),
                Style::default().fg(self.current_theme.accent_primary),
            ));
            filter_spans.push(Span::styled(
                label.to_string(),
                Style::default()
                    .fg(self.current_theme.accent_primary)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        if self.filters.flagged {
            if !filter_spans.is_empty() {
                filter_spans.push(Span::styled(
                    " \u{F444} ",
                    Style::default().fg(self.current_theme.text_tertiary),
                ));
            }
            filter_spans.push(Span::styled(
                "\u{F0240} ",
                Style::default().fg(self.current_theme.warning),
            ));
            filter_spans.push(Span::styled(
                "Flagged",
                Style::default()
                    .fg(self.current_theme.warning)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        if self.filters.overdue {
            if !filter_spans.is_empty() {
                filter_spans.push(Span::styled(
                    " \u{F444} ",
                    Style::default().fg(self.current_theme.text_tertiary),
                ));
            }
            filter_spans.push(Span::styled(
                "\u{EAF2} ",
                Style::default().fg(self.current_theme.error),
            ));
            filter_spans.push(Span::styled(
                "Overdue",
                Style::default()
                    .fg(self.current_theme.error)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        if !filter_spans.is_empty() {
            filter_spans.push(Span::raw(" "));
        }
        Line::from(filter_spans)
    }

    /// Bottom shortcut bar, or the leap/drag hints when either is active.
    pub(super) fn tasks_bottom_line(&self) -> Line<'static> {
        let is_task_drag = matches!(self.input_mode, InputMode::Reorder)
            && self.reorder.drag.as_ref().is_some_and(|d| !d.is_sidebar);
        let leap_typed = if matches!(self.input_mode, InputMode::Leap) {
            self.modals.leap.as_ref().map(|s| s.typed.clone())
        } else {
            None
        };
        if let Some(t) = &leap_typed {
            leap_hint_line(self.current_theme, t)
        } else if is_task_drag {
            drag_hint_line(self.current_theme)
        } else {
            Line::from(vec![
                Span::styled(" n", Style::default().fg(self.current_theme.warning)),
                Span::styled(
                    " New  ",
                    Style::default().fg(self.current_theme.text_secondary),
                ),
                Span::styled("e", Style::default().fg(self.current_theme.warning)),
                Span::styled(
                    " Edit  ",
                    Style::default().fg(self.current_theme.text_secondary),
                ),
                Span::styled("/", Style::default().fg(self.current_theme.warning)),
                Span::styled(
                    " Find  ",
                    Style::default().fg(self.current_theme.text_secondary),
                ),
                Span::styled(";", Style::default().fg(self.current_theme.warning)),
                Span::styled(
                    " Leap  ",
                    Style::default().fg(self.current_theme.text_secondary),
                ),
                Span::styled("␣", Style::default().fg(self.current_theme.warning)),
                Span::styled(
                    " Complete  ",
                    Style::default().fg(self.current_theme.text_secondary),
                ),
                Span::styled("M", Style::default().fg(self.current_theme.warning)),
                Span::styled(
                    " Move  ",
                    Style::default().fg(self.current_theme.text_secondary),
                ),
                Span::styled("m…", Style::default().fg(self.current_theme.warning)),
                Span::styled(
                    " Mark  ",
                    Style::default().fg(self.current_theme.text_secondary),
                ),
                Span::styled("C…", Style::default().fg(self.current_theme.warning)),
                Span::styled(
                    " Create  ",
                    Style::default().fg(self.current_theme.text_secondary),
                ),
                Span::styled("T", Style::default().fg(self.current_theme.warning)),
                Span::styled(
                    " Theme  ",
                    Style::default().fg(self.current_theme.text_secondary),
                ),
                Span::styled("?", Style::default().fg(self.current_theme.warning)),
                Span::styled(
                    " Help ",
                    Style::default().fg(self.current_theme.text_secondary),
                ),
            ])
        }
    }
}
