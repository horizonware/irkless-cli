//! GTD view filters — mirrors TUI sidebar navigation logic.

use chrono::NaiveDate;

use crate::core::gtd;
use crate::models::Task;

/// Open tasks in Today: the TUI's matcher (`gtd::matches_today_list`) — the
/// Today status, an arrival since the account's cutoff `since`, or due soon.
/// Recurring templates are never Today rows.
pub(crate) fn today(tasks: &[Task], today: NaiveDate, since: Option<NaiveDate>) -> Vec<Task> {
    tasks
        .iter()
        .filter(|t| !t.is_completed && !t.is_template && gtd::matches_today_list(t, today, since))
        .cloned()
        .collect()
}

pub(crate) fn inbox(tasks: &[Task]) -> Vec<Task> {
    tasks
        .iter()
        .filter(|t| t.is_in_inbox && !t.is_completed)
        .cloned()
        .collect()
}

pub(crate) fn anytime(tasks: &[Task]) -> Vec<Task> {
    tasks
        .iter()
        .filter(|t| t.is_anytime && !t.is_completed)
        .cloned()
        .collect()
}

pub(crate) fn upcoming(tasks: &[Task]) -> Vec<Task> {
    tasks
        .iter()
        .filter(|t| t.is_scheduled && !t.is_completed)
        .cloned()
        .collect()
}

pub(crate) fn someday(tasks: &[Task]) -> Vec<Task> {
    tasks
        .iter()
        .filter(|t| t.is_in_someday_maybe && !t.is_completed)
        .cloned()
        .collect()
}

pub(crate) fn waiting(tasks: &[Task]) -> Vec<Task> {
    tasks
        .iter()
        .filter(|t| t.is_waiting_for && !t.is_completed)
        .cloned()
        .collect()
}

pub(crate) fn delegated(tasks: &[Task]) -> Vec<Task> {
    tasks
        .iter()
        .filter(|t| t.is_delegated && !t.is_completed)
        .cloned()
        .collect()
}

pub(crate) fn logbook(tasks: &[Task]) -> Vec<Task> {
    tasks.iter().filter(|t| t.is_completed).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str) -> Task {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "title": id,
        }))
        .unwrap()
    }

    fn flag(id: &str, key: &str) -> Task {
        let mut t = task(id);
        match key {
            "today" => t.is_in_today = true,
            "inbox" => t.is_in_inbox = true,
            "anytime" => t.is_anytime = true,
            "scheduled" => t.is_scheduled = true,
            "someday" => t.is_in_someday_maybe = true,
            "waiting" => t.is_waiting_for = true,
            "delegated" => t.is_delegated = true,
            "completed" => t.is_completed = true,
            _ => panic!("unknown flag {key}"),
        }
        t
    }

    #[test]
    fn today_includes_only_today_flagged_uncompleted() {
        let mut a = flag("a", "today");
        let b = flag("b", "today");
        let c = flag("c", "inbox");
        a.is_completed = true; // today + completed → excluded
        let out = today(&[a, b, c], day("2026-07-06"), None);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "b");
    }

    fn day(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn starting(id: &str, start: &str) -> Task {
        let mut t = task(id);
        t.start_date = Some(start.into());
        t
    }

    /// `irkless today` matches the TUI: arrivals back to the cutoff (any
    /// status), due soon, never a template.
    #[test]
    fn today_matches_the_tui_today_list() {
        let now = day("2026-07-06");
        let since = Some(day("2026-07-01"));
        let mut someday = starting("someday", "2026-07-03");
        someday.is_in_someday_maybe = true;
        let mut due = task("due");
        due.due_date = Some("2026-07-07".into());
        let mut template = starting("template", "2026-07-03");
        template.is_template = true;
        let tasks = [
            flag("flag", "today"),
            someday,
            starting("old", "2026-06-30"),
            starting("future", "2026-07-07"),
            due,
            template,
        ];
        let ids = |out: Vec<Task>| out.into_iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ids(today(&tasks, now, since)), ["flag", "someday", "due"]);
        // Unknown cutoff: the exact-day rule.
        assert_eq!(ids(today(&tasks, now, None)), ["flag", "due"]);
        let arrival_day = [starting("a", "2026-07-06")];
        assert_eq!(ids(today(&arrival_day, now, None)), ["a"]);
    }

    #[test]
    fn inbox_filters_to_inbox_only() {
        let out = inbox(&[flag("a", "inbox"), flag("b", "today")]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "a");
    }

    #[test]
    fn anytime_filters_to_anytime_only() {
        let out = anytime(&[flag("a", "anytime"), flag("b", "inbox")]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "a");
    }

    #[test]
    fn upcoming_filters_to_scheduled() {
        let out = upcoming(&[flag("a", "scheduled"), flag("b", "today")]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "a");
    }

    #[test]
    fn someday_filters_to_someday_maybe() {
        let out = someday(&[flag("a", "someday"), flag("b", "anytime")]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "a");
    }

    #[test]
    fn waiting_filters_to_waiting_for() {
        let out = waiting(&[flag("a", "waiting"), flag("b", "delegated")]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "a");
    }

    #[test]
    fn delegated_filters_to_delegated() {
        let out = delegated(&[flag("a", "delegated"), flag("b", "waiting")]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "a");
    }

    #[test]
    fn logbook_includes_only_completed() {
        let out = logbook(&[flag("a", "completed"), flag("b", "today")]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "a");
    }

    #[test]
    fn all_filters_exclude_completed_except_logbook() {
        let mut t = flag("done", "today");
        t.is_completed = true;
        let mut s = flag("done2", "someday");
        s.is_completed = true;
        assert!(today(&[t.clone()], day("2026-07-06"), None).is_empty());
        assert!(someday(&[s]).is_empty());
        assert_eq!(logbook(&[t]).len(), 1);
    }

    #[test]
    fn empty_input_returns_empty() {
        assert!(today(&[], day("2026-07-06"), None).is_empty());
        assert!(inbox(&[]).is_empty());
        assert!(logbook(&[]).is_empty());
    }
}
