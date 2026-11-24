//! The in-line month calendar shown in the Forecast sidebar: one multi-line
//! `ListItem` with today, and the active forecast interval, highlighted.

use chrono::{Datelike, Days, Local};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::ListItem,
};

use super::super::super::{App, SidebarItem};
use crate::core::month::month_start;

impl App {
    /// The `ForecastCalendar` row — a six-week mini calendar.
    pub(super) fn forecast_calendar_row(&self, item: &SidebarItem) -> Option<ListItem<'static>> {
        if !matches!(item, SidebarItem::ForecastCalendar) {
            return None;
        }
        let today = Local::now().date_naive();
        // Use navigable month (defaults to current month)
        let first_of_month = month_start(self.forecast.calendar_month);
        let days_in_month = u32::from(first_of_month.num_days_in_month());
        // Monday = 0, Sunday = 6
        let start_weekday = first_of_month.weekday().num_days_from_monday();

        // Compute interval date range for highlighting
        let (interval_start, interval_end) =
            Self::interval_date_range(&self.forecast.interval, self.forecast.extend_weeks);

        let header_style = Style::default()
            .fg(self.current_theme.text_primary)
            .add_modifier(Modifier::BOLD);
        let weekday_style = Style::default().fg(self.current_theme.text_tertiary);
        let day_style = Style::default().fg(self.current_theme.text_secondary);
        let today_style = Style::default()
            .fg(self.current_theme.bg_app)
            .bg(self.current_theme.warning)
            .add_modifier(Modifier::BOLD);
        let interval_style = Style::default()
            .fg(self.current_theme.bg_app)
            .bg(self.current_theme.accent_primary);
        let today_in_interval_style = Style::default()
            .fg(self.current_theme.bg_app)
            .bg(self.current_theme.warning)
            .add_modifier(Modifier::BOLD);

        let month_name = first_of_month.format("%B %Y").to_string();
        // Centre the month header with nav arrows
        let cal_width = 20usize; // "Mo Tu We Th Fr Sa Su" = 20 chars
        let nav_label = format!("\u{F0141} {month_name} \u{F0142}"); // nf-md-chevron_left / right
        let header_pad_l = cal_width.saturating_sub(nav_label.len()) / 2;
        let header_line = Line::from(vec![
            Span::raw(" ".repeat(header_pad_l)),
            Span::styled(nav_label, header_style),
        ]);

        let weekday_line = Line::from(vec![Span::styled("Mo Tu We Th Fr Sa Su", weekday_style)]);

        let mut lines = vec![header_line, weekday_line];

        // Build week rows
        let mut day = 1u32;
        for week in 0..6 {
            let mut spans = Vec::new();
            for dow in 0..7u32 {
                let cell_pos = week * 7 + dow;
                if cell_pos < start_weekday || day > days_in_month {
                    spans.push(Span::raw("   "));
                } else {
                    let date = first_of_month + Days::new(u64::from(day - 1));
                    let label = format!("{day:>2} ");
                    let in_interval = date >= interval_start && date <= interval_end;
                    if date == today && in_interval {
                        spans.push(Span::styled(label, today_in_interval_style));
                    } else if date == today {
                        spans.push(Span::styled(label, today_style));
                    } else if in_interval {
                        spans.push(Span::styled(label, interval_style));
                    } else {
                        spans.push(Span::styled(label, day_style));
                    }
                    day += 1;
                }
            }
            // Trim trailing space from the last span
            lines.push(Line::from(spans));
            if day > days_in_month {
                break;
            }
        }

        Some(ListItem::new(Text::from(lines)))
    }
}
