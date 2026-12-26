//! Date formatting helpers for compact task metadata.

use crate::app::App;
use crate::core::date_condense::{compact_task_date, condensed, local_today};
use crate::core::view_prefs::DueDateDisplay;

impl App {
    /// A task row's due date, in the device's due-date display preference.
    pub(crate) fn format_due_label(&self, due_date_str: &str) -> String {
        match self.display.due_date {
            DueDateDisplay::Relative => Self::format_due_date(due_date_str),
            DueDateDisplay::Absolute => condensed(due_date_str, local_today()),
        }
    }

    /// A start / due date for a row: weekday for the next six days, else the
    /// condensed day (`core::date_condense`), read as the local calendar day.
    pub(crate) fn format_due_date(due_date_str: &str) -> String {
        compact_task_date(due_date_str, local_today())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_due_date_far_future() {
        let result = App::format_due_date("2099-12-25T00:00:00Z");
        assert_eq!(result, "2099");
    }

    #[test]
    fn test_format_due_date_invalid() {
        let result = App::format_due_date("not a date");
        assert_eq!(result, "not a date");
    }

    #[test]
    fn test_format_due_date_empty() {
        let result = App::format_due_date("");
        assert_eq!(result, "");
    }

    #[test]
    fn absolute_display_never_shows_a_weekday() {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        let in_three = (local_today() + chrono::Duration::days(3))
            .format("%Y-%m-%d")
            .to_string();
        let weekday = (local_today() + chrono::Duration::days(3))
            .format("%a")
            .to_string();
        assert_eq!(app.format_due_label(&in_three), weekday);
        app.display.due_date = DueDateDisplay::Absolute;
        assert_eq!(
            app.format_due_label(&in_three),
            condensed(&in_three, local_today())
        );
        assert_ne!(app.format_due_label(&in_three), weekday);
    }

    #[test]
    fn a_date_only_value_is_read_too() {
        assert_eq!(App::format_due_date("2099-12-25"), "2099");
    }
}
