//! Forecast view: interval date-range arithmetic, the fixed forecast
//! sidebar item list, and the due-date-bucketed task list for the current
//! forecast mode (interval / single date / past / future). Past and Future
//! group by wide period (`core::wide_periods`).

use super::super::{App, DisplayItem, ForecastInterval, ForecastMode, SidebarItem};
use crate::core::month;
use crate::core::wide_periods::{WideDirection, wide_period};
use crate::models::Task;

impl App {
    /// Calculate the date range for a given forecast interval.
    pub(crate) fn interval_date_range(
        interval: &ForecastInterval,
        extend_weeks: u32,
    ) -> (chrono::NaiveDate, chrono::NaiveDate) {
        use chrono::{Datelike, Duration, Local};

        let today = Local::now().date_naive();
        let (start, mut end) = match interval {
            ForecastInterval::Next14Days => (today, today + Duration::days(14)),
            ForecastInterval::Next30Days => (today, today + Duration::days(30)),
            ForecastInterval::ThisWeek => {
                let dow = i64::from(today.weekday().num_days_from_monday());
                (
                    today - Duration::days(dow),
                    today - Duration::days(dow) + Duration::days(6),
                )
            }
            ForecastInterval::NextWeek => {
                let dow = i64::from(today.weekday().num_days_from_monday());
                let mon = today - Duration::days(dow) + Duration::days(7);
                (mon, mon + Duration::days(6))
            }
            ForecastInterval::ThisMonth => (month::month_start(today), month::month_end(today)),
            ForecastInterval::NextMonth => {
                let first = month::next_month_start(today);
                (first, month::month_end(first))
            }
            ForecastInterval::ToEndOfYear => (today, month::year_end(today)),
        };
        // Apply extend weeks
        if extend_weeks > 0 {
            end += Duration::weeks(i64::from(extend_weeks));
        }
        (start, end)
    }

    /// Build the forecast sidebar items list.
    pub(crate) fn build_forecast_sidebar(
        _tasks: &[Task],
        _interval: &ForecastInterval,
    ) -> Vec<SidebarItem> {
        vec![
            SidebarItem::ForecastPast,
            SidebarItem::Divider,
            SidebarItem::ForecastCalendar,
            SidebarItem::Divider,
            SidebarItem::ForecastInterval(ForecastInterval::Next14Days, "Next 14 Days".to_string()),
            SidebarItem::ForecastInterval(ForecastInterval::Next30Days, "Next 30 Days".to_string()),
            SidebarItem::ForecastInterval(ForecastInterval::ThisWeek, "This Week".to_string()),
            SidebarItem::ForecastInterval(ForecastInterval::NextWeek, "Next Week".to_string()),
            SidebarItem::ForecastInterval(ForecastInterval::ThisMonth, "This Month".to_string()),
            SidebarItem::ForecastInterval(ForecastInterval::NextMonth, "Next Month".to_string()),
            SidebarItem::ForecastInterval(
                ForecastInterval::ToEndOfYear,
                "To End of Year".to_string(),
            ),
            SidebarItem::Divider,
            SidebarItem::ForecastExtend,
            SidebarItem::Divider,
            SidebarItem::ForecastFuture,
        ]
    }

    /// Get tasks for the current forecast view (interval, date selection, or past/future mode).
    pub(crate) fn get_forecast_tasks(&self) -> Vec<DisplayItem> {
        use chrono::Local;
        let today = Local::now().date_naive();
        let mut items = Vec::new();

        let parse_due = |t: &Task| -> Option<chrono::NaiveDate> {
            t.due_date.as_ref().and_then(|d| {
                chrono::NaiveDate::parse_from_str(d.split('T').next().unwrap_or(d), "%Y-%m-%d").ok()
            })
        };

        // Determine which tasks to show based on forecast mode + date selection
        let mut due_tasks: Vec<(&Task, chrono::NaiveDate)> = match self.forecast.mode {
            ForecastMode::Past => {
                // All overdue (due before today)
                self.data
                    .tasks
                    .iter()
                    .filter(|t| !t.is_completed && !t.is_logged)
                    .filter(|t| self.task_passes_filter(t))
                    .filter_map(|t| parse_due(t).map(|d| (t, d)))
                    .filter(|(_t, d)| *d < today)
                    .collect()
            }
            ForecastMode::Future => {
                // All tasks beyond current interval
                let (_, range_end) =
                    Self::interval_date_range(&self.forecast.interval, self.forecast.extend_weeks);
                self.data
                    .tasks
                    .iter()
                    .filter(|t| !t.is_completed && !t.is_logged)
                    .filter(|t| self.task_passes_filter(t))
                    .filter_map(|t| parse_due(t).map(|d| (t, d)))
                    .filter(|(_t, d)| *d > range_end)
                    .collect()
            }
            ForecastMode::Interval => {
                if let Some(selected_date) = self.forecast.selected_date {
                    // Single date filter
                    self.data
                        .tasks
                        .iter()
                        .filter(|t| !t.is_completed && !t.is_logged)
                        .filter(|t| self.task_passes_filter(t))
                        .filter_map(|t| parse_due(t).map(|d| (t, d)))
                        .filter(|(_t, d)| *d == selected_date)
                        .collect()
                } else {
                    // Full interval range
                    let (start, end) = Self::interval_date_range(
                        &self.forecast.interval,
                        self.forecast.extend_weeks,
                    );
                    self.data
                        .tasks
                        .iter()
                        .filter(|t| !t.is_completed && !t.is_logged)
                        .filter(|t| self.task_passes_filter(t))
                        .filter_map(|t| parse_due(t).map(|d| (t, d)))
                        .filter(|(_t, d)| *d >= start && *d <= end)
                        .collect()
                }
            }
        };

        due_tasks.sort_by_key(|(_t, d)| *d);

        // Past / Future: wide periods (months, rest of year, years).
        let wide = match self.forecast.mode {
            ForecastMode::Past => Some((WideDirection::Past, today - chrono::Duration::days(1))),
            ForecastMode::Future => {
                let (_, range_end) =
                    Self::interval_date_range(&self.forecast.interval, self.forecast.extend_weeks);
                Some((WideDirection::Future, range_end + chrono::Duration::days(1)))
            }
            ForecastMode::Interval => None,
        };
        if let Some((direction, first)) = wide {
            return Self::wide_period_items(&due_tasks, first, direction);
        }

        // Group by date using Upcoming-style buckets:
        // Today → Tomorrow → day names (within 7 days) → Next Week → month names → Later
        let end_of_this_week = today + chrono::Duration::days(7);
        let end_of_next_week = today + chrono::Duration::days(14);
        // Calculate end of next month for "Later" boundary
        let end_of_next_month = month::month_end(month::next_month_start(today));

        let mut current_group: Option<String> = None;
        for (task, date) in &due_tasks {
            // Determine which group this task belongs to
            let group = if *date < today {
                // Overdue — show with full date
                date.format("%A, %b %-d").to_string().to_uppercase()
            } else if *date == today {
                "TODAY".to_string()
            } else if *date == today + chrono::Duration::days(1) {
                "TOMORROW".to_string()
            } else if *date < end_of_this_week {
                // Within this week — show day name + date
                date.format("%A, %b %-d").to_string()
            } else if *date < end_of_next_week {
                "Next Week".to_string()
            } else if *date <= end_of_next_month {
                // Group by month name
                date.format("%B").to_string()
            } else {
                "Later".to_string()
            };

            if current_group.as_ref() != Some(&group) {
                if current_group.is_some() {
                    items.push(DisplayItem::Spacer);
                }
                items.push(DisplayItem::DateHeader(group.clone()));
                current_group = Some(group);
            }
            items.push(DisplayItem::Task(Box::new((*task).clone())));
        }

        items
    }

    /// Past / Future rows: a header per wide period, groups in display order,
    /// tasks by date inside each group.
    fn wide_period_items(
        due_tasks: &[(&Task, chrono::NaiveDate)],
        first: chrono::NaiveDate,
        direction: WideDirection,
    ) -> Vec<DisplayItem> {
        let mut groups: std::collections::BTreeMap<i64, (String, Vec<&Task>)> =
            std::collections::BTreeMap::new();
        for (task, date) in due_tasks {
            let period = wide_period(*date, first, direction);
            groups
                .entry(period.order)
                .or_insert_with(|| (period.label, Vec::new()))
                .1
                .push(task);
        }
        let mut items = Vec::new();
        for (label, tasks) in groups.into_values() {
            if !items.is_empty() {
                items.push(DisplayItem::Spacer);
            }
            items.push(DisplayItem::DateHeader(label));
            items.extend(
                tasks
                    .into_iter()
                    .map(|t| DisplayItem::Task(Box::new(t.clone()))),
            );
        }
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Local};

    fn task_due(id: &str, due: chrono::NaiveDate) -> Task {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": id, "dueDate": due.format("%Y-%m-%d").to_string(),
        }))
        .expect("valid task json")
    }

    fn headers(items: &[DisplayItem]) -> Vec<String> {
        items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::DateHeader(h) => Some(h.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn past_groups_by_wide_period_newest_first() {
        let today = Local::now().date_naive();
        let yesterday = today - Duration::days(1);
        let long_ago = today - Duration::days(800);
        let tasks = vec![
            task_due("old", long_ago),
            task_due("recent", yesterday),
            task_due("not-overdue", today + Duration::days(3)),
        ];
        let mut app = App::new(vec![], vec![], tasks, vec![], None);
        app.forecast.mode = ForecastMode::Past;

        let items = app.get_forecast_tasks();
        assert_eq!(
            headers(&items),
            vec![
                yesterday.format("%B %Y").to_string(),
                long_ago.format("%Y").to_string()
            ]
        );
    }

    #[test]
    fn future_groups_from_the_month_after_the_interval() {
        let today = Local::now().date_naive();
        let soon = today + Duration::days(15);
        let far = today + Duration::days(1200);
        let tasks = vec![
            task_due("far", far),
            task_due("soon", soon),
            task_due("in-range", today + Duration::days(5)),
        ];
        let mut app = App::new(vec![], vec![], tasks, vec![], None);
        app.forecast.mode = ForecastMode::Future;
        app.forecast.interval = ForecastInterval::Next14Days;
        app.forecast.extend_weeks = 0;

        let items = app.get_forecast_tasks();
        assert_eq!(
            headers(&items),
            vec![
                soon.format("%B %Y").to_string(),
                far.format("%Y").to_string()
            ]
        );
        assert_eq!(
            items
                .iter()
                .filter(|i| matches!(i, DisplayItem::Task(_)))
                .count(),
            2
        );
    }
}
