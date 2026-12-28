//! Two windows on one store: neither writes back its old copy of a row.

use super::handler_tests::{harness, store_task};
use super::*;
use crate::app::{MoveTarget, PendingMutation, ReorderDrop};
use crate::core::plans;
use crate::core::workspace::WorkspaceKinds;
use crate::runtime::process_next_mutation;
use tempfile::TempDir;

/// Another window on the store in `dir`, showing what `app` shows.
fn another_window(dir: &TempDir, app: &App) -> (StoreHandler, App) {
    let (sync_cmd_tx, _) = mpsc::channel(16);
    let store = Store::new_at(dir.path().to_path_buf()).unwrap();
    let handler = StoreHandler {
        store: Arc::new(Mutex::new(store)),
        sync_cmd_tx,
        client: None,
    };
    let tasks = app.data.tasks.clone();
    let dir = Some(dir.path().to_path_buf());
    (handler, App::new(vec![], vec![], tasks, vec![], dir))
}

#[tokio::test]
async fn windows_that_change_other_fields_of_a_task_keep_both() {
    let (one, mut app_one, tmp, _rx) = harness();
    let (two, mut app_two) = another_window(&tmp, &app_one);
    let notes = one
        .handle_update_notes(&app_one.mutation_context(), "t1".into(), "read me".into())
        .await;
    app_one.apply_outcome(notes);
    let flag = two
        .handle_toggle_flag(&app_two.mutation_context(), "t1".into())
        .await;
    app_two.apply_outcome(flag);

    let stored = store_task(&one).unwrap();
    assert!(stored.is_flagged);
    assert_eq!(stored.notes.as_deref(), Some("read me"));
    let shown = &app_two.data.tasks[0];
    assert_eq!(shown.notes.as_deref(), Some("read me"), "shown at once");
}

#[tokio::test]
async fn a_rank_shown_before_it_is_saved_is_saved_over_the_other_windows_change() {
    let (one, app_one, tmp, _rx) = harness();
    let (two, mut app_two) = another_window(&tmp, &app_one);
    one.handle_update_notes(&app_one.mutation_context(), "t1".into(), "read me".into())
        .await;
    // As a drag does it.
    app_two.data.tasks[0].order = Some("0|k".into());
    let patch = TaskReorderPatch {
        order: "0|k".into(),
        project_id: None,
        area_id: None,
        parent: None,
        restore_status: None,
        carried: vec![],
    };
    let moved = two
        .handle_reorder_task(&app_two.mutation_context(), "t1".into(), patch)
        .await;
    app_two.apply_outcome(moved);

    let stored = store_task(&one).unwrap();
    assert_eq!(stored.order.as_deref(), Some("0|k"));
    assert_eq!(stored.notes.as_deref(), Some("read me"));
}

#[tokio::test]
async fn a_change_to_a_task_another_window_deleted_says_so() {
    let (one, app_one, tmp, _rx) = harness();
    let (two, mut app_two) = another_window(&tmp, &app_one);
    let store = one.store.lock().await;
    store.remove_entity::<Task>("t1").unwrap();
    drop(store);
    let flag = two
        .handle_toggle_flag(&app_two.mutation_context(), "t1".into())
        .await;
    assert!(flag.undo.is_none(), "nothing to undo");
    app_two.apply_outcome(flag);

    assert!(store_task(&one).is_none(), "not brought back");
    assert!(app_two.data.tasks.is_empty());
    let said = app_two.undo.feedback.as_deref().unwrap();
    assert!(said.contains("1 item was deleted meanwhile"), "{said}");
}

#[tokio::test]
async fn an_undo_puts_back_what_was_stored_before_the_change() {
    let (one, app_one, tmp, _rx) = harness();
    let (two, mut app_two) = another_window(&tmp, &app_one);
    one.handle_update_notes(&app_one.mutation_context(), "t1".into(), "read me".into())
        .await;
    let flag = two
        .handle_toggle_flag(&app_two.mutation_context(), "t1".into())
        .await;
    app_two.apply_outcome(flag);
    crate::runtime::mutations::dispatch::run_history(&mut app_two, &two, Direction::Undo).await;
    let stored = store_task(&one).unwrap();
    assert!(!stored.is_flagged);
    assert_eq!(stored.notes.as_deref(), Some("read me"));
}

#[tokio::test]
async fn a_task_dropped_elsewhere_lands_there_whole() {
    let (one, app_one, tmp, _rx) = harness();
    let (two, mut app_two) = another_window(&tmp, &app_one);
    one.handle_update_notes(&app_one.mutation_context(), "t1".into(), "read me".into())
        .await;
    let drop = async |app: &mut App, parent: Option<&str>, project: Option<&str>, today: bool| {
        let shown = &mut app.data.tasks[0];
        let before = Some(Box::new(shown.clone()));
        // As a drag does it.
        shown.order = Some("0|m".into());
        shown.project_id = project.map(Into::into);
        shown.parent_id = parent.map(Into::into);
        shown.is_in_today = today;
        app.enqueue_mutation(PendingMutation::ReorderDrop(ReorderDrop::Task {
            task_id: "t1".into(),
            new_order: "0|m".into(),
            new_project_id: project.map(Into::into),
            new_area_id: None,
            new_parent: Some(parent.map(Into::into)),
            restore_status: today.then_some(crate::core::gtd::GtdStatus::Today),
            carried: vec![],
            before,
        }));
        process_next_mutation(app, &two).await;
        store_task(&two).unwrap()
    };
    let nested = drop(&mut app_two, Some("p1"), None, false).await;
    assert_eq!(nested.parent_id.as_deref(), Some("p1"));
    let detached = drop(&mut app_two, None, Some("x"), true).await;
    assert_eq!(detached.parent_id, None);
    assert_eq!(detached.project_id.as_deref(), Some("x"));
    assert!(detached.is_in_today);
    assert_eq!(detached.notes.as_deref(), Some("read me"));
}

#[tokio::test]
async fn words_of_success_do_not_hide_that_the_row_is_gone() {
    let (one, app_one, tmp, _rx) = harness();
    let (two, _) = another_window(&tmp, &app_one);
    let store = one.store.lock().await;
    store.remove_entity::<Task>("t1").unwrap();
    drop(store);
    let moved = two
        .handle_trash_task(&app_one.mutation_context(), "t1".into())
        .await;
    let said = moved.feedback.unwrap().text();
    assert!(said.contains("deleted meanwhile"), "{said}");
}

#[tokio::test]
async fn a_drop_from_a_stale_list_changes_only_the_order() {
    let (one, app_one, tmp, _rx) = harness();
    let (two, app_two) = another_window(&tmp, &app_one);
    let store = one.store.lock().await;
    let moved = store.update_entity::<Task>("t1", |t| {
        t.is_in_someday_maybe = true;
        t.project_id = Some("p9".into());
    });
    moved.unwrap();
    drop(store);
    let patch = TaskReorderPatch {
        order: "0|k".into(),
        project_id: None,
        area_id: None,
        parent: None,
        restore_status: None,
        carried: vec![],
    };
    two.handle_reorder_task(&app_two.mutation_context(), "t1".into(), patch)
        .await;
    let stored = store_task(&one).unwrap();
    assert_eq!(stored.order.as_deref(), Some("0|k"));
    assert!(stored.is_in_someday_maybe);
    assert_eq!(stored.project_id.as_deref(), Some("p9"));
}

#[tokio::test]
async fn windows_that_complete_the_last_two_subtasks_complete_the_parent() {
    let (one, mut app_one, tmp, _rx) = harness();
    let kids = ["k1", "k2"].map(|id| Task {
        id: id.into(),
        title: id.into(),
        parent_id: Some("t1".into()),
        ..Task::default()
    });
    let store = one.store.lock().await;
    for kid in &kids {
        store.add_entity(kid.clone()).unwrap();
    }
    drop(store);
    app_one.data.tasks.extend(kids);
    let (two, app_two) = another_window(&tmp, &app_one);
    one.handle_toggle_completion(&app_one.mutation_context(), "k1".into())
        .await;
    let last = two
        .handle_toggle_completion(&app_two.mutation_context(), "k2".into())
        .await;
    assert!(store_task(&one).unwrap().is_completed);
    let shown = last.landed.unwrap().workspace.tasks;
    assert!(shown.iter().find(|t| t.id == "t1").unwrap().is_completed);
}

/// The row changes while the form is open, before (`reloaded`) and after this
/// window took that over; then the form is saved with a new title.
#[tokio::test]
async fn a_form_saves_only_what_was_changed_in_it() {
    let (one, app_one, tmp, _rx) = harness();
    let (two, mut app_two) = another_window(&tmp, &app_one);
    for reloaded in [false, true] {
        let mut form = app::TaskFormState::to_edit(&app_two.data.tasks[0], vec![], 0);
        form.title = format!("Renamed {reloaded}");
        let store = one.store.lock().await;
        let changed = store.update_entity::<Task>("t1", |t| {
            t.is_flagged = !reloaded;
            t.notes = Some(format!("read {reloaded}"));
        });
        changed.unwrap();
        drop(store);
        if reloaded {
            app_two.data.tasks = vec![store_task(&one).unwrap()];
        }
        app_two.enqueue_mutation(PendingMutation::EditTask(form));
        process_next_mutation(&mut app_two, &two).await;
        let stored = store_task(&one).unwrap();
        assert_eq!(stored.title, format!("Renamed {reloaded}"));
        assert_eq!(stored.is_flagged, !reloaded);
        assert_eq!(stored.notes, Some(format!("read {reloaded}")));
    }
}

/// A new plan is active from the start.
#[tokio::test]
async fn one_plan_is_active_when_windows_make_two() {
    let (one, app_one, tmp, _rx) = harness();
    let (two, app_two) = another_window(&tmp, &app_one);
    for (window, app, id) in [(&one, &app_one, "p1"), (&two, &app_two, "p2")] {
        let ctx = app.mutation_context();
        let changes = plans::create(&ctx.workspace.plans, id.into(), id, "", false, "now");
        let write = app::PlanWrite {
            label: "Plan".into(),
            changes,
            feedback: None,
            record_undo: true,
            select: None,
        };
        let made = window.handle_write_plans(&ctx, write).await;
        assert!(made.landed.is_some());
    }
    let store = one.store.lock().await;
    let plans = store
        .load_workspace_kinds(WorkspaceKinds::ALL)
        .unwrap()
        .plans;
    assert_eq!(plans.len(), 2);
    assert_eq!(plans::active_plan(&plans).unwrap().id, "p2");
    assert_eq!(plans.iter().filter(|p| p.is_active).count(), 1);
}

/// Undoing the plan one window made leaves the other's alone and active.
#[tokio::test]
async fn undoing_a_new_plan_leaves_the_plan_made_in_another_window() {
    let (one, mut app_one, tmp, _rx) = harness();
    let (two, mut app_two) = another_window(&tmp, &app_one);
    for (window, app, id) in [(&one, &mut app_one, "p1"), (&two, &mut app_two, "p2")] {
        let ctx = app.mutation_context();
        let changes = plans::create(&ctx.workspace.plans, id.into(), id, "", false, "now");
        let write = app::PlanWrite {
            label: "Plan".into(),
            changes,
            feedback: None,
            record_undo: true,
            select: None,
        };
        let made = window.handle_write_plans(&ctx, write).await;
        app.apply_outcome(made);
    }
    crate::runtime::mutations::dispatch::run_history(&mut app_one, &one, Direction::Undo).await;
    let store = one.store.lock().await;
    let kinds = store.load_workspace_kinds(WorkspaceKinds::ALL).unwrap();
    let left: Vec<_> = kinds.plans.iter().map(|p| (&*p.id, p.is_active)).collect();
    assert_eq!(left, [("p2", true)]);
}

/// Notes cleared and put back in this window end as they were, while the
/// other window's flag, made in between, stays.
#[tokio::test]
async fn a_field_cleared_and_put_back_keeps_what_changed_elsewhere() {
    let (one, app_one, tmp, _rx) = harness();
    one.handle_update_notes(&app_one.mutation_context(), "t1".into(), "read me".into())
        .await;
    let (two, mut app_two) = another_window(&tmp, &app_one);
    app_two.data.tasks = vec![store_task(&one).unwrap()];
    for notes in ["", "read me"] {
        let ctx = app_two.mutation_context();
        let saved = two.handle_update_notes(&ctx, "t1".into(), notes.into());
        app_two.apply_outcome(saved.await);
        let stored = store_task(&one).unwrap();
        assert_eq!(stored.notes.as_deref().unwrap_or_default(), notes);
        if notes.is_empty() {
            one.handle_toggle_flag(&app_one.mutation_context(), "t1".into())
                .await;
        }
    }
    assert!(store_task(&one).unwrap().is_flagged);
}

/// Cleared here, then changed in the other window, which hadn't seen it.
#[tokio::test]
async fn a_field_cleared_here_can_be_filled_in_another_window() {
    let (one, app_one, tmp, _rx) = harness();
    one.handle_update_notes(&app_one.mutation_context(), "t1".into(), "read me".into())
        .await;
    let (two, mut app_two) = another_window(&tmp, &app_one);
    app_two.data.tasks = vec![store_task(&one).unwrap()];
    one.handle_update_notes(&app_one.mutation_context(), "t1".into(), String::new())
        .await;
    let ctx = app_two.mutation_context();
    two.handle_update_notes(&ctx, "t1".into(), "new".into())
        .await;
    assert_eq!(store_task(&one).unwrap().notes.as_deref(), Some("new"));
}

/// A repeat rule is set or stopped elsewhere; this window, which still shows
/// the old row, changes something else about it.
#[tokio::test]
async fn a_change_from_an_old_row_leaves_the_repeat_rule_alone() {
    for stopped in [false, true] {
        let (one, app_one, tmp, _rx) = harness();
        let rule = |rrule: &str| {
            let rule = serde_json::json!({"repeatMode": "schedule", "rruleString": rrule});
            serde_json::from_value(rule).unwrap()
        };
        let store = one.store.lock().await;
        let set = |task: &mut Task| {
            task.is_template = true;
            task.recurrence = Some(rule("FREQ=DAILY"));
            task.template_id = Some("series".into());
        };
        store.update_entity::<Task>("t1", set).unwrap().unwrap();
        drop(store);
        let (two, mut app_two) = another_window(&tmp, &app_one);
        app_two.data.tasks = vec![store_task(&one).unwrap()];
        let store = one.store.lock().await;
        let change = |task: &mut Task| {
            task.is_template = !stopped;
            task.recurrence = (!stopped).then(|| rule("FREQ=WEEKLY"));
            task.template_id = None;
        };
        store.update_entity::<Task>("t1", change).unwrap().unwrap();
        drop(store);

        let ctx = app_two.mutation_context();
        two.handle_toggle_flag(&ctx, "t1".into()).await;
        let stored = store_task(&one).unwrap();
        assert!(stored.is_flagged);
        assert_eq!(stored.is_template, !stopped);
        assert_eq!(stored.template_id, None);
        let kept = stored.recurrence.map(|r| r.rrule_string);
        assert_eq!(kept.as_deref(), (!stopped).then_some("FREQ=WEEKLY"));
    }
}

/// p1 with c in A, p2 in B; c is under p1, or alone.
fn two_families(c_under: Option<&str>) -> Vec<Task> {
    let row = |id: &str, order: &str, project: &str| Task {
        id: id.into(),
        title: id.into(),
        order: Some(order.into()),
        project_id: Some(project.into()),
        is_anytime: true,
        ..Task::default()
    };
    let child = Task {
        parent_id: c_under.map(Into::into),
        ..row("c", "0|c", "a")
    };
    vec![row("p1", "0|b", "a"), child, row("p2", "0|m", "b")]
}

/// `first` in one window, then `second` in another that hasn't seen it. Every
/// subtask must then be in the project of its parent, where it is shown too.
async fn in_two_windows(c_under: Option<&str>, first: Step, second: Step) -> Vec<Task> {
    let (one, mut app_one, tmp, _rx) = harness();
    let store = one.store.lock().await;
    store.merge_snapshot(two_families(c_under)).unwrap();
    drop(store);
    app_one.data.tasks = two_families(c_under);
    let projects = ["a", "b", "x"].map(|id| Project {
        id: id.into(),
        name: id.into(),
        ..Project::default()
    });
    app_one.data.projects = projects.to_vec();
    let (two, mut app_two) = another_window(&tmp, &app_one);
    app_two.data.projects = projects.to_vec();
    first.run(&one, &mut app_one).await;
    second.run(&two, &mut app_two).await;

    let tasks = one.store.lock().await.load_workspace().unwrap().tasks;
    for task in &tasks {
        let Some(parent) = &task.parent_id else {
            continue;
        };
        let parent = tasks.iter().find(|t| &t.id == parent).unwrap();
        let what = format!("{first:?}, then {second:?}: {}", task.id);
        assert_eq!(task.project_id, parent.project_id, "{what}");
        let shown = app_two.data.tasks.iter().find(|t| t.id == task.id);
        assert_eq!(shown.unwrap().project_id, task.project_id, "{what}");
        assert!(!task.is_in_inbox, "{what}");
    }
    tasks
}

#[derive(Clone, Copy, Debug)]
enum Step {
    /// A drag: under this parent, in the project of it.
    Nest(&'static str, &'static str),
    /// A drag out of its parent, into this project.
    Detach(&'static str),
    Inbox,
    Move(&'static str, &'static str),
}

impl Step {
    async fn run(self, handler: &StoreHandler, app: &mut App) {
        let ctx = app.mutation_context();
        let drag = |parent: Option<&str>, project: &str| TaskReorderPatch {
            order: "0|p".into(),
            project_id: Some(project.into()),
            area_id: None,
            parent: Some(parent.map(Into::into)),
            restore_status: None,
            carried: vec![],
        };
        let outcome = match self {
            Self::Nest(parent, project) => {
                let patch = drag(Some(parent), project);
                handler.handle_reorder_task(&ctx, "c".into(), patch).await
            }
            Self::Detach(project) => {
                let patch = drag(None, project);
                handler.handle_reorder_task(&ctx, "c".into(), patch).await
            }
            Self::Inbox => {
                let to = MoveTarget::Inbox;
                handler.handle_move_task(&ctx, "c".into(), to).await
            }
            Self::Move(id, project) => {
                let to = MoveTarget::Project(project.into(), project.into(), None);
                handler.handle_move_task(&ctx, id.into(), to).await
            }
        };
        assert!(outcome.landed.is_some(), "{self:?}");
        app.apply_outcome(outcome);
    }
}

#[tokio::test]
async fn a_subtask_stays_in_the_project_of_its_parent_whatever_two_windows_do() {
    let project = |tasks: &[Task], id: &str| {
        let task = tasks.iter().find(|t| t.id == id).unwrap();
        (task.parent_id.clone(), task.project_id.clone())
    };
    let is = |parent: Option<&str>, id: &str| (parent.map(String::from), Some(id.to_string()));
    let (nest, detach) = (Step::Nest("p2", "b"), Step::Detach("a"));
    let (old, new) = (Step::Move("p1", "x"), Step::Move("p2", "x"));

    // From one parent to another, while either of them moves.
    for (first, second, at) in [(nest, old, "b"), (old, nest, "b"), (nest, new, "x")] {
        let tasks = in_two_windows(Some("p1"), first, second).await;
        assert_eq!(project(&tasks, "c"), is(Some("p2"), at));
    }
    let tasks = in_two_windows(Some("p1"), new, nest).await;
    assert_eq!(project(&tasks, "c"), is(Some("p2"), "x"));

    // Out of its parent while that moves; to the Inbox too.
    let tasks = in_two_windows(Some("p1"), old, detach).await;
    assert_eq!(project(&tasks, "c").0, None);
    let tasks = in_two_windows(Some("p1"), detach, old).await;
    assert_eq!(project(&tasks, "c").0, None);
    for (first, second) in [(old, Step::Inbox), (Step::Inbox, old)] {
        let tasks = in_two_windows(Some("p1"), first, second).await;
        let c = tasks.iter().find(|t| t.id == "c").unwrap();
        assert!(c.parent_id.is_none());
        assert_ne!(c.is_in_inbox, c.project_id.is_some(), "{c:?}");
    }

    // A task of its own put under a parent that moves, or moved itself.
    for (first, second) in [(nest, new), (new, nest)] {
        let tasks = in_two_windows(None, first, second).await;
        assert_eq!(project(&tasks, "c"), is(Some("p2"), "x"));
    }
    let own = Step::Move("c", "x");
    for (first, second) in [(nest, own), (own, nest)] {
        let tasks = in_two_windows(None, first, second).await;
        assert_eq!(project(&tasks, "c"), is(Some("p2"), "b"));
    }
}
