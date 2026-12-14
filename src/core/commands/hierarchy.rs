//! Status and container writes that must respect the subtask hierarchy
//! (`cli-subtasks`, web `add-web-subtask-status-membership` +
//! `add-web-hierarchy-container-lock`). Split out of `commands.rs` (over its
//! size budget).
//!
//! - **Status on a subtask** keeps its parent (the subtask gains its own
//!   placement), except **Inbox**, which detaches it: a subtask cannot leave
//!   its parent's container while remaining a subtask. The detached task is
//!   re-ranked directly after its former parent's block (rank contract rule
//!   6: detach always re-ranks). The web's Inbox detach keeps the old rank.
//! - **Hierarchy container lock**: a container write aimed at a subtask is
//!   applied to its root, and a root's project/area is pushed to every child
//!   (trashed and logged ones included) with a stale child Inbox flag
//!   cleared — one `ChangeSet`, so one undo entry and one sync batch.

use chrono::{DateTime, Local, NaiveDate};

use super::{
    ChangeSet, GtdFlag, LocationTarget, TaskEditLocation, TaskEditPatch, resolve_location,
};
use crate::core::gtd::{self, GtdStatus};
use crate::core::rank::sets::rank_rows;
use crate::core::rank::{Slot, service};
use crate::models::{Project, Task};

/// Local calendar date of an RFC 3339 `now` (its date prefix if unparseable).
pub(super) fn local_today(now: &str) -> String {
    DateTime::parse_from_rfc3339(now).map_or_else(
        |_| now.get(..10).unwrap_or(now).to_string(),
        |d| d.with_timezone(&Local).format("%Y-%m-%d").to_string(),
    )
}

const fn status_of(flag: &GtdFlag) -> GtdStatus {
    match flag {
        GtdFlag::Inbox => GtdStatus::Inbox,
        GtdFlag::Today => GtdStatus::Today,
        GtdFlag::Anytime => GtdStatus::Anytime,
        GtdFlag::SomedayMaybe => GtdStatus::Someday,
        GtdFlag::WaitingFor => GtdStatus::Waiting,
        GtdFlag::Delegated => GtdStatus::Delegated,
    }
}

/// Record a task in the change set, replacing an earlier entry for it.
fn record(changes: &mut ChangeSet, task: &Task) {
    if let Some(slot) = changes.updated_tasks.iter_mut().find(|t| t.id == task.id) {
        slot.clone_from(task);
    } else {
        changes.updated_task(task);
    }
}

/// Set a GTD status. Today also clears a future defer date and Anytime
/// clears any start date (web `applyGtdStatus` + Move to Anytime,
/// `update-today-arrivals` D4). A status transition to anything but Today
/// releases an arrived start date (D3, `since` = the account's cutoff). On a
/// subtask every status keeps the parent except Inbox, which detaches
/// (`detach_to_inbox`); a root sent to Inbox loses its container and its
/// children follow.
pub(crate) fn set_gtd_flag(
    tasks: &mut [Task],
    task_id: &str,
    flag: GtdFlag,
    now: &str,
    since: Option<NaiveDate>,
) -> ChangeSet {
    let status = status_of(&flag);
    let Some(task) = tasks.iter().find(|t| t.id == task_id) else {
        return ChangeSet::default();
    };
    let today = local_today(now);
    let release = releases_arrival(task, status, &today, since);
    if status == GtdStatus::Inbox && task.parent_id.is_some() {
        let mut changes = detach_to_inbox(tasks, task_id, now);
        if release && let Some(task) = tasks.iter_mut().find(|t| t.id == task_id) {
            task.start_date = None;
            record(&mut changes, task);
        }
        return changes;
    }
    let mut changes = ChangeSet::default();
    if let Some(task) = tasks.iter_mut().find(|t| t.id == task_id) {
        gtd::apply_status(task, status);
        let future = gtd::start_date_is_future(task.start_date.as_deref(), &today);
        if release || flag == GtdFlag::Anytime || (status == GtdStatus::Today && future) {
            task.start_date = None;
        }
        task.updated_at = Some(now.to_string());
        record(&mut changes, task);
    }
    if status == GtdStatus::Inbox {
        propagate_container(tasks, task_id, now, &mut changes);
    }
    changes
}

/// D3: moving an arrived task to a status other than Today, from a different
/// status (or none), clears its start date. A write that keeps the status
/// keeps the date; moving to Today keeps it too (the task joins Today's main
/// area). `today` is the local `YYYY-MM-DD`.
fn releases_arrival(task: &Task, status: GtdStatus, today: &str, since: Option<NaiveDate>) -> bool {
    status != GtdStatus::Today
        && gtd::current_status(task) != Some(status)
        && NaiveDate::parse_from_str(today, "%Y-%m-%d")
            .is_ok_and(|day| gtd::arrived(task, day, since))
}

/// Inbox on a subtask: clear `parent_id` and the container, set Inbox, and
/// re-rank it as a root directly after its former parent's block. The
/// former parent is never touched.
pub(super) fn detach_to_inbox(tasks: &mut [Task], task_id: &str, now: &str) -> ChangeSet {
    let mut changes = ChangeSet::default();
    let Some(parent_id) = tasks
        .iter()
        .find(|t| t.id == task_id)
        .and_then(|t| t.parent_id.clone())
    else {
        return changes;
    };
    let rows = rank_rows(tasks.iter());
    let slot = if rows.iter().any(|r| r.id == parent_id) {
        Slot::Root {
            before_id: Some(parent_id),
            after_id: None,
        }
    } else {
        Slot::tail()
    };
    let order = service::rank_for_slot(&rows, &slot, &[task_id.to_string()]);
    if let Some(task) = tasks.iter_mut().find(|t| t.id == task_id) {
        task.parent_id = None;
        gtd::apply_status(task, GtdStatus::Inbox);
        task.order = Some(order);
        task.updated_at = Some(now.to_string());
        record(&mut changes, task);
    }
    changes
}

/// The lock's propagate step: push `root_id`'s project/area to every child
/// that differs, clearing a child's stale Inbox flag; each changed child is
/// recorded in `changes`. No other child field changes.
pub(super) fn propagate_container(
    tasks: &mut [Task],
    root_id: &str,
    now: &str,
    changes: &mut ChangeSet,
) {
    let Some(root) = tasks.iter().find(|t| t.id == root_id) else {
        return;
    };
    let container = (
        root.project_id.clone(),
        root.project_name.clone(),
        root.area_id.clone(),
        root.area_name.clone(),
    );
    for child in tasks
        .iter_mut()
        .filter(|t| t.parent_id.as_deref() == Some(root_id))
    {
        if child.project_id == container.0 && child.area_id == container.2 && !child.is_in_inbox {
            continue;
        }
        child.project_id.clone_from(&container.0);
        child.project_name.clone_from(&container.1);
        child.area_id.clone_from(&container.2);
        child.area_name.clone_from(&container.3);
        child.is_in_inbox = false;
        child.updated_at = Some(now.to_string());
        record(changes, child);
    }
}

/// The lock's redirect step: the row a container write aimed at `task_id`
/// lands on — its parent when it is a subtask whose parent is local.
pub(super) fn container_root(tasks: &[Task], task_id: &str) -> String {
    tasks
        .iter()
        .find(|t| t.id == task_id)
        .and_then(|t| t.parent_id.as_deref())
        .filter(|pid| tasks.iter().any(|p| p.id == *pid))
        .unwrap_or(task_id)
        .to_string()
}

/// `M` move. Inbox on a subtask detaches it; any other target on a subtask
/// moves its root's whole hierarchy (redirect + propagate).
pub(crate) fn move_task(
    projects: &[Project],
    tasks: &mut [Task],
    task_id: &str,
    target: &LocationTarget,
    now: &str,
) -> ChangeSet {
    let Some(task) = tasks.iter().find(|t| t.id == task_id) else {
        return ChangeSet::default();
    };
    if task.parent_id.is_some() && matches!(target, LocationTarget::Inbox) {
        return detach_to_inbox(tasks, task_id, now);
    }
    let root_id = container_root(tasks, task_id);
    let mut changes = ChangeSet::default();
    let (project_id, area_id) = resolve_location(projects, target);
    if let Some(task) = tasks.iter_mut().find(|t| t.id == root_id) {
        task.project_id = project_id;
        task.area_id = area_id;
        match target {
            // D2: inbox = unprocessed — exclusive status, container cleared.
            LocationTarget::Inbox => gtd::apply_status(task, GtdStatus::Inbox),
            // D2: container assignment clears inbox only (falls back to anytime).
            LocationTarget::Project(_) | LocationTarget::Area(_) => {
                gtd::apply_container_assignment(task);
            }
            // Plain unassignment: status untouched.
            LocationTarget::NoProject => {}
        }
        task.updated_at = Some(now.to_string());
        record(&mut changes, task);
    }
    propagate_container(tasks, &root_id, now, &mut changes);
    changes
}

/// The location the task form derives for a task (mirrors
/// `app/input/normal/edit.rs`), so an edit can tell whether the user changed
/// it.
fn derived_location(task: &Task) -> TaskEditLocation {
    if let Some(pid) = &task.project_id {
        TaskEditLocation::Project(pid.clone())
    } else if let Some(aid) = &task.area_id {
        TaskEditLocation::Area(aid.clone())
    } else if task.is_in_someday_maybe {
        TaskEditLocation::SomedayMaybe
    } else if task.is_waiting_for {
        TaskEditLocation::WaitingFor
    } else if task.is_delegated {
        TaskEditLocation::Delegated
    } else {
        TaskEditLocation::Inbox
    }
}

fn apply_edit_attributes(task: &mut Task, patch: &TaskEditPatch) {
    task.title.clone_from(&patch.title);
    task.notes.clone_from(&patch.notes);
    task.start_date.clone_from(&patch.start_date);
    task.due_date.clone_from(&patch.due_date);
    task.is_flagged = patch.is_flagged;
    task.tags.clone_from(&patch.tags);
    // Written (whole object, other keys kept) only when it changes; the
    // runtime's completion mirror re-evaluates a switch back to mirror.
    if let Some(independent) = patch.completion_independent {
        task.set_completion_independent(independent);
    }
    if let Some(action) = &patch.on_complete {
        task.set_on_complete_action(action.as_ref());
    }
}

/// The full edit form. On a root, the location and Today box set its one
/// status and container (children follow the container). On a subtask only
/// what the user **changed** is written: a new project/area moves the
/// hierarchy, a GTD box becomes its own status (Inbox detaches), Today
/// toggles its own Today; an untouched location never turns an inheriting
/// subtask into one with its own placement.
pub(crate) fn edit_task(
    tasks: &mut [Task],
    task_id: &str,
    patch: TaskEditPatch,
    now: &str,
) -> ChangeSet {
    let Some(task) = tasks.iter().find(|t| t.id == task_id) else {
        return ChangeSet::default();
    };
    if task.parent_id.is_some() {
        return edit_subtask(tasks, task_id, &patch, now);
    }
    let mut changes = ChangeSet::default();
    if let Some(task) = tasks.iter_mut().find(|t| t.id == task_id) {
        apply_edit_attributes(task, &patch);
        task.project_id = match &patch.location {
            TaskEditLocation::Project(id) => Some(id.clone()),
            _ => None,
        };
        task.area_id = match &patch.location {
            TaskEditLocation::Area(id) => Some(id.clone()),
            _ => None,
        };
        // D1/D2: exactly one status. The today checkbox wins over the
        // location; a project/area location without today means anytime.
        let status = if patch.is_in_today {
            GtdStatus::Today
        } else {
            match &patch.location {
                TaskEditLocation::Inbox => GtdStatus::Inbox,
                TaskEditLocation::SomedayMaybe => GtdStatus::Someday,
                TaskEditLocation::WaitingFor => GtdStatus::Waiting,
                TaskEditLocation::Delegated => GtdStatus::Delegated,
                TaskEditLocation::Project(_) | TaskEditLocation::Area(_) => GtdStatus::Anytime,
            }
        };
        gtd::apply_status(task, status);
        // D2: a future start date clears today (task surfaces in Scheduled).
        gtd::clear_today_if_deferred(task, now);
        task.updated_at = Some(now.to_string());
        record(&mut changes, task);
    }
    propagate_container(tasks, task_id, now, &mut changes);
    changes
}

fn edit_subtask(tasks: &mut [Task], task_id: &str, patch: &TaskEditPatch, now: &str) -> ChangeSet {
    let Some(before) = tasks.iter().find(|t| t.id == task_id).cloned() else {
        return ChangeSet::default();
    };
    let location_changed = derived_location(&before) != patch.location;
    if let Some(task) = tasks.iter_mut().find(|t| t.id == task_id) {
        apply_edit_attributes(task, patch);
        task.updated_at = Some(now.to_string());
    }
    let mut changes = ChangeSet::default();
    if location_changed {
        match &patch.location {
            TaskEditLocation::Inbox => {
                let mut detached = detach_to_inbox(tasks, task_id, now);
                changes.updated_tasks.append(&mut detached.updated_tasks);
            }
            TaskEditLocation::SomedayMaybe => set_own_status(tasks, task_id, GtdStatus::Someday),
            TaskEditLocation::WaitingFor => set_own_status(tasks, task_id, GtdStatus::Waiting),
            TaskEditLocation::Delegated => set_own_status(tasks, task_id, GtdStatus::Delegated),
            TaskEditLocation::Project(id) => {
                move_hierarchy_to(tasks, task_id, Some(id.clone()), None, now, &mut changes);
            }
            TaskEditLocation::Area(id) => {
                move_hierarchy_to(tasks, task_id, None, Some(id.clone()), now, &mut changes);
            }
        }
    }
    let detached = location_changed && patch.location == TaskEditLocation::Inbox;
    if !detached
        && patch.is_in_today != before.is_in_today
        && let Some(task) = tasks.iter_mut().find(|t| t.id == task_id)
    {
        if patch.is_in_today {
            gtd::apply_status(task, GtdStatus::Today);
            gtd::clear_today_if_deferred(task, now);
        } else {
            // Unticking its own Today returns it to its parent's placement.
            gtd::clear_status_flags(task);
        }
    }
    if let Some(task) = tasks.iter().find(|t| t.id == task_id) {
        record(&mut changes, task);
    }
    changes
}

fn set_own_status(tasks: &mut [Task], task_id: &str, status: GtdStatus) {
    if let Some(task) = tasks.iter_mut().find(|t| t.id == task_id) {
        gtd::apply_status(task, status);
    }
}

/// Redirect a subtask's container write to its root, then propagate.
fn move_hierarchy_to(
    tasks: &mut [Task],
    task_id: &str,
    project_id: Option<String>,
    area_id: Option<String>,
    now: &str,
    changes: &mut ChangeSet,
) {
    let root_id = container_root(tasks, task_id);
    if let Some(root) = tasks.iter_mut().find(|t| t.id == root_id) {
        root.project_id = project_id;
        root.area_id = area_id;
        gtd::apply_container_assignment(root);
        root.updated_at = Some(now.to_string());
        record(changes, root);
    }
    propagate_container(tasks, &root_id, now, changes);
}

#[cfg(test)]
mod tests {
    use super::super::tests::{NOW, project, task};
    use super::*;
    use crate::models::Tag;

    fn child(id: &str, parent: &str, order: &str) -> Task {
        Task {
            parent_id: Some(parent.into()),
            project_id: Some("p1".into()),
            area_id: Some("a1".into()),
            order: Some(order.into()),
            ..task(id)
        }
    }

    /// Parent `p` (project p1 / area a1) with children `c1`, `c2`, then a
    /// following root `r`.
    fn family() -> Vec<Task> {
        vec![
            Task {
                project_id: Some("p1".into()),
                area_id: Some("a1".into()),
                is_anytime: true,
                order: Some("0|h".into()),
                ..task("p")
            },
            child("c1", "p", "0|hi"),
            child("c2", "p", "0|hj"),
            Task {
                order: Some("0|k".into()),
                ..task("r")
            },
        ]
    }

    fn get<'a>(tasks: &'a [Task], id: &str) -> &'a Task {
        tasks.iter().find(|t| t.id == id).unwrap()
    }

    #[test]
    fn move_task_to_project_inherits_project_area() {
        let projects = vec![project("p1", Some("a1"))];
        let mut tasks = vec![task("t1")];

        let changes = move_task(
            &projects,
            &mut tasks,
            "t1",
            &LocationTarget::Project("p1".into()),
            NOW,
        );

        assert_eq!(tasks[0].project_id.as_deref(), Some("p1"));
        assert_eq!(tasks[0].area_id.as_deref(), Some("a1"));
        assert_eq!(changes.updated_tasks.len(), 1);
    }

    #[test]
    fn set_inbox_flag_clears_location_and_other_flags() {
        let mut tasks = vec![Task {
            project_id: Some("p1".into()),
            area_id: Some("a1".into()),
            is_in_today: true,
            is_anytime: true,
            ..task("t1")
        }];

        set_gtd_flag(&mut tasks, "t1", GtdFlag::Inbox, NOW, None);

        assert!(tasks[0].is_in_inbox);
        assert!(!tasks[0].is_in_today);
        assert!(!tasks[0].is_anytime);
        assert!(tasks[0].project_id.is_none());
        assert!(tasks[0].area_id.is_none());
    }

    #[test]
    fn a_status_on_a_subtask_keeps_its_parent() {
        for (flag, check) in [
            (
                GtdFlag::Today,
                (|t: &Task| t.is_in_today) as fn(&Task) -> bool,
            ),
            (GtdFlag::SomedayMaybe, |t: &Task| t.is_in_someday_maybe),
            (GtdFlag::WaitingFor, |t: &Task| t.is_waiting_for),
            (GtdFlag::Delegated, |t: &Task| t.is_delegated),
        ] {
            let mut tasks = family();
            let changes = set_gtd_flag(&mut tasks, "c1", flag.clone(), NOW, None);
            let c1 = get(&tasks, "c1");
            assert!(check(c1), "{flag:?} set");
            assert_eq!(c1.parent_id.as_deref(), Some("p"), "{flag:?} keeps parent");
            assert_eq!(c1.project_id.as_deref(), Some("p1"));
            assert_eq!(c1.order.as_deref(), Some("0|hi"), "no rank write");
            assert_eq!(changes.updated_tasks.len(), 1);
        }
    }

    #[test]
    fn today_clears_a_future_defer_date() {
        let mut tasks = family();
        tasks[1].start_date = Some("2099-01-01".into());
        set_gtd_flag(&mut tasks, "c1", GtdFlag::Today, NOW, None);
        assert!(get(&tasks, "c1").start_date.is_none());

        let mut tasks = family();
        tasks[1].start_date = Some("2020-01-01".into());
        set_gtd_flag(&mut tasks, "c1", GtdFlag::Today, NOW, None);
        assert_eq!(get(&tasks, "c1").start_date.as_deref(), Some("2020-01-01"));
    }

    // ── D3: a status transition releases an arrived start date ─────────

    const SINCE: Option<NaiveDate> = NaiveDate::from_ymd_opt(2026, 5, 1);

    /// A root that arrived on 2026-05-04 (NOW is 2026-05-06), cutoff 05-01.
    fn arrived(status: fn(&mut Task)) -> Vec<Task> {
        let mut t = Task {
            project_id: Some("p1".into()),
            start_date: Some("2026-05-04".into()),
            ..task("t1")
        };
        status(&mut t);
        vec![t]
    }

    #[test]
    fn a_transition_off_an_arrived_task_clears_its_start_date() {
        for flag in [
            GtdFlag::Inbox,
            GtdFlag::SomedayMaybe,
            GtdFlag::WaitingFor,
            GtdFlag::Delegated,
            GtdFlag::Anytime,
        ] {
            let mut tasks = arrived(|t| t.is_in_today = false);
            let changes = set_gtd_flag(&mut tasks, "t1", flag.clone(), NOW, SINCE);
            assert!(tasks[0].start_date.is_none(), "{flag:?} releases it");
            assert_eq!(changes.updated_tasks[0].start_date, None, "{flag:?} synced");
        }
    }

    #[test]
    fn moving_an_arrived_task_to_today_keeps_its_date() {
        let mut tasks = arrived(|t| t.is_anytime = true);
        set_gtd_flag(&mut tasks, "t1", GtdFlag::Today, NOW, SINCE);
        assert!(tasks[0].is_in_today);
        assert_eq!(tasks[0].start_date.as_deref(), Some("2026-05-04"));
    }

    #[test]
    fn a_write_that_keeps_the_status_keeps_the_date() {
        let mut tasks = arrived(|t| t.is_in_someday_maybe = true);
        set_gtd_flag(&mut tasks, "t1", GtdFlag::SomedayMaybe, NOW, SINCE);
        assert_eq!(tasks[0].start_date.as_deref(), Some("2026-05-04"));
    }

    #[test]
    fn move_to_anytime_always_clears_the_start_date() {
        // Already Anytime: no transition, but Move to Anytime clears it (D4).
        let mut tasks = arrived(|t| t.is_anytime = true);
        set_gtd_flag(&mut tasks, "t1", GtdFlag::Anytime, NOW, SINCE);
        assert!(tasks[0].is_anytime && tasks[0].start_date.is_none());
        // A future defer date goes too.
        let mut tasks = arrived(|t| t.start_date = Some("2099-01-01".into()));
        set_gtd_flag(&mut tasks, "t1", GtdFlag::Anytime, NOW, SINCE);
        assert!(tasks[0].start_date.is_none());
    }

    #[test]
    fn a_start_date_that_has_not_arrived_is_kept() {
        // Before the cutoff (not an arrival) and the unknown-cutoff rule.
        let mut tasks = arrived(|t| t.start_date = Some("2026-04-20".into()));
        set_gtd_flag(&mut tasks, "t1", GtdFlag::SomedayMaybe, NOW, SINCE);
        assert_eq!(tasks[0].start_date.as_deref(), Some("2026-04-20"));
        let mut tasks = arrived(|_| {});
        set_gtd_flag(&mut tasks, "t1", GtdFlag::WaitingFor, NOW, None);
        assert_eq!(tasks[0].start_date.as_deref(), Some("2026-05-04"));
    }

    #[test]
    fn an_arrived_subtask_sent_to_inbox_detaches_without_its_date() {
        let mut tasks = family();
        tasks[1].start_date = Some("2026-05-04".into());
        let changes = set_gtd_flag(&mut tasks, "c1", GtdFlag::Inbox, NOW, SINCE);
        let c1 = get(&tasks, "c1");
        assert!(c1.parent_id.is_none() && c1.is_in_inbox && c1.start_date.is_none());
        assert_eq!(changes.updated_tasks.len(), 1);
        assert_eq!(changes.updated_tasks[0].start_date, None);
    }

    #[test]
    fn inbox_on_a_subtask_detaches_it_after_its_former_parents_block() {
        let mut tasks = family();
        let changes = set_gtd_flag(&mut tasks, "c1", GtdFlag::Inbox, NOW, None);
        let c1 = get(&tasks, "c1").clone();
        assert!(c1.parent_id.is_none() && c1.is_in_inbox);
        assert!(c1.project_id.is_none() && c1.area_id.is_none());
        let order = c1.order.clone().unwrap();
        // After the remaining block (p, c2) and before the next root r.
        assert!(order.as_str() > "0|hj" && order.as_str() < "0|k", "{order}");
        // The former parent is untouched; one row written.
        assert_eq!(changes.updated_tasks.len(), 1);
        assert_eq!(get(&tasks, "p").project_id.as_deref(), Some("p1"));
    }

    #[test]
    fn moving_a_subtask_moves_the_whole_hierarchy_in_one_change_set() {
        let projects = vec![project("p1", Some("a1")), project("p2", Some("a2"))];
        let mut tasks = family();
        tasks[2].is_in_inbox = true; // stale child Inbox flag
        let changes = move_task(
            &projects,
            &mut tasks,
            "c1",
            &LocationTarget::Project("p2".into()),
            NOW,
        );
        for id in ["p", "c1", "c2"] {
            let t = get(&tasks, id);
            assert_eq!(t.project_id.as_deref(), Some("p2"), "{id}");
            assert_eq!(t.area_id.as_deref(), Some("a2"), "{id}");
        }
        assert!(!get(&tasks, "c2").is_in_inbox, "stale child Inbox cleared");
        assert_eq!(get(&tasks, "c1").parent_id.as_deref(), Some("p"));
        let mut ids: Vec<&str> = changes
            .updated_tasks
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        ids.sort_unstable();
        assert_eq!(ids, ["c1", "c2", "p"]);
    }

    #[test]
    fn m_to_inbox_on_a_subtask_is_a_detach_that_never_touches_the_parent() {
        let mut tasks = family();
        let changes = move_task(&[], &mut tasks, "c2", &LocationTarget::Inbox, NOW);
        assert!(get(&tasks, "c2").parent_id.is_none());
        assert_eq!(get(&tasks, "p").project_id.as_deref(), Some("p1"));
        assert_eq!(changes.updated_tasks.len(), 1);
    }

    fn patch_for(t: &Task) -> TaskEditPatch {
        TaskEditPatch {
            title: t.title.clone(),
            notes: t.notes.clone(),
            start_date: t.start_date.clone(),
            due_date: t.due_date.clone(),
            is_flagged: t.is_flagged,
            is_in_today: t.is_in_today,
            location: derived_location(t),
            tags: Vec::<Tag>::new(),
            completion_independent: None,
            on_complete: None,
        }
    }

    /// Spec "Setting a parent to Independent" / "An unrelated edit leaves
    /// options alone".
    #[test]
    fn the_edit_form_writes_the_completion_option_only_when_it_changes() {
        let mut tasks = family();
        tasks[0].options = Some(serde_json::json!({"onComplete": [{"action": "createTask"}]}));
        let mut patch = patch_for(get(&tasks, "p"));
        patch.title = "Renamed".to_string();
        patch.completion_independent = Some(false);
        edit_task(&mut tasks, "p", patch.clone(), NOW);
        assert!(
            !get(&tasks, "p").options_edited,
            "unchanged option: not sent"
        );

        patch.completion_independent = Some(true);
        edit_task(&mut tasks, "p", patch, NOW);
        let p = get(&tasks, "p");
        assert!(p.options_edited && p.is_completion_independent());
        assert_eq!(
            p.options.as_ref().unwrap()["onComplete"],
            serde_json::json!([{"action": "createTask"}])
        );
    }

    #[test]
    fn editing_only_the_title_of_a_subtask_keeps_it_inheriting() {
        let mut tasks = family();
        let mut patch = patch_for(get(&tasks, "c1"));
        patch.title = "renamed".into();
        edit_task(&mut tasks, "c1", patch, NOW);
        let c1 = get(&tasks, "c1");
        assert_eq!(c1.title, "renamed");
        assert!(!gtd::has_own_status(c1), "no own status invented");
        assert_eq!(c1.parent_id.as_deref(), Some("p"));

        // An Inbox parent's child derives location Inbox: still no detach.
        let mut tasks = vec![
            Task {
                is_in_inbox: true,
                ..task("ip")
            },
            Task {
                parent_id: Some("ip".into()),
                ..task("ic")
            },
        ];
        let mut patch = patch_for(get(&tasks, "ic"));
        patch.title = "x".into();
        edit_task(&mut tasks, "ic", patch, NOW);
        assert_eq!(get(&tasks, "ic").parent_id.as_deref(), Some("ip"));
    }

    #[test]
    fn editing_a_subtasks_project_moves_the_hierarchy() {
        let mut tasks = family();
        let mut patch = patch_for(get(&tasks, "c1"));
        patch.location = TaskEditLocation::Project("p2".into());
        let changes = edit_task(&mut tasks, "c1", patch, NOW);
        for id in ["p", "c1", "c2"] {
            assert_eq!(get(&tasks, id).project_id.as_deref(), Some("p2"), "{id}");
        }
        assert_eq!(changes.updated_tasks.len(), 3);
    }

    #[test]
    fn editing_today_on_a_subtask_toggles_its_own_today() {
        let mut tasks = family();
        let mut patch = patch_for(get(&tasks, "c1"));
        patch.is_in_today = true;
        edit_task(&mut tasks, "c1", patch, NOW);
        assert!(get(&tasks, "c1").is_in_today);

        let mut patch = patch_for(get(&tasks, "c1"));
        patch.is_in_today = false;
        edit_task(&mut tasks, "c1", patch, NOW);
        assert!(
            !gtd::has_own_status(get(&tasks, "c1")),
            "back to inheriting"
        );
    }

    #[test]
    fn a_same_parent_reorder_is_rank_only() {
        let mut tasks = family();
        tasks[1].is_in_someday_maybe = true;
        tasks[1].start_date = Some("2099-01-01".into());
        super::super::reorder_task(
            &mut tasks,
            "c1",
            super::super::TaskReorderPatch {
                order: "0|hk".into(),
                // A drop inside another section must not move a subtask.
                project_id: Some("elsewhere".into()),
                area_id: None,
                parent: None,
                restore_status: None,
                carried: vec![],
            },
            NOW,
        );
        let c1 = get(&tasks, "c1");
        assert_eq!(c1.order.as_deref(), Some("0|hk"));
        assert!(c1.is_in_someday_maybe, "own status kept");
        assert_eq!(c1.start_date.as_deref(), Some("2099-01-01"));
        assert_eq!(c1.project_id.as_deref(), Some("p1"), "container untouched");
        assert_eq!(c1.parent_id.as_deref(), Some("p"));
    }

    #[test]
    fn editing_a_roots_project_carries_its_children() {
        let mut tasks = family();
        let mut patch = patch_for(get(&tasks, "p"));
        patch.location = TaskEditLocation::Project("p9".into());
        edit_task(&mut tasks, "p", patch, NOW);
        assert_eq!(get(&tasks, "c2").project_id.as_deref(), Some("p9"));
        assert!(get(&tasks, "c2").area_id.is_none());
    }
}
