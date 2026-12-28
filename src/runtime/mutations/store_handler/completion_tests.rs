//! Store-backed tests for subtask completion (`cli-subtasks` *Subtask
//! Completion Mirror*, *Parent Completion Choice*): the mirror joins the
//! triggering write's `ChangeSet`, and every outcome is one undo entry.

use std::sync::Arc;

use tempfile::TempDir;
use tokio::sync::{Mutex, mpsc};

use super::StoreHandler;
use crate::app::{App, CalendarTarget, TaskFormField, TaskFormState};
use crate::core::commands::ParentCompletion;
use crate::core::gtd::GtdStatus;
use crate::models::Task;
use crate::runtime::mutations::MutationHandler;

/// Parent `p` with a completed child `done` and open children `a`, `b`.
fn family() -> Vec<Task> {
    let t = |id: &str, parent: Option<&str>, order: &str, completed: bool| Task {
        id: id.to_string(),
        title: id.to_string(),
        parent_id: parent.map(str::to_string),
        order: Some(order.to_string()),
        is_completed: completed,
        completed_at: completed.then(|| "2026-09-01T10:00:00+00:00".to_string()),
        is_anytime: parent.is_none(),
        ..Task::default()
    };
    vec![
        t("p", None, "0|h", false),
        t("done", Some("p"), "0|hi", true),
        t("a", Some("p"), "0|hj", false),
        t("b", Some("p"), "0|hk", false),
    ]
}

fn harness(tasks: Vec<Task>) -> (StoreHandler, App, TempDir) {
    let tmp = TempDir::new().unwrap();
    let store = crate::store::Store::new_at(tmp.path().to_path_buf()).unwrap();
    store.merge_snapshot(tasks.clone()).unwrap();
    let (tx, _rx) = mpsc::channel(16);
    let handler = StoreHandler {
        store: Arc::new(Mutex::new(store)),
        sync_cmd_tx: tx,
        client: None,
    };
    let app = App::new(
        vec![],
        vec![],
        tasks,
        vec![],
        Some(tmp.path().to_path_buf()),
    );
    (handler, app, tmp)
}

fn stored(h: &StoreHandler, id: &str) -> Task {
    let store = h.store.try_lock().unwrap();
    store
        .load_workspace()
        .unwrap()
        .tasks
        .into_iter()
        .find(|t| t.id == id)
        .unwrap()
}

/// The form a single-line capture of `title` on the focused subtask
/// `sibling_of` submits (`n` next-sibling capture).
fn sibling_capture(title: &str, sibling_of: &str) -> TaskFormState {
    TaskFormState {
        active_field: TaskFormField::Title,
        title: title.to_string(),
        title_cursor: 0,
        tag_input: String::new(),
        tag_input_cursor: 0,
        selected_tags: vec![],
        filtered_tags: vec![],
        tag_select_index: 0,
        notes_state: edtui::EditorState::default(),
        notes_handler: edtui::EditorEventHandler::default(),
        defer_until: String::new(),
        defer_cursor: 0,
        due_by: String::new(),
        due_cursor: 0,
        is_flagged: false,
        is_today: false,
        location: None,
        gtd: None,
        calendar_date: chrono::Utc::now().date_naive(),
        show_calendar: false,
        calendar_target: CalendarTarget::Defer,
        show_location_picker: false,
        location_search: String::new(),
        location_filtered: vec![],
        location_selected: 0,
        editing_task_id: None,
        opened: None,
        sibling_of: Some(sibling_of.to_string()),
        completion_independent: None,
        follow_up: None,
        repeat_row: crate::app::repeat::RepeatRow::default(),
    }
}

fn app_task<'a>(app: &'a App, id: &str) -> &'a Task {
    app.data.tasks.iter().find(|t| t.id == id).unwrap()
}

/// Spec "Completing the last open subtask completes the parent … one undo
/// re-opens both".
#[tokio::test]
async fn the_mirror_rides_the_toggle_and_one_undo_reopens_both() {
    let mut tasks = family();
    tasks.retain(|t| t.id != "b");
    let (h, mut app, _tmp) = harness(tasks);

    app.apply_outcome(
        h.handle_toggle_completion(&app.mutation_context(), "a".to_string())
            .await,
    );
    assert!(stored(&h, "a").is_completed && stored(&h, "p").is_completed);
    assert!(
        app_task(&app, "p").is_completed,
        "the app shows the mirrored parent"
    );

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert!(!stored(&h, "a").is_completed && !stored(&h, "p").is_completed);
    assert!(stored(&h, "done").is_completed, "untouched sibling");
}

/// Spec "An incomplete subtask arriving re-opens the parent" — the capture
/// path (`n` next sibling / the task form) goes through the same mirror.
#[tokio::test]
async fn a_subtask_created_under_a_completed_parent_reopens_it() {
    let mut tasks = family();
    tasks.retain(|t| t.id == "p" || t.id == "done");
    tasks[0].is_completed = true;
    let (h, mut app, _tmp) = harness(tasks);

    app.apply_outcome(
        h.handle_create_task(
            &app.mutation_context(),
            crate::runtime::mutations::task_from_form(&app, &sibling_capture("late", "done")),
        )
        .await,
    );
    assert!(!stored(&h, "p").is_completed);
    assert!(app.data.tasks.iter().any(|t| t.title == "late"));

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert!(
        stored(&h, "p").is_completed,
        "one undo removes the task and re-completes"
    );
    assert!(!app.data.tasks.iter().any(|t| t.title == "late"));
}

/// Spec "Move the open subtasks to Trash … one undo restores the subtasks
/// and re-opens the parent".
#[tokio::test]
async fn undo_of_trash_open_restores_the_subtasks_and_reopens_the_parent() {
    let (h, mut app, _tmp) = harness(family());
    let choice = ParentCompletion::TrashOpen {
        batch_id: "batch-1".to_string(),
    };

    app.apply_outcome(
        h.handle_complete_parent(&app.mutation_context(), "p".to_string(), choice)
            .await,
    );
    assert!(stored(&h, "p").is_completed);
    assert!(stored(&h, "a").is_trashed && stored(&h, "b").is_trashed);
    assert!(!stored(&h, "done").is_trashed);

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    for id in ["a", "b"] {
        let t = stored(&h, id);
        assert!(
            !t.is_trashed && t.trashed_batch_id.is_none(),
            "{id} restored"
        );
        assert_eq!(t.parent_id.as_deref(), Some("p"));
    }
    assert!(!stored(&h, "p").is_completed, "parent re-opened");
}

#[tokio::test]
async fn move_open_out_and_complete_all_are_one_undo_each() {
    let (h, mut app, _tmp) = harness(family());
    let moved = ParentCompletion::MoveOpenOut(GtdStatus::Anytime);

    app.apply_outcome(
        h.handle_complete_parent(&app.mutation_context(), "p".to_string(), moved)
            .await,
    );
    assert_eq!(stored(&h, "a").parent_id, None);
    assert_eq!(stored(&h, "done").parent_id.as_deref(), Some("p"));
    assert!(stored(&h, "p").is_completed);
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert_eq!(stored(&h, "a").parent_id.as_deref(), Some("p"));
    assert!(!stored(&h, "p").is_completed);

    app.apply_outcome(
        h.handle_complete_parent(
            &app.mutation_context(),
            "p".to_string(),
            ParentCompletion::CompleteAll,
        )
        .await,
    );
    let parent_time = stored(&h, "p").completed_at;
    assert!(parent_time.is_some());
    assert_eq!(stored(&h, "a").completed_at, parent_time);
    assert_eq!(stored(&h, "b").completed_at, parent_time);
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert!(!stored(&h, "a").is_completed && !stored(&h, "p").is_completed);
    assert!(
        stored(&h, "done").is_completed,
        "its own completion predates the cascade"
    );
}
