//! Inbox-departure classification: which tasks the Inbox view shows, and why
//! a task that used to be shown no longer is.
//!
//! Filing a task out of the Inbox makes it vanish from the list, which is
//! jarring and leaves no trace of what was just processed. `App` keeps a
//! session-scoped record of departures (see `src/app/inbox_watch.rs`); this
//! module is the pure half — no App, no Ratatui, no store.
//!
//! `is_visible_in_inbox` deliberately encodes only the *structural* Inbox
//! membership rules and the default `TaskFilter::Available` semantics. It does
//! not consult the live toolbar state (status filter, search text, flagged /
//! overdue toggles): if it did, typing in the search box would read as every
//! task leaving the Inbox at once.
//!
//! `update-cli-inbox-completion-records` (web parity): a completed, unlogged
//! Inbox row stays listed until it is swept (`matches_inbox_list` under the
//! view's status filter), yet completing still records a departure
//! (`is_visible_in_inbox` is the open-row baseline).
//! Moving a task to Trash is a departure too, grouped apart (`DepartureGroup`).

use chrono::NaiveDate;

use crate::models::Task;

/// Why a task that was visible in the Inbox no longer is. Ordered as
/// `departure_reasons` returns them — highest display priority first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum InboxDepartureReason {
    /// Moved to Trash: the only reason given, whatever else applies.
    Trashed,
    Completed,
    Logged,
    /// Became a subtask of a task outside the Inbox — a nested task inherits
    /// its parent's placement (`cli-subtasks`) and renders with it. Nesting
    /// under an Inbox task is *not* a departure: the row is still there, one
    /// level in.
    Nested,
    Today,
    SomedayMaybe,
    WaitingFor,
    Delegated,
    /// Start date in the future (yyyy-mm-dd, as stored).
    Deferred(String),
    /// Assigned to a project — carries the project id; the caller resolves the
    /// name (this module has no workspace access).
    Project(String),
    /// Assigned to an area — carries the area id.
    Area(String),
    /// Inbox flag cleared with nothing else to point at: plain Anytime.
    Filed,
}

/// The Left Inbox group an entry is listed under, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DepartureGroup {
    Completed,
    /// Every reason but completion and deletion.
    Moved,
    /// In Trash, whether or not it was completed.
    Deleted,
}

impl DepartureGroup {
    pub(crate) const ALL: [Self; 3] = [Self::Completed, Self::Moved, Self::Deleted];

    /// The group for `departure_reasons` output (most significant first).
    pub(crate) fn of(reasons: &[InboxDepartureReason]) -> Self {
        match reasons.first() {
            Some(InboxDepartureReason::Trashed) => Self::Deleted,
            Some(InboxDepartureReason::Completed) => Self::Completed,
            _ => Self::Moved,
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Completed => "Completed",
            Self::Moved => "Moved",
            Self::Deleted => "Deleted",
        }
    }
}

/// The web Inbox matcher (`task-filter-matcher.ts` `matchesInboxList`): the
/// Inbox flag, or no placement at all — no status flag, container or start
/// date. The server derives `isInInbox = false` for a completed task, so the
/// fallback is what keeps a completed row listed after a pull.
pub(crate) fn matches_inbox_list(task: &Task) -> bool {
    task.is_in_inbox
        || (!crate::core::gtd::has_own_status(task)
            && task.project_id.is_none()
            && task.area_id.is_none()
            && task.start_date.is_none())
}

/// Parse the date half of an ISO timestamp or bare `yyyy-mm-dd` value.
fn parse_date(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.split('T').next().unwrap_or(value), "%Y-%m-%d").ok()
}

/// True when `task` is an *open* Inbox row: the baseline departures are
/// measured against, so completing a task still records one.
///
/// Mirrors `App::grouped_tasks_for_inbox` + `App::subtask_passes_filter` under
/// `TaskFilter::Available`: an inbox task that is not deferred, not completed,
/// not logged, and carries no other GTD status — or a subtask of one, because
/// `append_task_row` renders a parent's subtasks with it.
///
/// `tasks` is the whole workspace snapshot, needed only to resolve a subtask's
/// parent.
pub(crate) fn is_visible_in_inbox(task: &Task, tasks: &[Task], today: NaiveDate) -> bool {
    if task.is_header() || task.is_logged || task.is_trashed || task.is_completed {
        return false;
    }
    if task.is_in_today
        || task.is_in_someday_maybe
        || task.is_waiting_for
        || task.is_delegated
        || is_deferred(task, today)
    {
        return false;
    }
    match task.parent_id.as_deref() {
        // A subtask with its own status is placed by it (`cli-subtasks`): the
        // other flags were handled above, so only its own Inbox flag keeps it
        // here (under a greyed parent). One without inherits: it renders
        // wherever its parent renders, so nesting under a task that is itself
        // an Inbox row leaves it in the Inbox. `parent_id.is_none()` on the
        // parent both enforces the one-level rule and bounds the recursion.
        Some(_) if crate::core::gtd::has_own_status(task) => task.is_in_inbox,
        Some(parent_id) => tasks
            .iter()
            .find(|t| t.id == parent_id)
            .is_some_and(|parent| {
                parent.parent_id.is_none() && is_visible_in_inbox(parent, tasks, today)
            }),
        None => matches_inbox_list(task),
    }
}

/// A future start date defers the task out of the available set; an
/// unparseable date is treated as "no defer" rather than hiding the task.
fn is_deferred(task: &Task, today: NaiveDate) -> bool {
    task.start_date
        .as_deref()
        .and_then(parse_date)
        .is_some_and(|start| start > today)
}

/// Why `task` is not visible in the Inbox, most significant reason first.
/// Empty when the task *is* visible. A trashed task gives `Trashed` alone.
///
/// More than one can apply (filed to a project *and* deferred); the caller
/// decides how many to show.
pub(crate) fn departure_reasons(
    task: &Task,
    tasks: &[Task],
    today: NaiveDate,
) -> Vec<InboxDepartureReason> {
    if is_visible_in_inbox(task, tasks, today) {
        return Vec::new();
    }
    if task.is_trashed {
        return vec![InboxDepartureReason::Trashed];
    }

    let mut reasons = Vec::new();
    if task.is_completed {
        reasons.push(InboxDepartureReason::Completed);
    }
    if task.is_logged {
        reasons.push(InboxDepartureReason::Logged);
    }
    // Only a nesting that actually took the task out of the Inbox counts —
    // under an Inbox parent the row is still there, one level in.
    if let Some(parent_id) = task.parent_id.as_deref()
        && !tasks
            .iter()
            .find(|t| t.id == parent_id)
            .is_some_and(|parent| is_visible_in_inbox(parent, tasks, today))
    {
        reasons.push(InboxDepartureReason::Nested);
    }
    if task.is_in_today {
        reasons.push(InboxDepartureReason::Today);
    }
    if task.is_in_someday_maybe {
        reasons.push(InboxDepartureReason::SomedayMaybe);
    }
    if task.is_waiting_for {
        reasons.push(InboxDepartureReason::WaitingFor);
    }
    if task.is_delegated {
        reasons.push(InboxDepartureReason::Delegated);
    }
    if let Some(start) = task.start_date.as_deref()
        && parse_date(start).is_some_and(|d| d > today)
    {
        reasons.push(InboxDepartureReason::Deferred(
            start.split('T').next().unwrap_or(start).to_string(),
        ));
    }
    if let Some(project_id) = task.project_id.as_deref() {
        reasons.push(InboxDepartureReason::Project(project_id.to_string()));
    } else if let Some(area_id) = task.area_id.as_deref() {
        reasons.push(InboxDepartureReason::Area(area_id.to_string()));
    }

    if reasons.is_empty() {
        // Inbox flag cleared with no container, no date, no other status:
        // the task was filed to Anytime.
        reasons.push(InboxDepartureReason::Filed);
    }
    reasons
}

#[cfg(test)]
mod tests {
    use super::*;

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 7, 31).expect("valid date")
    }

    fn inbox_task() -> Task {
        Task {
            id: "t1".into(),
            title: "Buy milk".into(),
            is_in_inbox: true,
            ..Task::default()
        }
    }

    /// Most cases have no parent to resolve — classify against an empty
    /// workspace. Cases that do nest pass the slice explicitly.
    fn visible(task: &Task) -> bool {
        is_visible_in_inbox(task, &[], today())
    }

    fn reasons(task: &Task) -> Vec<InboxDepartureReason> {
        departure_reasons(task, &[], today())
    }

    /// A subtask of `parent`, carrying no GTD status of its own — the shape
    /// `drag_nest` leaves behind (`gtd::clear_status_flags`).
    fn subtask_of(parent: &Task) -> Task {
        Task {
            id: "t2".into(),
            title: "Sub".into(),
            parent_id: Some(parent.id.clone()),
            is_in_inbox: false,
            ..Task::default()
        }
    }

    #[test]
    fn plain_inbox_task_is_visible() {
        assert!(visible(&inbox_task()));
    }

    #[test]
    fn every_exclusion_hides_the_task() {
        type Exclusion = Box<dyn Fn(&mut Task)>;
        let cases: Vec<(&str, Exclusion)> = vec![
            ("completed", Box::new(|t: &mut Task| t.is_completed = true)),
            ("logged", Box::new(|t: &mut Task| t.is_logged = true)),
            (
                // Inheriting, parent unknown to the (empty) snapshot: no
                // placement of its own and nowhere to render.
                "nested",
                Box::new(|t: &mut Task| {
                    t.parent_id = Some("p1".into());
                    t.is_in_inbox = false;
                }),
            ),
            (
                // A bare cleared flag is still unplaced (the matcher's
                // fallback): only a placement takes the task out.
                "filed to Anytime",
                Box::new(|t: &mut Task| {
                    t.is_in_inbox = false;
                    t.is_anytime = true;
                }),
            ),
            ("trashed", Box::new(|t: &mut Task| t.is_trashed = true)),
            ("today", Box::new(|t: &mut Task| t.is_in_today = true)),
            (
                "someday",
                Box::new(|t: &mut Task| t.is_in_someday_maybe = true),
            ),
            ("waiting", Box::new(|t: &mut Task| t.is_waiting_for = true)),
            ("delegated", Box::new(|t: &mut Task| t.is_delegated = true)),
            (
                "deferred",
                Box::new(|t: &mut Task| t.start_date = Some("2026-08-05".into())),
            ),
        ];
        for (label, mutate) in cases {
            let mut task = inbox_task();
            mutate(&mut task);
            assert!(
                !visible(&task),
                "{label} should hide the task from the Inbox"
            );
            assert!(
                !reasons(&task).is_empty(),
                "{label} should produce a reason"
            );
        }
    }

    #[test]
    fn nesting_under_an_inbox_task_is_not_a_departure() {
        // The row is still on screen, one level in, under its parent.
        let parent = inbox_task();
        let child = subtask_of(&parent);
        let tasks = vec![parent, child.clone()];
        assert!(is_visible_in_inbox(&child, &tasks, today()));
        assert!(departure_reasons(&child, &tasks, today()).is_empty());
    }

    #[test]
    fn nesting_under_a_task_outside_the_inbox_departs_as_nested() {
        let mut parent = inbox_task();
        parent.is_in_inbox = false;
        parent.is_anytime = true;
        let child = subtask_of(&parent);
        let tasks = vec![parent, child.clone()];
        assert!(!is_visible_in_inbox(&child, &tasks, today()));
        assert_eq!(
            departure_reasons(&child, &tasks, today()),
            vec![InboxDepartureReason::Nested]
        );
    }

    #[test]
    fn a_subtask_of_an_inbox_task_still_departs_on_its_own_status() {
        // Completing a subtask hides it under `TaskFilter::Available`, and the
        // reason is completion — not the nesting, which did not move it.
        let parent = inbox_task();
        let mut child = subtask_of(&parent);
        child.is_completed = true;
        let tasks = vec![parent, child.clone()];
        assert!(!is_visible_in_inbox(&child, &tasks, today()));
        assert_eq!(
            departure_reasons(&child, &tasks, today()),
            vec![InboxDepartureReason::Completed]
        );
    }

    #[test]
    fn a_child_with_its_own_status_leaving_the_inbox_reports_it() {
        // A web-made child carrying its own Today flag under an Inbox parent.
        let parent = inbox_task();
        let mut child = subtask_of(&parent);
        child.is_in_today = true;
        let tasks = vec![parent, child.clone()];
        assert!(!is_visible_in_inbox(&child, &tasks, today()));
        assert_eq!(
            departure_reasons(&child, &tasks, today()),
            vec![InboxDepartureReason::Today]
        );
    }

    #[test]
    fn a_child_with_its_own_inbox_flag_stays_whatever_its_parent() {
        // Legacy: own Inbox flag under a Today parent — listed in the Inbox
        // under the greyed parent, as the view builder does.
        let mut parent = inbox_task();
        parent.is_in_inbox = false;
        parent.is_in_today = true;
        let mut child = subtask_of(&parent);
        child.is_in_inbox = true;
        let tasks = vec![parent, child.clone()];
        assert!(is_visible_in_inbox(&child, &tasks, today()));
    }

    #[test]
    fn a_subtask_whose_parent_left_the_inbox_departs_with_it() {
        let mut parent = inbox_task();
        parent.is_in_inbox = false;
        parent.is_in_today = true;
        let child = subtask_of(&parent);
        let tasks = vec![parent, child.clone()];
        assert!(!is_visible_in_inbox(&child, &tasks, today()));
    }

    #[test]
    fn a_start_date_today_or_past_still_shows() {
        let mut task = inbox_task();
        task.start_date = Some("2026-07-31T00:00:00Z".into());
        assert!(visible(&task));
        task.start_date = Some("2026-07-01".into());
        assert!(visible(&task));
    }

    #[test]
    fn an_unparseable_start_date_does_not_hide_the_task() {
        let mut task = inbox_task();
        task.start_date = Some("not-a-date".into());
        assert!(visible(&task));
    }

    #[test]
    fn a_visible_task_has_no_reasons() {
        assert!(reasons(&inbox_task()).is_empty());
    }

    #[test]
    fn filing_to_a_project_reports_the_project_id() {
        let mut task = inbox_task();
        task.is_in_inbox = false;
        task.project_id = Some("proj-1".into());
        assert_eq!(
            reasons(&task),
            vec![InboxDepartureReason::Project("proj-1".into())]
        );
    }

    #[test]
    fn a_project_wins_over_the_area_it_lives_in() {
        let mut task = inbox_task();
        task.is_in_inbox = false;
        task.project_id = Some("proj-1".into());
        task.area_id = Some("area-1".into());
        assert_eq!(
            reasons(&task),
            vec![InboxDepartureReason::Project("proj-1".into())]
        );
    }

    #[test]
    fn filing_to_an_area_reports_the_area_id() {
        let mut task = inbox_task();
        task.is_in_inbox = false;
        task.area_id = Some("area-1".into());
        assert_eq!(
            reasons(&task),
            vec![InboxDepartureReason::Area("area-1".into())]
        );
    }

    #[test]
    fn clearing_the_inbox_flag_alone_reads_as_filed() {
        let mut task = inbox_task();
        task.is_in_inbox = false;
        task.is_anytime = true;
        assert_eq!(reasons(&task), vec![InboxDepartureReason::Filed]);
    }

    #[test]
    fn deferring_reports_the_date_without_a_time_component() {
        let mut task = inbox_task();
        task.start_date = Some("2026-08-05T09:00:00Z".into());
        assert_eq!(
            reasons(&task),
            vec![InboxDepartureReason::Deferred("2026-08-05".into())]
        );
    }

    #[test]
    fn multiple_reasons_come_back_in_priority_order() {
        let mut task = inbox_task();
        task.is_completed = true;
        task.is_in_inbox = false;
        task.project_id = Some("proj-1".into());
        task.start_date = Some("2026-08-05".into());
        assert_eq!(
            reasons(&task),
            vec![
                InboxDepartureReason::Completed,
                InboxDepartureReason::Deferred("2026-08-05".into()),
                InboxDepartureReason::Project("proj-1".into()),
            ]
        );
    }

    #[test]
    fn a_completed_task_stays_an_inbox_row_after_a_pull() {
        // The server derives isInInbox = false (and isAnytime = false) for a
        // completed task; the unplaced fallback keeps it listed.
        let mut task = inbox_task();
        task.is_completed = true;
        task.is_in_inbox = false;
        assert!(matches_inbox_list(&task));
        assert!(!visible(&task), "not open: completing still departs");
        assert_eq!(reasons(&task), vec![InboxDepartureReason::Completed]);
    }

    #[test]
    fn a_placed_completed_task_does_not_match_the_inbox() {
        let mut task = inbox_task();
        task.is_completed = true;
        task.is_in_inbox = false;
        task.project_id = Some("proj-1".into());
        assert!(!matches_inbox_list(&task));
        task.project_id = None;
        task.start_date = Some("2026-07-01".into());
        assert!(!matches_inbox_list(&task), "any start date places it");
    }

    #[test]
    fn trash_is_the_only_reason_given() {
        let mut task = inbox_task();
        task.is_completed = true;
        task.is_trashed = true;
        task.project_id = Some("proj-1".into());
        assert_eq!(reasons(&task), vec![InboxDepartureReason::Trashed]);
    }

    #[test]
    fn groups_follow_the_leading_reason() {
        use InboxDepartureReason as R;
        assert_eq!(DepartureGroup::of(&[R::Trashed]), DepartureGroup::Deleted);
        assert_eq!(
            DepartureGroup::of(&[R::Completed, R::Project("p".into())]),
            DepartureGroup::Completed
        );
        assert_eq!(DepartureGroup::of(&[R::Today]), DepartureGroup::Moved);
        assert_eq!(DepartureGroup::of(&[R::Filed]), DepartureGroup::Moved);
    }

    #[test]
    fn headers_are_never_inbox_rows() {
        let mut task = inbox_task();
        task.task_type = Some(crate::models::TaskType::Header);
        assert!(!visible(&task));
    }
}
