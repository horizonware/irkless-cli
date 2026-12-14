//! `update-today-arrivals` D3: every local status transition to anything
//! but Today releases an arrived start date (`gtd::release_arrival_on_transition`);
//! Move to Anytime always clears it (D4).

use chrono::NaiveDate;

use super::status_groups::move_to_status_group;
use super::tests::{NOW, task};
use super::{
    GtdFlag, LocationTarget, TaskEditLocation, TaskEditPatch, TaskReorderPatch, edit_task,
    move_task, reorder_task, set_gtd_flag,
};
use crate::core::status_groups::GroupMove;
use crate::models::Task;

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

fn get<'a>(tasks: &'a [Task], id: &str) -> &'a Task {
    tasks.iter().find(|t| t.id == id).unwrap()
}

/// Parent `p` (project p1) with child `c1` that arrived on 2026-05-04.
fn family() -> Vec<Task> {
    vec![
        Task {
            project_id: Some("p1".into()),
            is_anytime: true,
            order: Some("0|h".into()),
            ..task("p")
        },
        Task {
            parent_id: Some("p".into()),
            project_id: Some("p1".into()),
            start_date: Some("2026-05-04".into()),
            order: Some("0|hi".into()),
            ..task("c1")
        },
    ]
}

fn edit(t: &Task, location: TaskEditLocation, is_in_today: bool) -> TaskEditPatch {
    TaskEditPatch {
        title: t.title.clone(),
        notes: None,
        start_date: t.start_date.clone(),
        due_date: None,
        is_flagged: false,
        is_in_today,
        location,
        tags: Vec::new(),
        completion_independent: None,
        on_complete: None,
    }
}

#[test]
fn moving_an_arrived_root_to_inbox_clears_its_date() {
    let mut tasks = arrived(|t| t.is_anytime = true);
    move_task(&[], &mut tasks, "t1", &LocationTarget::Inbox, NOW, SINCE);
    assert!(tasks[0].is_in_inbox && tasks[0].start_date.is_none());
}

#[test]
fn moving_an_arrived_subtask_to_inbox_detaches_it_without_its_date() {
    let mut tasks = family();
    move_task(&[], &mut tasks, "c1", &LocationTarget::Inbox, NOW, SINCE);
    let c1 = get(&tasks, "c1");
    assert!(c1.parent_id.is_none() && c1.start_date.is_none());
}

#[test]
fn an_edit_that_changes_the_status_releases_the_date() {
    let mut tasks = arrived(|t| t.is_anytime = true);
    let patch = edit(&tasks[0], TaskEditLocation::SomedayMaybe, false);
    edit_task(&mut tasks, "t1", patch, NOW, SINCE);
    assert!(tasks[0].is_in_someday_maybe && tasks[0].start_date.is_none());
}

#[test]
fn an_edit_that_keeps_the_status_or_ticks_today_keeps_the_date() {
    let mut tasks = arrived(|t| t.is_anytime = true);
    let patch = edit(&tasks[0], TaskEditLocation::Project("p1".into()), false);
    edit_task(&mut tasks, "t1", patch, NOW, SINCE);
    assert_eq!(
        tasks[0].start_date.as_deref(),
        Some("2026-05-04"),
        "same status"
    );
    let patch = edit(&tasks[0], TaskEditLocation::Project("p1".into()), true);
    edit_task(&mut tasks, "t1", patch, NOW, SINCE);
    assert!(tasks[0].is_in_today);
    assert_eq!(tasks[0].start_date.as_deref(), Some("2026-05-04"), "Today");
}

#[test]
fn an_edit_giving_a_subtask_a_status_releases_its_date() {
    let mut tasks = family();
    let patch = edit(&tasks[1], TaskEditLocation::WaitingFor, false);
    edit_task(&mut tasks, "c1", patch, NOW, SINCE);
    let c1 = get(&tasks, "c1");
    assert!(c1.is_waiting_for && c1.start_date.is_none());
}

#[test]
fn a_status_group_move_releases_an_arrived_date() {
    let mut tasks = arrived(|t| t.is_in_someday_maybe = true);
    move_to_status_group(&mut tasks, "t1", &GroupMove::Active, NOW, SINCE);
    assert!(tasks[0].is_anytime && tasks[0].start_date.is_none());
    // Today stays Today through an Active move: no transition, date kept.
    let mut tasks = arrived(|t| {
        t.is_in_today = true;
        t.is_in_someday_maybe = true;
    });
    move_to_status_group(&mut tasks, "t1", &GroupMove::Active, NOW, SINCE);
    assert_eq!(tasks[0].start_date.as_deref(), Some("2026-05-04"));
}

#[test]
fn a_detach_into_a_status_context_releases_an_arrived_date() {
    let mut tasks = family();
    let patch = TaskReorderPatch {
        order: "0|z".into(),
        project_id: Some("p1".into()),
        area_id: None,
        parent: Some(None),
        restore_status: Some(crate::core::gtd::GtdStatus::Someday),
        carried: vec![],
    };
    reorder_task(&mut tasks, "c1", patch, NOW, SINCE);
    let c1 = get(&tasks, "c1");
    assert!(c1.parent_id.is_none() && c1.is_in_someday_maybe && c1.start_date.is_none());
}
