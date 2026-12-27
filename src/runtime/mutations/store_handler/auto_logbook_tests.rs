//! Store-backed tests for the auto-logbook sweep (`cli-auto-logbook`): it
//! writes the store and signals a push, records no undo entry, says nothing
//! on the status line, and a failed write changes nothing.

use std::fs;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use tempfile::TempDir;
use tokio::sync::{Mutex, mpsc};

use super::StoreHandler;
use crate::app::{App, PendingMutation};
use crate::core::entity::EntityKind;
use crate::models::{Project, Task};
use crate::runtime::mutations::{MutationHandler, process_next_mutation};
use crate::store::Store;
use crate::sync::SyncCommand;

fn now() -> DateTime<Utc> {
    Utc::now()
}

fn done_ago(id: &str, parent: Option<&str>, days: i64) -> Task {
    Task {
        id: id.to_string(),
        title: id.to_string(),
        parent_id: parent.map(str::to_string),
        is_completed: true,
        completed_at: Some((now() - chrono::Duration::days(days)).to_rfc3339()),
        order: Some(format!("0|h{id}")),
        ..Task::default()
    }
}

fn open(id: &str) -> Task {
    Task {
        id: id.to_string(),
        title: id.to_string(),
        is_in_inbox: true,
        order: Some(format!("0|h{id}")),
        ..Task::default()
    }
}

fn old_project(id: &str) -> Project {
    Project {
        id: id.to_string(),
        name: id.to_string(),
        is_completed: true,
        completed_at: Some((now() - chrono::Duration::days(30)).to_rfc3339()),
        order: Some("0|hz".to_string()),
        ..Project::default()
    }
}

fn harness(
    tasks: Vec<Task>,
    projects: Vec<Project>,
) -> (StoreHandler, App, TempDir, mpsc::Receiver<SyncCommand>) {
    let tmp = TempDir::new().unwrap();
    let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
    store.merge_snapshot(tasks.clone()).unwrap();
    store.merge_snapshot(projects.clone()).unwrap();
    let (tx, rx) = mpsc::channel(16);
    let handler = StoreHandler {
        store: Arc::new(Mutex::new(store)),
        sync_cmd_tx: tx,
        client: None,
    };
    let app = App::new(
        vec![],
        projects,
        tasks,
        vec![],
        Some(tmp.path().to_path_buf()),
    );
    (handler, app, tmp, rx)
}

fn stored_task(h: &StoreHandler, id: &str) -> Task {
    let store = h.store.try_lock().unwrap();
    store
        .load_workspace()
        .unwrap()
        .tasks
        .into_iter()
        .find(|t| t.id == id)
        .unwrap()
}

#[tokio::test]
async fn the_sweep_logs_old_rows_in_the_store_and_records_no_undo() {
    let rows = vec![
        done_ago("old", None, 10),
        done_ago("recent", None, 2),
        open("p"),
        done_ago("waits", Some("p"), 30),
    ];
    let (h, mut app, _tmp, mut rx) = harness(rows, vec![old_project("proj")]);
    let completed_at = stored_task(&h, "old").completed_at;

    let outcome = h
        .handle_auto_logbook(&app.mutation_context(), 7, now())
        .await;
    assert!(outcome.undo.is_none(), "no undo entry");
    assert!(outcome.feedback.is_none(), "nothing on the status line");
    assert!(outcome.landed.as_ref().is_some_and(|l| l.rebuild_sidebar));
    app.apply_outcome(outcome);

    let old = stored_task(&h, "old");
    assert!(old.is_logged);
    assert_eq!(old.completed_at, completed_at, "completedAt kept");
    assert!(!stored_task(&h, "recent").is_logged);
    assert!(
        !stored_task(&h, "waits").is_logged,
        "subtask waits for parent"
    );
    {
        let store = h.store.try_lock().unwrap();
        assert!(StoreHandler::kind_needs_sync(
            &store,
            EntityKind::Tasks,
            "old"
        ));
        let projects = store.load_workspace().unwrap().projects;
        assert!(projects.iter().any(|p| p.id == "proj" && p.is_logged));
    }
    assert!(rx.try_recv().is_ok(), "a push is signalled");
    let vk = app.current_view_key();
    assert!(
        app.undo.history.peek_undo(&vk).is_none(),
        "Ctrl-Z has nothing"
    );
    assert!(app.undo.feedback.is_none());
    assert!(
        app.data.tasks.iter().any(|t| t.id == "old" && t.is_logged),
        "App shows the logged row"
    );
}

#[tokio::test]
async fn dispatch_runs_the_queued_sweep_without_an_undo_entry() {
    let (h, mut app, _tmp, _rx) = harness(vec![done_ago("old", None, 10)], vec![]);
    app.enqueue_mutation(PendingMutation::AutoLogbook(7));

    assert!(process_next_mutation(&mut app, &h).await);

    assert!(stored_task(&h, "old").is_logged);
    let vk = app.current_view_key();
    assert!(app.undo.history.peek_undo(&vk).is_none());
    assert!(!app.has_pending_mutations());
}

#[tokio::test]
async fn nothing_old_enough_lands_nothing() {
    let (h, app, _tmp, mut rx) = harness(vec![done_ago("recent", None, 3)], vec![]);
    let outcome = h
        .handle_auto_logbook(&app.mutation_context(), 7, now())
        .await;
    assert!(outcome.landed.is_none());
    assert!(rx.try_recv().is_err(), "no push for an empty sweep");
}

#[tokio::test]
async fn a_failed_write_changes_nothing_and_stays_off_the_status_line() {
    let (h, mut app, tmp, mut rx) = harness(vec![done_ago("old", None, 10)], vec![]);
    let before = fs::read_to_string(tmp.path().join("tasks.json")).unwrap();
    // `tasks.tmp` as a directory makes the atomic tasks write fail.
    fs::create_dir(tmp.path().join("tasks.tmp")).unwrap();

    let outcome = h
        .handle_auto_logbook(&app.mutation_context(), 7, now())
        .await;
    assert!(outcome.landed.is_none());
    assert!(outcome.feedback.is_none(), "logged, not shown");
    app.apply_outcome(outcome);

    assert_eq!(
        fs::read_to_string(tmp.path().join("tasks.json")).unwrap(),
        before
    );
    assert!(rx.try_recv().is_err());
    assert!(app.undo.feedback.is_none());
}

/// The completion mirror (`settle`) must leave a recently completed parent
/// alone when only its old subtask is logged.
#[tokio::test]
async fn an_old_subtask_goes_and_its_recent_parent_is_untouched() {
    let parent = done_ago("p", None, 1);
    let (h, app, _tmp, _rx) = harness(vec![parent.clone(), done_ago("kid", Some("p"), 30)], vec![]);

    let outcome = h
        .handle_auto_logbook(&app.mutation_context(), 7, now())
        .await;
    assert!(outcome.landed.is_some());

    assert!(stored_task(&h, "kid").is_logged);
    let p = stored_task(&h, "p");
    assert!(
        p.is_completed && !p.is_logged,
        "parent stays completed, unlogged"
    );
    assert_eq!(p.completed_at, parent.completed_at);
    assert_eq!(p.updated_at, parent.updated_at, "parent not in the write");
}

/// Review fix: the sweep is judged on the store, not App's snapshot. Here a
/// pull reopened `t` on another device but App still holds the stale,
/// long-completed copy: `t` must be neither logged nor rewritten.
#[tokio::test]
async fn a_stale_app_copy_never_overwrites_the_stores_row() {
    let (h, app, _tmp, _rx) = harness(vec![open("t"), done_ago("old", None, 10)], vec![]);
    let mut ctx = app.mutation_context();
    for task in &mut ctx.workspace.tasks {
        if task.id == "t" {
            *task = done_ago("t", None, 30);
        }
    }
    let before = stored_task(&h, "t");

    let outcome = h.handle_auto_logbook(&ctx, 7, now()).await;

    let t = stored_task(&h, "t");
    assert!(!t.is_logged && !t.is_completed, "the store's open row wins");
    assert_eq!(t.updated_at, before.updated_at, "not rewritten");
    assert!(stored_task(&h, "old").is_logged, "the rest still sweeps");
    let landed = outcome.landed.expect("old landed");
    assert!(
        landed
            .workspace
            .tasks
            .iter()
            .any(|t| t.id == "t" && !t.is_completed),
        "App is handed the store's row"
    );
}

/// Review fix: a sweep reaching dispatch while a reload, drag or reorder
/// drop is live is dropped and re-armed, never run on a stale cache.
#[tokio::test]
async fn dispatch_drops_and_rearms_the_sweep_while_a_reload_is_pending() {
    let (h, mut app, _tmp, mut rx) = harness(vec![done_ago("old", None, 10)], vec![]);
    app.sync.auto_logbook.enabled = true;
    app.sync.auto_logbook.last_run = Some(std::time::Instant::now());
    app.reorder.server_reload_pending = true;
    app.enqueue_mutation(PendingMutation::AutoLogbook(7));

    assert!(process_next_mutation(&mut app, &h).await);

    assert!(!stored_task(&h, "old").is_logged);
    assert!(rx.try_recv().is_err(), "nothing written, no push");
    assert!(app.sync.auto_logbook.contact_pending, "re-armed");
    assert!(app.sync.auto_logbook.last_run.is_none(), "due again");
    assert!(!app.has_pending_mutations());

    app.reorder.server_reload_pending = false;
    assert!(app.maybe_queue_auto_logbook(std::time::Instant::now(), now()));
}

/// Review fix: an undo entry holding a pre-sweep snapshot would write
/// `isLogged = false` back; the sweep forgets entries touching what it logged.
#[tokio::test]
async fn the_sweep_forgets_undo_entries_for_the_rows_it_logged() {
    let (h, mut app, _tmp, _rx) = harness(vec![done_ago("old", None, 10), open("kept")], vec![]);
    app.enqueue_mutation(PendingMutation::ToggleFlag("old".to_string()));
    assert!(process_next_mutation(&mut app, &h).await);
    app.enqueue_mutation(PendingMutation::ToggleFlag("kept".to_string()));
    assert!(process_next_mutation(&mut app, &h).await);
    let vk = app.current_view_key();
    assert!(app.undo.history.peek_undo(&vk).is_some());

    app.enqueue_mutation(PendingMutation::AutoLogbook(7));
    assert!(process_next_mutation(&mut app, &h).await);

    let top = app
        .undo
        .history
        .peek_undo(&vk)
        .expect("the other entry stays");
    let ids = crate::undo::referenced_ids(top);
    assert!(ids.iter().all(|(_, id)| id != "old"), "{ids:?}");
    assert!(ids.iter().any(|(_, id)| id == "kept"));
    app.undo.history.commit_undo(&vk);
    assert!(
        app.undo.history.peek_undo(&vk).is_none(),
        "the flag on old is gone"
    );
}
