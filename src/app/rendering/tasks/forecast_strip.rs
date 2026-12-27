//! The Forecast view's date strip: a fortnight of columns above the task list.
//!
//! Three stacked rows — weekday abbreviation, day number, and a numbered-circle
//! glyph counting the tasks due that day — plus a closing rule. Each column's
//! screen rect is recorded in `forecast.strip_rects` so clicks can be mapped
//! back to a date. Returns empty unless the Forecast view is showing.

use chrono::{Datelike, Duration, Local, NaiveDate};
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::app::{App, SidebarView};
use crate::models::Task;

impl App {
    /// Build the forecast date strip, and record each column's hit-test rect.
    pub(super) fn forecast_strip_lines(
        &mut self,
        area: Rect,
        available_w: usize,
    ) -> Vec<Line<'static>> {
        let mut header_lines: Vec<Line> = Vec::new();

        if self.sidebar.view == SidebarView::Forecast {
            let today = Local::now().date_naive();
            let strip_start = today - Duration::days(2);
            let strip_days = 14i64;

            let (interval_start, interval_end) =
                Self::interval_date_range(&self.forecast.interval, self.forecast.extend_weeks);

            let mut day_spans: Vec<Span> = Vec::new();
            let mut date_spans: Vec<Span> = Vec::new();
            let mut indicator_spans: Vec<Span> = Vec::new();
            self.forecast.strip_rects.clear();

            let col_width = 5u16; // "Mon  " = 5 chars per column
            for i in 0..strip_days {
                let date = strip_start + Duration::days(i);
                let is_today = date == today;
                let is_selected = self.forecast.selected_date == Some(date);
                // When no single date is selected, highlight dates in the active interval
                let in_interval = self.forecast.selected_date.is_none()
                    && date >= interval_start
                    && date <= interval_end;

                // Day name (3 chars + 2 pad)
                let day_name = date.format("%a").to_string();
                let day_num = format!("{:>2}", date.day());

                let (day_style, num_style) = if is_selected {
                    (
                        Style::default()
                            .fg(self.current_theme.bg_app)
                            .bg(self.current_theme.accent_primary)
                            .add_modifier(Modifier::BOLD),
                        Style::default()
                            .fg(self.current_theme.bg_app)
                            .bg(self.current_theme.accent_primary)
                            .add_modifier(Modifier::BOLD),
                    )
                } else if is_today && in_interval {
                    (
                        Style::default()
                            .fg(self.current_theme.warning)
                            .bg(self.current_theme.accent_subtle)
                            .add_modifier(Modifier::BOLD),
                        Style::default()
                            .fg(self.current_theme.warning)
                            .bg(self.current_theme.accent_subtle)
                            .add_modifier(Modifier::BOLD),
                    )
                } else if in_interval {
                    (
                        Style::default()
                            .fg(self.current_theme.text_primary)
                            .bg(self.current_theme.accent_subtle),
                        Style::default()
                            .fg(self.current_theme.text_primary)
                            .bg(self.current_theme.accent_subtle),
                    )
                } else if is_today {
                    (
                        Style::default()
                            .fg(self.current_theme.warning)
                            .add_modifier(Modifier::BOLD),
                        Style::default()
                            .fg(self.current_theme.warning)
                            .add_modifier(Modifier::BOLD),
                    )
                } else {
                    (
                        Style::default().fg(self.current_theme.text_secondary),
                        Style::default().fg(self.current_theme.text_primary),
                    )
                };

                day_spans.push(Span::styled(format!("{day_name:<5}"), day_style));
                date_spans.push(Span::styled(format!("{day_num:<5}"), num_style));

                // Task indicator: numbered circle glyph showing count of tasks due
                let task_count = self.forecast_due_count(date);
                let indicator = count_glyph(task_count);
                let ind_style = if task_count > 0 && is_today {
                    Style::default().fg(self.current_theme.warning)
                } else if task_count > 0 {
                    Style::default().fg(self.current_theme.accent_primary)
                } else {
                    Style::default()
                };
                indicator_spans.push(Span::styled(format!("{indicator:<5}"), ind_style));

                let strip_x = area.x + 1 + (i as u16 * col_width);
                self.forecast
                    .strip_rects
                    .push((date, Rect::new(strip_x, area.y + 1, col_width, 3)));
            }

            header_lines.push(Line::from(day_spans));
            header_lines.push(Line::from(date_spans));
            header_lines.push(Line::from(indicator_spans));
            header_lines.push(Line::from(Span::styled(
                "─".repeat(available_w),
                Style::default().fg(self.current_theme.text_tertiary),
            )));
        }

        header_lines
    }

    /// Outstanding tasks due on `date`: the count under a strip column.
    fn forecast_due_count(&self, date: NaiveDate) -> usize {
        (self.data.tasks.iter())
            // A recurring template is the series' hidden source row; only
            // its instances are due (web parity).
            .filter(|t| !t.is_completed && !t.is_logged && !t.is_template)
            .filter(|t| due_date(t) == Some(date))
            .count()
    }
}

/// A task's due date, ignoring any time part.
fn due_date(t: &Task) -> Option<NaiveDate> {
    t.due_date
        .as_ref()
        .and_then(|d| NaiveDate::parse_from_str(d.split('T').next().unwrap_or(d), "%Y-%m-%d").ok())
}

/// Numbered-circle glyph for a day's task count. Counts of 10 or more all get
/// the "9+" glyph; zero gets a blank so the column keeps its width.
const fn count_glyph(count: usize) -> &'static str {
    match count {
        0 => " ",
        1 => "\u{F0CA0}", // nf-md-numeric_1_circle
        2 => "\u{F0CA2}", // nf-md-numeric_2_circle
        3 => "\u{F0CA4}", // nf-md-numeric_3_circle
        4 => "\u{F0CA6}", // nf-md-numeric_4_circle
        5 => "\u{F0CA8}", // nf-md-numeric_5_circle
        6 => "\u{F0CAA}", // nf-md-numeric_6_circle
        7 => "\u{F0CAC}", // nf-md-numeric_7_circle
        8 => "\u{F0CAE}", // nf-md-numeric_8_circle
        9 => "\u{F0CB0}", // nf-md-numeric_9_circle
        _ => "\u{F0CB2}", // nf-md-numeric_9_plus_circle
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn due(id: &str, date: &str) -> Task {
        Task {
            id: id.to_string(),
            title: id.to_string(),
            due_date: Some(date.to_string()),
            ..Task::default()
        }
    }

    #[test]
    fn strip_counts_recurring_instances_not_their_template() {
        let template = Task {
            is_template: true,
            ..due("tpl", "2026-12-28")
        };
        let instance = Task {
            template_id: Some("tpl".to_string()),
            ..due("i1", "2026-12-28T09:00:00+00:00")
        };
        let app = App::new(vec![], vec![], vec![template, instance], vec![], None);
        let day = NaiveDate::from_ymd_opt(2026, 12, 28).expect("valid date");
        assert_eq!(app.forecast_due_count(day), 1, "only the instance is due");
    }

    #[test]
    fn strip_counts_leave_projected_repeats_out() {
        let today = chrono::Local::now().date_naive();
        let tomorrow = today + chrono::Duration::days(1);
        let template: Task = serde_json::from_value(serde_json::json!({
            "id": "tpl", "title": "Daily", "isTemplate": true,
            "recurrence": {"repeatMode": "schedule", "rruleString": "FREQ=DAILY",
                "dateAnchor": "due_date", "dtstart": today.format("%Y-%m-%d").to_string(),
                "exdates": []},
        }))
        .expect("valid template");
        let mut app = App::new(vec![], vec![], vec![template], vec![], None);
        app.sidebar.view = crate::app::SidebarView::Forecast;
        app.rebuild_sidebar();
        assert!(
            app.get_grouped_tasks()
                .iter()
                .any(|i| matches!(i, crate::app::DisplayItem::Ghost(_))),
            "tomorrow has a repeat"
        );
        assert_eq!(app.forecast_due_count(tomorrow), 0, "but no count");
    }
}
