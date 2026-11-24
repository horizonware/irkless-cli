//! GTD view filters — mirrors TUI sidebar navigation logic.

use crate::models::Task;

pub(crate) fn today(tasks: &[Task]) -> Vec<Task> {
    tasks
        .iter()
        .filter(|t| t.is_in_today && !t.is_completed)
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
        let out = today(&[a, b, c]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "b");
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
        assert!(today(&[t.clone()]).is_empty());
        assert!(someday(&[s]).is_empty());
        assert_eq!(logbook(&[t]).len(), 1);
    }

    #[test]
    fn empty_input_returns_empty() {
        assert!(today(&[]).is_empty());
        assert!(inbox(&[]).is_empty());
        assert!(logbook(&[]).is_empty());
    }
}
