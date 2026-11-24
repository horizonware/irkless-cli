//! Core GTD list identifiers and status-transition rules shared outside
//! the TUI sidebar.
//!
//! The transition functions implement the exclusive-status model from the
//! `standardize-gtd-transitions` OpenSpec change (design D1/D2): a task has
//! exactly one GTD status; defer/deadline/flag are orthogonal dimensions.
//! Every mutation site routes flag changes through these helpers so the CLI
//! never produces contradictory optimistic local state (the backend
//! normalises regardless). The retired `isScheduled` field is never written.

use crate::models::Task;
use chrono::NaiveDate;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GtdBox {
    Inbox,
    Today,
    Scheduled,
    Anytime,
    SomedayMaybe,
    WaitingFor,
    Delegated,
}

/// The six mutually exclusive GTD statuses (design D1). `Scheduled` is a
/// derived view (future `startDate`), never a status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GtdStatus {
    Inbox,
    Today,
    Anytime,
    Someday,
    Waiting,
    Delegated,
}

/// True when any of the six status flags is set (web `hasOwnGtdStatus`).
pub(crate) const fn has_own_status(task: &Task) -> bool {
    task.is_in_inbox
        || task.is_in_today
        || task.is_anytime
        || task.is_in_someday_maybe
        || task.is_waiting_for
        || task.is_delegated
}

/// Subtask placement (`cli-subtasks`, web `hasOwnPlacement`): a subtask with
/// a status flag or its own `start_date` is placed by its **own** attributes
/// in the GTD lists; one with neither inherits its parent's placement.
/// `due_date` never places. Derived, never stored.
pub(crate) const fn has_own_placement(task: &Task) -> bool {
    has_own_status(task) || task.start_date.is_some()
}

/// The GTD list a task's own attributes select — the "away" badge of a
/// subtask shown in its parent's list (web `task-filter-matcher.ts::
/// ownGtdList`, copied exactly). A flag wins, in this order: Today, Someday,
/// Waiting, Delegated, Anytime, Inbox. Otherwise the `start_date` decides:
/// future → Upcoming, today → Today (arrival), past → Anytime only for an
/// open task with a project/area (the unclassified-with-container rule).
/// `None` when the task has no placement of its own.
pub(crate) fn own_gtd_list(task: &Task, today: &str) -> Option<GtdBox> {
    let flagged = [
        (task.is_in_today, GtdBox::Today),
        (task.is_in_someday_maybe, GtdBox::SomedayMaybe),
        (task.is_waiting_for, GtdBox::WaitingFor),
        (task.is_delegated, GtdBox::Delegated),
        (task.is_anytime, GtdBox::Anytime),
        (task.is_in_inbox, GtdBox::Inbox),
    ];
    if let Some((_, list)) = flagged.into_iter().find(|(set, _)| *set) {
        return Some(list);
    }
    let start = task.start_date.as_deref()?.get(..10)?;
    let today = today.get(..10)?;
    if start > today {
        Some(GtdBox::Scheduled)
    } else if start == today {
        Some(GtdBox::Today)
    } else if (task.project_id.is_some() || task.area_id.is_some()) && !task.is_completed {
        Some(GtdBox::Anytime)
    } else {
        None
    }
}

/// Clear all six exclusive status flags — used when nesting: a task nested
/// under a parent inherits the parent's placement until it is given its own
/// (`cli-subtasks`).
pub(crate) fn clear_status_flags(task: &mut Task) {
    task.is_in_inbox = false;
    task.is_in_today = false;
    task.is_anytime = false;
    task.is_in_someday_maybe = false;
    task.is_waiting_for = false;
    task.is_delegated = false;
}

/// D2: move to status X → set X, clear the other five. Moving to Inbox
/// additionally clears the project/area assignment (inbox = unprocessed).
pub(crate) fn apply_status(task: &mut Task, status: GtdStatus) {
    clear_status_flags(task);
    match status {
        GtdStatus::Inbox => {
            task.is_in_inbox = true;
            task.project_id = None;
            task.project_name = None;
            task.area_id = None;
            task.area_name = None;
        }
        GtdStatus::Today => task.is_in_today = true,
        GtdStatus::Anytime => task.is_anytime = true,
        GtdStatus::Someday => task.is_in_someday_maybe = true,
        GtdStatus::Waiting => task.is_waiting_for = true,
        GtdStatus::Delegated => task.is_delegated = true,
    }
}

/// D2: assigning a task to a project/area clears the inbox flag only; the
/// status falls back to `anytime` when inbox was the status. Any other
/// status (today, someday, waiting, delegated, anytime) is preserved.
///
/// Call after the container fields (`project_id`/`area_id`) have been set.
pub(crate) fn apply_container_assignment(task: &mut Task) {
    if task.is_in_inbox {
        apply_status(task, GtdStatus::Anytime);
    }
}

/// D2: a future `startDate` clears `today` status — the task surfaces in
/// the derived Scheduled view instead. Falls back to `anytime` so the task
/// keeps exactly one status.
///
/// `today` is the current date; an ISO `YYYY-MM-DD` or RFC3339 timestamp
/// both work (only the 10-char date prefix is compared).
pub(crate) fn clear_today_if_deferred(task: &mut Task, today: &str) {
    if task.is_in_today && start_date_is_future(task.start_date.as_deref(), today) {
        apply_status(task, GtdStatus::Anytime);
    }
}

/// Lexicographic compare of ISO date prefixes — valid for `YYYY-MM-DD`.
pub(crate) fn start_date_is_future(start_date: Option<&str>, today: &str) -> bool {
    match (start_date.and_then(|s| s.get(..10)), today.get(..10)) {
        (Some(start), Some(today)) => start > today,
        _ => false,
    }
}

/// The local date a task's Today date rules are judged at (IR-33): a
/// completed task's `completedAt`, so it keeps the Today membership it had
/// when ticked until the sweep logs it; an open task (or one without a
/// readable `completedAt`) is judged on `today`. Web `membershipMoment`.
fn today_membership_date(task: &Task, today: NaiveDate) -> NaiveDate {
    if !task.is_completed {
        return today;
    }
    task.completed_at
        .as_deref()
        .and_then(|at| {
            chrono::DateTime::parse_from_rfc3339(at)
                .map(|dt| dt.with_timezone(&chrono::Local).date_naive())
                .ok()
                .or_else(|| parse_date_prefix(at))
        })
        .unwrap_or(today)
}

fn parse_date_prefix(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.get(..10)?, "%Y-%m-%d").ok()
}

/// Today membership (web `matchesTodayList`): the Today status, a defer
/// arrival (`startDate` is the day), or a due date within the due-soon
/// window (overdue included). A completed task is judged at its completion
/// date, so completing an arrival or a due row keeps it in Today until swept.
/// Logged / trashed / template guards are the caller's.
pub(crate) fn matches_today_list(task: &Task, today: NaiveDate) -> bool {
    if task.is_in_today {
        return true;
    }
    let at = today_membership_date(task, today);
    let arrival = task
        .start_date
        .as_deref()
        .and_then(parse_date_prefix)
        .is_some_and(|start| start == at);
    let due_soon = task
        .due_date
        .as_deref()
        .and_then(parse_date_prefix)
        .is_some_and(|due| due <= at + chrono::Duration::days(crate::core::plans::DUE_SOON_DAYS));
    arrival || due_soon
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: &str = "2026-07-06T12:00:00Z";

    fn task() -> Task {
        Task {
            id: "t1".into(),
            title: "t1".into(),
            ..Task::default()
        }
    }

    fn status_flags(task: &Task) -> [bool; 6] {
        [
            task.is_in_inbox,
            task.is_in_today,
            task.is_anytime,
            task.is_in_someday_maybe,
            task.is_waiting_for,
            task.is_delegated,
        ]
    }

    #[test]
    fn apply_status_sets_exactly_one_flag() {
        for status in [
            GtdStatus::Inbox,
            GtdStatus::Today,
            GtdStatus::Anytime,
            GtdStatus::Someday,
            GtdStatus::Waiting,
            GtdStatus::Delegated,
        ] {
            let mut t = task();
            // Start from a contradictory state to prove it is cleaned.
            t.is_in_inbox = true;
            t.is_in_today = true;
            t.is_waiting_for = true;
            apply_status(&mut t, status);
            let set = status_flags(&t).iter().filter(|f| **f).count();
            assert_eq!(set, 1, "{status:?} must set exactly one status flag");
            assert!(!t.is_scheduled, "retired isScheduled must never be written");
        }
    }

    #[test]
    fn move_to_inbox_clears_container() {
        let mut t = task();
        t.project_id = Some("p1".into());
        t.project_name = Some("Project".into());
        t.area_id = Some("a1".into());
        t.area_name = Some("Area".into());
        t.is_anytime = true;

        apply_status(&mut t, GtdStatus::Inbox);

        assert!(t.is_in_inbox);
        assert!(t.project_id.is_none());
        assert!(t.project_name.is_none());
        assert!(t.area_id.is_none());
        assert!(t.area_name.is_none());
    }

    #[test]
    fn move_to_non_inbox_status_keeps_container() {
        let mut t = task();
        t.project_id = Some("p1".into());
        t.area_id = Some("a1".into());

        apply_status(&mut t, GtdStatus::Today);

        assert!(t.is_in_today);
        assert_eq!(t.project_id.as_deref(), Some("p1"));
        assert_eq!(t.area_id.as_deref(), Some("a1"));
    }

    #[test]
    fn container_assignment_moves_inbox_task_to_anytime() {
        let mut t = task();
        t.is_in_inbox = true;
        t.project_id = Some("p1".into());

        apply_container_assignment(&mut t);

        assert!(!t.is_in_inbox);
        assert!(t.is_anytime);
        assert_eq!(t.project_id.as_deref(), Some("p1"));
    }

    #[test]
    fn container_assignment_preserves_non_inbox_status() {
        let mut t = task();
        t.is_in_someday_maybe = true;

        apply_container_assignment(&mut t);

        assert!(t.is_in_someday_maybe);
        assert_eq!(status_flags(&t).iter().filter(|f| **f).count(), 1);
    }

    #[test]
    fn container_assignment_leaves_unclassified_task_alone() {
        let mut t = task();

        apply_container_assignment(&mut t);

        assert_eq!(status_flags(&t), [false; 6]);
    }

    #[test]
    fn future_start_date_clears_today() {
        let mut t = task();
        t.is_in_today = true;
        t.start_date = Some("2026-07-08T00:00:00Z".into());

        clear_today_if_deferred(&mut t, TODAY);

        assert!(!t.is_in_today);
        assert!(t.is_anytime, "deferred task falls back to anytime status");
    }

    #[test]
    fn today_or_past_start_date_keeps_today() {
        for date in ["2026-07-06T00:00:00Z", "2026-07-01T00:00:00Z"] {
            let mut t = task();
            t.is_in_today = true;
            t.start_date = Some(date.into());

            clear_today_if_deferred(&mut t, TODAY);

            assert!(t.is_in_today, "start date {date} must not clear today");
        }
    }

    #[test]
    fn missing_start_date_keeps_today() {
        let mut t = task();
        t.is_in_today = true;

        clear_today_if_deferred(&mut t, TODAY);

        assert!(t.is_in_today);
    }

    #[test]
    fn own_placement_is_a_flag_or_a_start_date_never_a_due_date() {
        let mut t = task();
        assert!(!has_own_placement(&t));
        t.due_date = Some("2026-07-06".into());
        assert!(!has_own_placement(&t), "due never places");
        t.start_date = Some("2026-07-01".into());
        assert!(has_own_placement(&t) && !has_own_status(&t));
        let mut flagged = task();
        flagged.is_waiting_for = true;
        assert!(has_own_status(&flagged) && has_own_placement(&flagged));
    }

    #[test]
    fn own_gtd_list_flag_precedence_matches_the_web() {
        // Web order: today > someday > waiting > delegated > anytime > inbox.
        type SetFlag = fn(&mut Task);
        let cases: [(SetFlag, GtdBox); 6] = [
            (|t| t.is_in_today = true, GtdBox::Today),
            (|t| t.is_in_someday_maybe = true, GtdBox::SomedayMaybe),
            (|t| t.is_waiting_for = true, GtdBox::WaitingFor),
            (|t| t.is_delegated = true, GtdBox::Delegated),
            (|t| t.is_anytime = true, GtdBox::Anytime),
            (|t| t.is_in_inbox = true, GtdBox::Inbox),
        ];
        // Each flag set alongside every lower-precedence flag still wins.
        for (i, (set, expected)) in cases.iter().enumerate() {
            let mut t = task();
            for (lower, _) in &cases[i..] {
                lower(&mut t);
            }
            set(&mut t);
            assert_eq!(own_gtd_list(&t, TODAY), Some(*expected));
        }
    }

    #[test]
    fn own_gtd_list_by_start_date() {
        let mut t = task();
        assert_eq!(own_gtd_list(&t, TODAY), None, "no placement");
        t.start_date = Some("2026-07-09".into());
        assert_eq!(own_gtd_list(&t, TODAY), Some(GtdBox::Scheduled));
        t.start_date = Some("2026-07-06T00:00:00Z".into());
        assert_eq!(own_gtd_list(&t, TODAY), Some(GtdBox::Today), "arrival");
        t.start_date = Some("2026-07-01".into());
        assert_eq!(own_gtd_list(&t, TODAY), None, "past, no container");
        t.project_id = Some("p1".into());
        assert_eq!(own_gtd_list(&t, TODAY), Some(GtdBox::Anytime));
        t.is_completed = true;
        assert_eq!(own_gtd_list(&t, TODAY), None, "completed never Anytime");
        t.due_date = Some("2026-07-06".into());
        assert_eq!(own_gtd_list(&t, TODAY), None, "due ignored");
    }

    #[test]
    fn future_start_date_leaves_other_statuses_untouched() {
        let mut t = task();
        t.is_in_someday_maybe = true;
        t.start_date = Some("2026-07-08T00:00:00Z".into());

        clear_today_if_deferred(&mut t, TODAY);

        assert!(t.is_in_someday_maybe, "defer coexists with someday");
        assert!(!t.is_anytime);
    }

    // ── matches_today_list (web `matchesTodayList`, IR-33) ─────────────

    fn day(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn today_membership_status_arrival_and_due_soon() {
        let today = day("2026-07-06");
        let mut flagged = task();
        flagged.is_in_today = true;
        assert!(matches_today_list(&flagged, today));

        let mut arrival = task();
        arrival.start_date = Some("2026-07-06".into());
        assert!(matches_today_list(&arrival, today), "start date = today");
        arrival.start_date = Some("2026-07-05".into());
        assert!(!matches_today_list(&arrival, today), "past start ≠ arrival");

        let mut due = task();
        due.due_date = Some("2026-07-07T00:00:00Z".into());
        assert!(matches_today_list(&due, today), "due tomorrow");
        due.due_date = Some("2026-07-01".into());
        assert!(matches_today_list(&due, today), "overdue");
        due.due_date = Some("2026-07-08".into());
        assert!(!matches_today_list(&due, today), "outside DUE_SOON_DAYS");
    }

    #[test]
    fn completed_task_keeps_the_today_membership_it_had_when_ticked() {
        let today = day("2026-07-06");
        let mut arrival = task();
        arrival.start_date = Some("2026-07-06".into());
        arrival.is_completed = true;
        arrival.completed_at = Some("2026-07-06T12:00:00Z".into());
        assert!(matches_today_list(&arrival, today));
        // Judged at completion, not now: still a Today row days later.
        assert!(matches_today_list(&arrival, day("2026-07-09")));

        let mut due = task();
        due.due_date = Some("2026-07-07".into());
        due.is_completed = true;
        due.completed_at = Some("2026-07-06T12:00:00Z".into());
        assert!(matches_today_list(&due, day("2026-07-20")));

        // Ticked before it was ever a Today row: not one now.
        let mut early = task();
        early.due_date = Some("2026-07-20".into());
        early.is_completed = true;
        early.completed_at = Some("2026-07-06T12:00:00Z".into());
        assert!(!matches_today_list(&early, day("2026-07-20")));
    }

    #[test]
    fn completed_task_without_completed_at_is_judged_today() {
        let mut t = task();
        t.start_date = Some("2026-07-06".into());
        t.is_completed = true;
        assert!(matches_today_list(&t, day("2026-07-06")));
        assert!(!matches_today_list(&t, day("2026-07-07")));
    }
}
