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

/// The status a task is in for D3 (web `currentGtdStatus`, Apple
/// `GtdTransitions.status(of:)`): its flag, contradictory flags resolved by
/// the server's precedence (Today, Waiting, Delegated, Someday, Inbox,
/// Anytime). A task with no flag (the server derives neither `isAnytime` nor
/// `isInInbox` for a completed or scheduled row) is Anytime with a container,
/// Inbox without — so a write that only spells that status out is no
/// transition.
pub(crate) const fn current_status(task: &Task) -> GtdStatus {
    if task.is_in_today {
        GtdStatus::Today
    } else if task.is_waiting_for {
        GtdStatus::Waiting
    } else if task.is_delegated {
        GtdStatus::Delegated
    } else if task.is_in_someday_maybe {
        GtdStatus::Someday
    } else if task.is_in_inbox {
        GtdStatus::Inbox
    } else if task.is_anytime || task.project_id.is_some() || task.area_id.is_some() {
        GtdStatus::Anytime
    } else {
        GtdStatus::Inbox
    }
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
/// ownGtdList`). An arrived task (`arrived`, judged on `today` with the
/// account's `since` cutoff) reads Today whatever its flag: arrival wins
/// (`update-today-arrivals` D1). Otherwise a flag wins, in this order: Today,
/// Someday, Waiting, Delegated, Anytime, Inbox. Otherwise the `start_date`
/// decides: future → Upcoming, today → Today (arrival), past → Anytime only
/// for an open task with a project/area (the unclassified-with-container
/// rule). `None` when the task has no placement of its own.
pub(crate) fn own_gtd_list(task: &Task, today: &str, since: Option<NaiveDate>) -> Option<GtdBox> {
    if parse_date_prefix(today).is_some_and(|day| arrived(task, day, since)) {
        return Some(GtdBox::Today);
    }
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

/// Parse the account's arrival cutoff (`arrivalsSince`, `YYYY-MM-DD`).
pub(crate) fn parse_arrivals_since(value: Option<&str>) -> Option<NaiveDate> {
    value.and_then(parse_date_prefix)
}

/// Arrival (`update-today-arrivals` D1): not a recurring template, and the
/// `start_date` is on or before `today` and on or after the account's
/// cutoff. An unknown cutoff (`None`: null, an old payload, not fetched yet)
/// is `today` — the old exact-day rule — and a cutoff later than `today`
/// (a UTC registration date seen west of UTC) is clamped to it, so today's
/// arrivals are never hidden (server `TaskQuery` / `hasArrived`). Date-only;
/// status flags are ignored, so a Someday, Waiting or Delegated task arrives
/// too. Derived, never written.
pub(crate) fn arrived(task: &Task, today: NaiveDate, since: Option<NaiveDate>) -> bool {
    if task.is_template {
        return false;
    }
    task.start_date
        .as_deref()
        .and_then(parse_date_prefix)
        .is_some_and(|start| start <= today && start >= since.map_or(today, |s| s.min(today)))
}

/// D3: after a status write, release an arrived start date when the write
/// was a status *transition* — `before` (`current_status` before the write)
/// differs from the status the task is in now — to anything but Today.
/// Moving to Today keeps the date (the task joins Today's main area); a write
/// that keeps the status keeps it. Only a date the write left unchanged is
/// released: `start_before` is the start date before the write, so a move
/// that also sets a date (a form edit, an Upcoming move to today) keeps the
/// new one (server `TaskWriter` compares the date before and after). `today`
/// is the local date (`YYYY-MM-DD` or an RFC 3339 prefix).
pub(crate) fn release_arrival_on_transition(
    task: &mut Task,
    before: GtdStatus,
    start_before: Option<&str>,
    today: &str,
    since: Option<NaiveDate>,
) {
    let after = current_status(task);
    let date_kept = task.start_date.as_deref().and_then(parse_date_prefix)
        == start_before.and_then(parse_date_prefix);
    if after != before
        && after != GtdStatus::Today
        && date_kept
        && parse_date_prefix(today).is_some_and(|day| arrived(task, day, since))
    {
        task.start_date = None;
    }
}

/// The Arrived cue (D4/D5): an open arrived task without the Today status.
/// It gets the arrival marker and sits in Today's Arrived section.
pub(crate) fn shows_arrival(task: &Task, today: NaiveDate, since: Option<NaiveDate>) -> bool {
    !task.is_completed && !task.is_in_today && arrived(task, today, since)
}

/// An Arrived-section row (D5): arrived (judged at its membership date, so a
/// completed one stays until swept) and without the Today status.
pub(crate) fn in_arrived_section(task: &Task, today: NaiveDate, since: Option<NaiveDate>) -> bool {
    !task.is_in_today && arrived(task, today_membership_date(task, today), since)
}

/// Today membership (web `matchesTodayList`): the Today status, an arrival
/// (`arrived`, with the account's cutoff `since`), or a due date within the
/// due-soon window (overdue included). A completed task is judged at its
/// completion date, so completing an arrival or a due row keeps it in Today
/// until swept. Logged / trashed guards are the caller's.
pub(crate) fn matches_today_list(task: &Task, today: NaiveDate, since: Option<NaiveDate>) -> bool {
    if task.is_in_today {
        return true;
    }
    let at = today_membership_date(task, today);
    let due_soon = task
        .due_date
        .as_deref()
        .and_then(parse_date_prefix)
        .is_some_and(|due| due <= at + chrono::Duration::days(crate::core::plans::DUE_SOON_DAYS));
    arrived(task, at, since) || due_soon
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
            assert_eq!(own_gtd_list(&t, TODAY, None), Some(*expected));
        }
    }

    #[test]
    fn own_gtd_list_by_start_date() {
        let mut t = task();
        assert_eq!(own_gtd_list(&t, TODAY, None), None, "no placement");
        t.start_date = Some("2026-07-09".into());
        assert_eq!(own_gtd_list(&t, TODAY, None), Some(GtdBox::Scheduled));
        t.start_date = Some("2026-07-06T00:00:00Z".into());
        assert_eq!(
            own_gtd_list(&t, TODAY, None),
            Some(GtdBox::Today),
            "arrival"
        );
        t.start_date = Some("2026-07-01".into());
        assert_eq!(own_gtd_list(&t, TODAY, None), None, "past, no container");
        t.project_id = Some("p1".into());
        assert_eq!(own_gtd_list(&t, TODAY, None), Some(GtdBox::Anytime));
        t.is_completed = true;
        assert_eq!(
            own_gtd_list(&t, TODAY, None),
            None,
            "completed never Anytime"
        );
        t.due_date = Some("2026-07-06".into());
        assert_eq!(own_gtd_list(&t, TODAY, None), None, "due ignored");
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
        assert!(matches_today_list(&flagged, today, None));

        let mut arrival = task();
        arrival.start_date = Some("2026-07-06".into());
        assert!(
            matches_today_list(&arrival, today, None),
            "start date = today"
        );
        arrival.start_date = Some("2026-07-05".into());
        assert!(
            !matches_today_list(&arrival, today, None),
            "past start ≠ arrival"
        );

        let mut due = task();
        due.due_date = Some("2026-07-07T00:00:00Z".into());
        assert!(matches_today_list(&due, today, None), "due tomorrow");
        due.due_date = Some("2026-07-01".into());
        assert!(matches_today_list(&due, today, None), "overdue");
        due.due_date = Some("2026-07-08".into());
        assert!(
            !matches_today_list(&due, today, None),
            "outside DUE_SOON_DAYS"
        );
    }

    #[test]
    fn completed_task_keeps_the_today_membership_it_had_when_ticked() {
        let today = day("2026-07-06");
        let mut arrival = task();
        arrival.start_date = Some("2026-07-06".into());
        arrival.is_completed = true;
        arrival.completed_at = Some("2026-07-06T12:00:00Z".into());
        assert!(matches_today_list(&arrival, today, None));
        // Judged at completion, not now: still a Today row days later.
        assert!(matches_today_list(&arrival, day("2026-07-09"), None));

        let mut due = task();
        due.due_date = Some("2026-07-07".into());
        due.is_completed = true;
        due.completed_at = Some("2026-07-06T12:00:00Z".into());
        assert!(matches_today_list(&due, day("2026-07-20"), None));

        // Ticked before it was ever a Today row: not one now.
        let mut early = task();
        early.due_date = Some("2026-07-20".into());
        early.is_completed = true;
        early.completed_at = Some("2026-07-06T12:00:00Z".into());
        assert!(!matches_today_list(&early, day("2026-07-20"), None));
    }

    #[test]
    fn completed_task_without_completed_at_is_judged_today() {
        let mut t = task();
        t.start_date = Some("2026-07-06".into());
        t.is_completed = true;
        assert!(matches_today_list(&t, day("2026-07-06"), None));
        assert!(!matches_today_list(&t, day("2026-07-07"), None));
    }

    // ── arrival with the cutoff (`update-today-arrivals` D1) ───────────

    fn starting(date: &str) -> Task {
        Task {
            start_date: Some(date.into()),
            ..task()
        }
    }

    #[test]
    fn arrived_task_stays_in_today_after_its_day_back_to_the_cutoff() {
        let today = day("2026-07-06");
        let since = Some(day("2026-07-01"));
        assert!(matches_today_list(&starting("2026-07-05"), today, since));
        assert!(
            matches_today_list(&starting("2026-07-01"), today, since),
            "on the cutoff"
        );
        assert!(
            !matches_today_list(&starting("2026-06-30"), today, since),
            "before it"
        );
        assert!(
            !matches_today_list(&starting("2026-07-07"), today, since),
            "future"
        );
        assert!(matches_today_list(
            &starting("2026-07-06T09:00:00Z"),
            today,
            since
        ));
    }

    #[test]
    fn unknown_cutoff_is_the_exact_day_rule() {
        let today = day("2026-07-06");
        assert!(arrived(&starting("2026-07-06"), today, None));
        assert!(!arrived(&starting("2026-07-05"), today, None));
    }

    #[test]
    fn a_cutoff_after_today_is_clamped_to_the_exact_day_rule() {
        let today = day("2026-07-06");
        let later = Some(day("2026-07-07"));
        assert!(
            arrived(&starting("2026-07-06"), today, later),
            "today's arrival kept"
        );
        assert!(!arrived(&starting("2026-07-05"), today, later));
    }

    #[test]
    fn arrival_ignores_status_flags_but_never_counts_a_template() {
        let today = day("2026-07-06");
        let since = Some(day("2026-07-01"));
        let mut t = starting("2026-07-03");
        let flags: [fn(&mut Task); 4] = [
            |t| t.is_in_someday_maybe = true,
            |t| t.is_waiting_for = true,
            |t| t.is_delegated = true,
            |t| t.is_anytime = true,
        ];
        for set in flags {
            clear_status_flags(&mut t);
            set(&mut t);
            assert!(matches_today_list(&t, today, since));
        }
        t.is_template = true;
        assert!(!arrived(&t, today, since));
        assert!(
            !matches_today_list(&t, today, since),
            "templates never arrive"
        );
    }

    #[test]
    fn completed_arrival_is_judged_at_its_completion_date() {
        let since = Some(day("2026-07-01"));
        let mut t = starting("2026-07-03");
        t.is_completed = true;
        t.completed_at = Some("2026-07-04T12:00:00Z".into());
        assert!(matches_today_list(&t, day("2026-07-20"), since));
        assert!(in_arrived_section(&t, day("2026-07-20"), since));
        assert!(
            !shows_arrival(&t, day("2026-07-20"), since),
            "no cue once done"
        );
        // Ticked before its start date arrived: never an arrival.
        t.completed_at = Some("2026-07-02T12:00:00Z".into());
        assert!(!matches_today_list(&t, day("2026-07-20"), since));
    }

    #[test]
    fn today_status_takes_a_task_out_of_the_arrived_section() {
        let today = day("2026-07-06");
        let since = Some(day("2026-07-01"));
        let mut t = starting("2026-07-03");
        assert!(in_arrived_section(&t, today, since) && shows_arrival(&t, today, since));
        t.is_in_today = true;
        assert!(!in_arrived_section(&t, today, since) && !shows_arrival(&t, today, since));
        assert!(
            matches_today_list(&t, today, since),
            "still Today, main area"
        );
    }

    #[test]
    fn own_gtd_list_arrival_wins_over_a_flag() {
        let since = Some(day("2026-07-01"));
        let mut t = starting("2026-07-03");
        t.is_in_someday_maybe = true;
        assert_eq!(own_gtd_list(&t, TODAY, since), Some(GtdBox::Today));
        assert_eq!(
            own_gtd_list(&t, TODAY, None),
            Some(GtdBox::SomedayMaybe),
            "exact-day rule: not arrived"
        );
    }

    #[test]
    fn current_status_follows_the_server_precedence() {
        let mut t = task();
        t.is_anytime = true;
        assert_eq!(current_status(&t), GtdStatus::Anytime);
        t.is_in_someday_maybe = true;
        assert_eq!(current_status(&t), GtdStatus::Someday);
        t.is_waiting_for = true;
        assert_eq!(current_status(&t), GtdStatus::Waiting);
        t.is_in_today = true;
        assert_eq!(current_status(&t), GtdStatus::Today);
    }

    #[test]
    fn a_task_without_a_flag_is_derived_anytime_or_inbox() {
        let mut t = task();
        assert_eq!(current_status(&t), GtdStatus::Inbox, "no container");
        t.project_id = Some("p".into());
        assert_eq!(current_status(&t), GtdStatus::Anytime, "in a project");
        t.project_id = None;
        t.area_id = Some("a".into());
        assert_eq!(current_status(&t), GtdStatus::Anytime, "in an area");
    }

    #[test]
    fn arrivals_since_parses_a_date_or_reads_unknown() {
        assert_eq!(
            parse_arrivals_since(Some("2026-07-01")),
            Some(day("2026-07-01"))
        );
        assert_eq!(parse_arrivals_since(Some("junk")), None);
        assert_eq!(parse_arrivals_since(None), None);
    }
}
