//! The Info pane's LexoRank debug dump, shown only in debug builds.
//!
//! Prints the selected task's raw `order` string and its immediate neighbours
//! in global rank order — the fastest way to spot rank corruption or a
//! rebalance that did not take.

use ratatui::{
    style::Style,
    text::{Line, Span},
};

use crate::app::App;
use crate::models::Task;

impl App {
    /// Build the debug section. Empty unless `crate::app::DEBUG` is set.
    pub(super) fn info_debug_lines(
        &self,
        task: &Task,
        available_width: usize,
    ) -> Vec<Line<'static>> {
        let mut debug_lines: Vec<Line> = Vec::new();
        if crate::app::DEBUG {
            // 1. Raw order value
            let order_display = task.order.as_deref().unwrap_or("(none)");
            debug_lines.push(Line::from(vec![
                Span::styled(
                    "Order        ",
                    Style::default().fg(self.current_theme.text_tertiary),
                ),
                Span::styled(
                    order_display.to_string(),
                    Style::default().fg(self.current_theme.warning),
                ),
            ]));

            // 2. Neighbours — find prev/next by global LexoRank order (all tasks)
            let mut all_tasks: Vec<&crate::models::Task> = self.data.tasks.iter().collect();
            all_tasks.sort_by(crate::core::rank::compare_by_rank);

            // Find current task's position in the global sorted list
            if let Some(pos) = all_tasks.iter().position(|t| t.id == task.id) {
                let max_title = available_width.saturating_sub(20); // leave room for order value

                // Previous
                if pos > 0 {
                    let prev = all_tasks[pos - 1];
                    let prev_order = prev.order.as_deref().unwrap_or("(none)");
                    let prev_title: String = if prev.title.len() > max_title && max_title > 1 {
                        format!(
                            "{}…",
                            prev.title.chars().take(max_title - 1).collect::<String>()
                        )
                    } else {
                        prev.title.clone()
                    };
                    debug_lines.push(Line::from(vec![
                        Span::styled(
                            "  ↑ prev     ",
                            Style::default().fg(self.current_theme.text_tertiary),
                        ),
                        Span::styled(
                            format!("{prev_order} "),
                            Style::default().fg(self.current_theme.accent_primary),
                        ),
                        Span::styled(
                            prev_title,
                            Style::default().fg(self.current_theme.text_secondary),
                        ),
                    ]));
                } else {
                    debug_lines.push(Line::from(vec![
                        Span::styled(
                            "  ↑ prev     ",
                            Style::default().fg(self.current_theme.text_tertiary),
                        ),
                        Span::styled(
                            "(first)",
                            Style::default().fg(self.current_theme.text_tertiary),
                        ),
                    ]));
                }

                // Next
                if pos + 1 < all_tasks.len() {
                    let next = all_tasks[pos + 1];
                    let next_order = next.order.as_deref().unwrap_or("(none)");
                    let next_title: String = if next.title.len() > max_title && max_title > 1 {
                        format!(
                            "{}…",
                            next.title.chars().take(max_title - 1).collect::<String>()
                        )
                    } else {
                        next.title.clone()
                    };
                    debug_lines.push(Line::from(vec![
                        Span::styled(
                            "  ↓ next     ",
                            Style::default().fg(self.current_theme.text_tertiary),
                        ),
                        Span::styled(
                            format!("{next_order} "),
                            Style::default().fg(self.current_theme.accent_primary),
                        ),
                        Span::styled(
                            next_title,
                            Style::default().fg(self.current_theme.text_secondary),
                        ),
                    ]));
                } else {
                    debug_lines.push(Line::from(vec![
                        Span::styled(
                            "  ↓ next     ",
                            Style::default().fg(self.current_theme.text_tertiary),
                        ),
                        Span::styled(
                            "(last)",
                            Style::default().fg(self.current_theme.text_tertiary),
                        ),
                    ]));
                }
            }
        }

        debug_lines
    }
}
