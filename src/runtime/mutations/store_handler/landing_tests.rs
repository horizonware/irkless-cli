//! Two windows on one store: neither writes back its old copy of a row.

use super::handler_tests::{harness, store_task};
use super::*;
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
async fn a_move_shown_before_it_is_saved_is_saved_over_the_other_windows_change() {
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
