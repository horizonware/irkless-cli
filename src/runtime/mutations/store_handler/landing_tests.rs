//! Two windows on one store: neither writes back its old copy of a row.

use super::handler_tests::{harness, store_task};
use super::*;
use crate::app::{PendingMutation, ReorderDrop};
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
