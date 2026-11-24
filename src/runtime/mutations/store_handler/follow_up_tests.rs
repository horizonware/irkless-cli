//! Store-backed tests for `cli-task-options`: completion follow-ups ride the
//! completing mutation's `ChangeSet` (one undo entry), un-complete retracts
//! unmodified ones, and undo keeps a follow-up edited since (design D4).

use std::sync::Arc;

use tempfile::TempDir;
use tokio::sync::{Mutex, mpsc};

use super::StoreHandler;
use crate::app::App;
use crate::core::commands::ParentCompletion;
use crate::core::task_options::{CreateTaskAction, FollowUpList, origin_of};
use crate::models::Task;
use crate::runtime::mutations::MutationHandler;

fn chase() -> CreateTaskAction {
    CreateTaskAction {
        gtd: FollowUpList::WaitingFor,
        title: "Chase: {title}".to_string(),
        ..CreateTaskAction::default()
    }
}

fn task(id: &str, parent: Option<&str>, order: &str, action: bool) -> Task {
    let mut t = Task {
        id: id.to_string(),
        title: id.to_string(),
        parent_id: parent.map(str::to_string),
        order: Some(order.to_string()),
        is_anytime: parent.is_none(),
        ..Task::default()
    };
    if action {
        t.set_on_complete_action(Some(&chase()));
        t.options_edited = false;
    }
    t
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

fn live(h: &StoreHandler) -> Vec<Task> {
    h.store.try_lock().unwrap().load_workspace().unwrap().tasks
}

fn stored(h: &StoreHandler, id: &str) -> Task {
    live(h).into_iter().find(|t| t.id == id).unwrap()
}

/// Live follow-ups of `source`, in rank order.
fn follow_ups(h: &StoreHandler, source: &str) -> Vec<Task> {
    let mut rows: Vec<Task> = live(h)
        .into_iter()
        .filter(|t| origin_of(t).is_some_and(|(id, _)| id == source))
        .collect();
    rows.sort_by(|a, b| a.order.cmp(&b.order));
    rows
}

#[tokio::test]
async fn space_creates_one_follow_up_and_one_undo_removes_it() {
    let (h, mut app, _tmp) = harness(vec![task("s", None, "0|h", true)]);

    app.apply_outcome(
        h.handle_toggle_completion(&app.mutation_context(), "s".to_string())
            .await,
    );
    let made = follow_ups(&h, "s");
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].title, "Chase: s");
    assert!(made[0].is_waiting_for);
    assert!(
        app.data.tasks.iter().any(|t| t.id == made[0].id),
        "app shows it"
    );
    assert_eq!(
        app.undo.feedback.as_deref(),
        Some("Created \"Chase: s\" in Waiting For")
    );

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert!(!stored(&h, "s").is_completed);
    assert!(
        follow_ups(&h, "s").is_empty(),
        "undo removes the untouched follow-up"
    );

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Redo)
        .await;
    assert!(stored(&h, "s").is_completed);
    assert_eq!(follow_ups(&h, "s").len(), 1, "redo recreates it");
}

#[tokio::test]
async fn undo_keeps_a_follow_up_edited_since() {
    let (h, mut app, _tmp) = harness(vec![task("s", None, "0|h", true)]);
    app.apply_outcome(
        h.handle_toggle_completion(&app.mutation_context(), "s".to_string())
            .await,
    );
    let id = follow_ups(&h, "s")[0].id.clone();
    // An edit from anywhere else (another view's undo stack, a pull).
    h.store
        .try_lock()
        .unwrap()
        .update_entity::<Task>(&id, |t| t.title = "Call them".into())
        .unwrap();

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert!(!stored(&h, "s").is_completed);
    assert_eq!(stored(&h, &id).title, "Call them", "edited follow-up kept");
    assert_eq!(
        app.undo.feedback.as_deref(),
        Some("Undo: Toggle completion (kept edited follow-up)")
    );

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Redo)
        .await;
    assert_eq!(
        stored(&h, &id).title,
        "Call them",
        "redo does not clobber it"
    );
    assert_eq!(follow_ups(&h, "s").len(), 1);
}

#[tokio::test]
async fn mirror_completed_parent_follows_its_subtask() {
    let (h, mut app, _tmp) = harness(vec![
        task("p", None, "0|h", true),
        task("c", Some("p"), "0|hi", true),
    ]);
    app.apply_outcome(
        h.handle_toggle_completion(&app.mutation_context(), "c".to_string())
            .await,
    );
    assert!(stored(&h, "p").is_completed, "mirror completed the parent");
    let (child, parent) = (follow_ups(&h, "c"), follow_ups(&h, "p"));
    assert_eq!((child.len(), parent.len()), (1, 1));
    assert!(
        child[0].order < parent[0].order,
        "subtask's follow-up first"
    );
    assert_eq!(child[0].parent_id, None, "subtask source → root follow-up");
    assert_eq!(
        app.undo.feedback.as_deref(),
        Some("Created 2 follow-up tasks")
    );

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert!(follow_ups(&h, "c").is_empty() && follow_ups(&h, "p").is_empty());
    assert!(!stored(&h, "p").is_completed && !stored(&h, "c").is_completed);
}

#[tokio::test]
async fn complete_all_fires_once_per_task() {
    let (h, mut app, _tmp) = harness(vec![
        task("p", None, "0|h", true),
        task("a", Some("p"), "0|hi", true),
        task("b", Some("p"), "0|hj", false),
    ]);
    app.apply_outcome(
        h.handle_complete_parent(
            &app.mutation_context(),
            "p".to_string(),
            ParentCompletion::CompleteAll,
        )
        .await,
    );
    for id in ["p", "a"] {
        assert_eq!(follow_ups(&h, id).len(), 1, "{id}");
    }
    assert!(follow_ups(&h, "b").is_empty());
    let mut ranks: Vec<_> = live(&h).into_iter().filter_map(|t| t.order).collect();
    let n = ranks.len();
    ranks.sort();
    ranks.dedup();
    assert_eq!(ranks.len(), n, "no duplicate ranks");
}

#[tokio::test]
async fn completing_twice_or_a_follow_up_creates_nothing_more() {
    let (h, mut app, _tmp) = harness(vec![task("s", None, "0|h", true)]);
    app.apply_outcome(
        h.handle_toggle_completion(&app.mutation_context(), "s".to_string())
            .await,
    );
    let f = follow_ups(&h, "s")[0].id.clone();
    app.apply_outcome(
        h.handle_toggle_completion(&app.mutation_context(), f.clone())
            .await,
    );
    assert!(stored(&h, &f).is_completed);
    assert_eq!(live(&h).len(), 2, "follow-ups never chain");
}

#[tokio::test]
async fn uncomplete_retracts_into_trash_and_undo_restores() {
    let (h, mut app, _tmp) = harness(vec![task("s", None, "0|h", true)]);
    app.apply_outcome(
        h.handle_toggle_completion(&app.mutation_context(), "s".to_string())
            .await,
    );
    let f = follow_ups(&h, "s")[0].id.clone();

    app.apply_outcome(
        h.handle_toggle_completion(&app.mutation_context(), "s".to_string())
            .await,
    );
    let trashed = stored(&h, &f);
    assert!(trashed.is_trashed && trashed.trashed_batch_id.is_some());
    assert_eq!(
        app.undo.feedback.as_deref(),
        Some("Removed follow-up \"Chase: s\"")
    );

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert!(stored(&h, "s").is_completed);
    assert!(
        !stored(&h, &f).is_trashed,
        "one undo re-completes and restores"
    );
}

#[tokio::test]
async fn uncomplete_keeps_a_retitled_follow_up() {
    let (h, mut app, _tmp) = harness(vec![task("s", None, "0|h", true)]);
    app.apply_outcome(
        h.handle_toggle_completion(&app.mutation_context(), "s".to_string())
            .await,
    );
    let f = follow_ups(&h, "s")[0].id.clone();
    app.apply_outcome(
        h.handle_update_notes(&app.mutation_context(), f.clone(), "context".into())
            .await,
    );
    h.store
        .try_lock()
        .unwrap()
        .update_entity::<Task>(&f, |t| t.title = "Mine".into())
        .unwrap();
    app.replace_tasks(live(&h));

    app.apply_outcome(
        h.handle_toggle_completion(&app.mutation_context(), "s".to_string())
            .await,
    );
    assert!(!stored(&h, &f).is_trashed);
    assert_eq!(
        app.undo.feedback.as_deref(),
        Some("Kept edited follow-up \"Mine\"")
    );
}

#[tokio::test]
async fn a_completed_task_arriving_from_the_server_fires_nothing() {
    let (h, _app, _tmp) = harness(vec![task("s", None, "0|h", true)]);
    let mut done = stored(&h, "s");
    done.is_completed = true;
    h.store
        .try_lock()
        .unwrap()
        .merge_snapshot(vec![done])
        .unwrap();
    assert!(follow_ups(&h, "s").is_empty());
}
