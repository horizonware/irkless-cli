//! Store-handler tests for the trash paths not covered beside `trash.rs`:
//! project trash modes, batch restore and emptying the trash.

use super::handler_tests::{harness, store_task, task_needs_sync};
use super::*;
use crate::api::test_server::serve_once;
use crate::api::token_store::{AuthSession, load_client_auth, save_auth_session_at};
use crate::core::commands::{DeleteProjectMode, LocationTarget, TrashEntity};
use crate::environment::Environment;
use crate::models::{Project, Task};
use crate::runtime::mutations::MutationHandler;
use tempfile::TempDir;

fn task_in(id: &str, project: Option<&str>, parent: Option<&str>) -> Task {
    Task {
        id: id.to_string(),
        title: id.to_string(),
        project_id: project.map(str::to_string),
        parent_id: parent.map(str::to_string),
        ..Default::default()
    }
}

fn project_row(id: &str) -> Project {
    Project {
        id: id.to_string(),
        name: id.to_string(),
        ..Default::default()
    }
}

/// Store + app seeded (synced) with projects `p1`, `p2` and tasks: `a`, and
/// its subtask `a1`, in `p1`; `b` in `p2`; `loose` in no project.
async fn seeded() -> (
    StoreHandler,
    App,
    TempDir,
    mpsc::Receiver<sync::SyncCommand>,
) {
    let (h, _, tmp, rx) = harness();
    let projects = vec![project_row("p1"), project_row("p2")];
    let tasks = vec![
        task_in("a", Some("p1"), None),
        task_in("a1", Some("p1"), Some("a")),
        task_in("b", Some("p2"), None),
        task_in("loose", None, None),
    ];
    {
        let store = h.store.lock().await;
        store.merge_snapshot(projects.clone()).unwrap();
        store.merge_snapshot(tasks.clone()).unwrap();
    }
    let app = App::new(
        vec![],
        projects,
        tasks,
        vec![],
        Some(tmp.path().to_path_buf()),
    );
    (h, app, tmp, rx)
}

async fn stored(h: &StoreHandler) -> crate::core::workspace::WorkspaceData {
    h.store.lock().await.load_workspace().unwrap()
}

fn find_task<'a>(w: &'a crate::core::workspace::WorkspaceData, id: &str) -> Option<&'a Task> {
    w.tasks.iter().find(|t| t.id == id)
}

fn find_project<'a>(w: &'a crate::core::workspace::WorkspaceData, id: &str) -> Option<&'a Project> {
    w.projects.iter().find(|p| p.id == id)
}

async fn needs_sync(h: &StoreHandler, kind: EntityKind, id: &str) -> bool {
    let store = h.store.lock().await;
    StoreHandler::kind_needs_sync(&store, kind, id)
}

#[tokio::test]
async fn trash_project_cascade_trashes_project_and_subtree_in_one_batch() {
    let (h, mut app, _tmp, mut rx) = seeded().await;

    app.apply_outcome(
        h.handle_trash_project(
            &app.mutation_context(),
            "p1".to_string(),
            DeleteProjectMode::Cascade,
        )
        .await,
    );

    let w = stored(&h).await;
    let p = find_project(&w, "p1").unwrap();
    let a = find_task(&w, "a").unwrap();
    let a1 = find_task(&w, "a1").unwrap();
    assert!(p.is_trashed && a.is_trashed && a1.is_trashed);
    let batch = p.trashed_batch_id.clone().expect("batch id on the project");
    assert_eq!(a.trashed_batch_id.as_ref(), Some(&batch));
    assert_eq!(a1.trashed_batch_id.as_ref(), Some(&batch));
    assert!(p.trashed_at.is_some() && a.trashed_at.is_some());
    // Rows outside the project are untouched.
    for id in ["b", "loose"] {
        let t = find_task(&w, id).unwrap();
        assert!(!t.is_trashed && t.trashed_batch_id.is_none(), "{id}");
        assert!(!needs_sync(&h, EntityKind::Tasks, id).await, "{id}");
    }
    assert!(!find_project(&w, "p2").unwrap().is_trashed);
    // Everything trashed is queued for sync.
    assert!(needs_sync(&h, EntityKind::Projects, "p1").await);
    assert!(needs_sync(&h, EntityKind::Tasks, "a").await);
    assert!(needs_sync(&h, EntityKind::Tasks, "a1").await);
    assert!(matches!(
        rx.try_recv(),
        Ok(sync::SyncCommand::EntityChanged)
    ));
    assert_eq!(
        app.undo.feedback.as_deref(),
        Some("Moved 1 project and 2 tasks to Trash")
    );
    assert_eq!(app.data.trashed_projects.len(), 1);
    assert_eq!(app.data.trashed_tasks.len(), 2);

    // One undo step brings the whole batch back.
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert_eq!(
        app.undo.feedback.as_deref(),
        Some("Undo: Move project to Trash")
    );
    let w = stored(&h).await;
    assert!(!find_project(&w, "p1").unwrap().is_trashed);
    assert!(!find_task(&w, "a").unwrap().is_trashed);
    assert!(!find_task(&w, "a1").unwrap().is_trashed);
    assert!(find_task(&w, "a").unwrap().trashed_batch_id.is_none());
}

#[tokio::test]
async fn trash_project_move_tasks_relocates_them_and_trashes_only_the_project() {
    let (h, mut app, _tmp, _rx) = seeded().await;

    app.apply_outcome(
        h.handle_trash_project(
            &app.mutation_context(),
            "p1".to_string(),
            DeleteProjectMode::MoveTasksThenDelete(LocationTarget::Project("p2".to_string())),
        )
        .await,
    );

    let w = stored(&h).await;
    let p = find_project(&w, "p1").unwrap();
    assert!(p.is_trashed && p.trashed_batch_id.is_some());
    for id in ["a", "a1"] {
        let t = find_task(&w, id).unwrap();
        assert!(!t.is_trashed && t.trashed_batch_id.is_none(), "{id}");
        assert_eq!(t.project_id.as_deref(), Some("p2"), "{id} moved");
        assert!(needs_sync(&h, EntityKind::Tasks, id).await, "{id}");
    }
    assert!(!needs_sync(&h, EntityKind::Tasks, "b").await);
    assert_eq!(
        app.undo.feedback.as_deref(),
        Some("Moved 1 project to Trash"),
        "no task count when the tasks were moved, not trashed"
    );
    assert!(app.data.trashed_tasks.is_empty());

    // Undo restores both the project and the tasks' old container.
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    let w = stored(&h).await;
    assert!(!find_project(&w, "p1").unwrap().is_trashed);
    assert_eq!(
        find_task(&w, "a").unwrap().project_id.as_deref(),
        Some("p1")
    );
}

#[tokio::test]
async fn trash_project_move_tasks_to_inbox_detaches_them_from_the_project() {
    let (h, mut app, _tmp, _rx) = seeded().await;

    app.apply_outcome(
        h.handle_trash_project(
            &app.mutation_context(),
            "p1".to_string(),
            DeleteProjectMode::MoveTasksThenDelete(LocationTarget::Inbox),
        )
        .await,
    );

    let w = stored(&h).await;
    assert!(find_project(&w, "p1").unwrap().is_trashed);
    let a = find_task(&w, "a").unwrap();
    assert!(!a.is_trashed && a.project_id.is_none() && a.is_in_inbox);
}

#[tokio::test]
async fn trash_project_unknown_or_already_trashed_is_a_silent_no_op() {
    let (h, mut app, _tmp, mut rx) = seeded().await;

    app.apply_outcome(
        h.handle_trash_project(
            &app.mutation_context(),
            "nope".to_string(),
            DeleteProjectMode::Cascade,
        )
        .await,
    );
    assert!(app.undo.feedback.is_none());
    assert!(rx.try_recv().is_err(), "no sync signal");
    assert!(!needs_sync(&h, EntityKind::Projects, "p2").await);

    app.apply_outcome(
        h.handle_trash_project(
            &app.mutation_context(),
            "p1".to_string(),
            DeleteProjectMode::Cascade,
        )
        .await,
    );
    let first_batch = find_project(&stored(&h).await, "p1")
        .unwrap()
        .trashed_batch_id
        .clone();
    app.undo.feedback = None;
    let _ = rx.try_recv();

    app.apply_outcome(
        h.handle_trash_project(
            &app.mutation_context(),
            "p1".to_string(),
            DeleteProjectMode::Cascade,
        )
        .await,
    );
    assert!(app.undo.feedback.is_none(), "second trash does nothing");
    assert!(rx.try_recv().is_err());
    assert_eq!(
        find_project(&stored(&h).await, "p1")
            .unwrap()
            .trashed_batch_id,
        first_batch,
        "batch id not re-stamped"
    );
}

#[tokio::test]
async fn restore_batch_restores_only_that_batch() {
    let (h, mut app, _tmp, _rx) = seeded().await;
    app.apply_outcome(
        h.handle_trash_project(
            &app.mutation_context(),
            "p1".to_string(),
            DeleteProjectMode::Cascade,
        )
        .await,
    );
    app.apply_outcome(
        h.handle_trash_task(&app.mutation_context(), "loose".to_string())
            .await,
    );
    let batch = find_project(&stored(&h).await, "p1")
        .unwrap()
        .trashed_batch_id
        .clone()
        .unwrap();

    app.apply_outcome(h.handle_restore_batch(&app.mutation_context(), batch).await);

    let w = stored(&h).await;
    for id in ["a", "a1"] {
        let t = find_task(&w, id).unwrap();
        assert!(!t.is_trashed && t.trashed_batch_id.is_none() && t.trashed_at.is_none());
    }
    let p = find_project(&w, "p1").unwrap();
    assert!(!p.is_trashed && p.trashed_batch_id.is_none());
    assert!(
        find_task(&w, "loose").unwrap().is_trashed,
        "the other batch stays in Trash"
    );
    assert_eq!(app.undo.feedback.as_deref(), Some("Restored 3 items"));
    assert!(needs_sync(&h, EntityKind::Projects, "p1").await);
    assert!(needs_sync(&h, EntityKind::Tasks, "a1").await);
    assert_eq!(app.data.trashed_tasks.len(), 1);

    // The restore is a single undo step (re-trashes the batch).
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    let w = stored(&h).await;
    assert!(find_project(&w, "p1").unwrap().is_trashed);
    assert!(find_task(&w, "a").unwrap().is_trashed);
}

#[tokio::test]
async fn restore_batch_with_unknown_id_changes_nothing() {
    let (h, mut app, _tmp, mut rx) = seeded().await;
    app.apply_outcome(
        h.handle_trash_task(&app.mutation_context(), "loose".to_string())
            .await,
    );
    let _ = rx.try_recv();
    app.undo.feedback = None;

    app.apply_outcome(
        h.handle_restore_batch(&app.mutation_context(), "no-such-batch".to_string())
            .await,
    );

    assert!(find_task(&stored(&h).await, "loose").unwrap().is_trashed);
    assert!(app.undo.feedback.is_none());
    assert!(rx.try_recv().is_err(), "no sync signal");
}

#[tokio::test]
async fn permanent_delete_project_tombstones_project_and_tasks_and_forgets_history() {
    let (h, mut app, _tmp, _rx) = seeded().await;
    app.apply_outcome(
        h.handle_trash_project(
            &app.mutation_context(),
            "p1".to_string(),
            DeleteProjectMode::Cascade,
        )
        .await,
    );

    app.apply_outcome(
        h.handle_permanent_delete(
            &app.mutation_context(),
            TrashEntity::Project("p1".to_string()),
        )
        .await,
    );

    let w = stored(&h).await;
    assert!(find_project(&w, "p1").is_none(), "project tombstoned");
    assert!(find_task(&w, "a").is_none() && find_task(&w, "a1").is_none());
    assert!(
        needs_sync(&h, EntityKind::Projects, "p1").await,
        "DELETE queued"
    );
    assert!(needs_sync(&h, EntityKind::Tasks, "a").await);
    assert!(needs_sync(&h, EntityKind::Tasks, "a1").await);
    // Unrelated rows survive and stay clean.
    assert!(find_project(&w, "p2").is_some());
    assert!(find_task(&w, "b").is_some() && find_task(&w, "loose").is_some());
    assert!(!needs_sync(&h, EntityKind::Tasks, "b").await);
    assert!(app.data.trashed_projects.is_empty() && app.data.trashed_tasks.is_empty());
    assert_eq!(app.undo.feedback.as_deref(), Some("Deleted permanently"));

    // The earlier "Move project to Trash" entry was forgotten, and no entry
    // was recorded for the delete: undo cannot resurrect anything.
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert_eq!(app.undo.feedback.as_deref(), Some("Nothing to undo"));
    let w = stored(&h).await;
    assert!(find_project(&w, "p1").is_none() && find_task(&w, "a").is_none());
}

#[tokio::test]
async fn permanent_delete_of_a_missing_task_is_a_no_op() {
    let (h, mut app, _tmp, mut rx) = seeded().await;

    app.apply_outcome(
        h.handle_permanent_delete(
            &app.mutation_context(),
            TrashEntity::Task("ghost".to_string()),
        )
        .await,
    );
    app.apply_outcome(
        h.handle_permanent_delete(
            &app.mutation_context(),
            TrashEntity::Project("ghost".to_string()),
        )
        .await,
    );

    let said = app.undo.feedback.as_deref();
    assert_eq!(said, Some("It is no longer in the Trash"));
    assert!(rx.try_recv().is_err());
    assert_eq!(stored(&h).await.tasks.len(), 4);
    assert_eq!(stored(&h).await.projects.len(), 2);
}

#[tokio::test]
async fn permanent_delete_spares_what_another_window_restored() {
    let (h, mut app, _tmp, _rx) = seeded().await;
    let trashed = h
        .handle_trash_project(
            &app.mutation_context(),
            "p1".to_string(),
            DeleteProjectMode::Cascade,
        )
        .await;
    app.apply_outcome(trashed);
    let stale = app.mutation_context();
    let restored = h
        .handle_restore(&stale, vec![TrashEntity::Project("p1".to_string())])
        .await;
    assert!(!restored.is_failure());

    let target = TrashEntity::Project("p1".to_string());
    app.apply_outcome(h.handle_permanent_delete(&stale, target).await);

    let w = stored(&h).await;
    assert!(!find_project(&w, "p1").unwrap().is_trashed);
    assert!(find_task(&w, "a").is_some());
}

/// A logged-in `Client` pointed at `base_url` (token from a temp dir).
fn authed_client(base_url: String, token_dir: &TempDir) -> crate::api::Client {
    let client = crate::api::Client::new(base_url).with_token_dir(token_dir.path().to_path_buf());
    let session = AuthSession {
        email: "me@example.com".to_string(),
        access_token: "acc".to_string(),
        id_token: Some("id".to_string()),
        refresh_token: None,
        expires_at: chrono::Utc::now().timestamp() + 3600,
    };
    save_auth_session_at(token_dir.path(), &Environment::Qa, &session).unwrap();
    assert!(load_client_auth(&client, &Environment::Qa).unwrap());
    client
}

#[tokio::test]
async fn empty_trash_online_drops_trashed_rows_locally_without_queueing_deletes() {
    let (mut h, mut app, _tmp, mut rx) = seeded().await;
    // Trash a project (+ subtree) and a loose task; keep `b`, `p2` live.
    app.apply_outcome(
        h.handle_trash_project(
            &app.mutation_context(),
            "p1".to_string(),
            DeleteProjectMode::Cascade,
        )
        .await,
    );
    app.apply_outcome(
        h.handle_trash_task(&app.mutation_context(), "loose".to_string())
            .await,
    );
    while rx.try_recv().is_ok() {}
    let token_dir = TempDir::new().unwrap();
    let url = serve_once("200 OK", r#"{"success":true,"tasks":3,"projects":1}"#)
        .await
        .0;
    h.client = Some(authed_client(url, &token_dir).into());

    app.apply_outcome(h.handle_empty_trash(&app.mutation_context()).await);

    let w = stored(&h).await;
    assert!(find_project(&w, "p1").is_none(), "trashed project removed");
    for id in ["a", "a1", "loose"] {
        assert!(find_task(&w, id).is_none(), "{id} removed");
        // Removed outright: no tombstone, so no per-row DELETE later.
        assert!(!needs_sync(&h, EntityKind::Tasks, id).await, "{id}");
    }
    assert!(!needs_sync(&h, EntityKind::Projects, "p1").await);
    // Live rows are untouched and not dirtied.
    assert!(find_project(&w, "p2").is_some() && find_task(&w, "b").is_some());
    assert!(!needs_sync(&h, EntityKind::Tasks, "b").await);
    assert!(!needs_sync(&h, EntityKind::Projects, "p2").await);
    assert_eq!(w.tasks.len(), 1);
    assert_eq!(w.projects.len(), 1);
    assert!(app.data.trashed_tasks.is_empty() && app.data.trashed_projects.is_empty());
    assert_eq!(app.data.tasks.len(), 1);
    assert_eq!(
        app.undo.feedback.as_deref(),
        Some("Trash emptied (4 items)")
    );

    // Older trash entries were forgotten: undo can't PUT a removed row back.
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert_eq!(app.undo.feedback.as_deref(), Some("Nothing to undo"));
    assert!(find_task(&stored(&h).await, "loose").is_none());
}

/// Another window moved more there, and this one doesn't show it yet.
#[tokio::test]
async fn emptying_the_trash_forgets_the_changes_to_all_that_went() {
    let (mut h, mut app, _tmp, _rx) = seeded().await;
    let ctx = app.mutation_context();
    app.apply_outcome(h.handle_toggle_flag(&ctx, "b".into()).await);
    {
        let store = h.store.lock().await;
        let trash = |task: &mut Task| task.is_trashed = true;
        store.update_entity::<Task>("b", trash).unwrap().unwrap();
    }
    let token_dir = TempDir::new().unwrap();
    let url = serve_once("200 OK", r#"{"success":true,"tasks":1,"projects":0}"#)
        .await
        .0;
    h.client = Some(authed_client(url, &token_dir).into());
    app.apply_outcome(h.handle_empty_trash(&app.mutation_context()).await);

    assert!(find_task(&stored(&h).await, "b").is_none());
    let undo = crate::undo::Direction::Undo;
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, undo).await;
    assert_eq!(app.undo.feedback.as_deref(), Some("Nothing to undo"));
    assert!(find_task(&stored(&h).await, "b").is_none(), "not back");
    assert!(find_task(&stored(&h).await, "a").is_some());
}

#[tokio::test]
async fn empty_trash_server_failure_keeps_everything_and_reports_it() {
    let (mut h, mut app, _tmp, _rx) = seeded().await;
    app.apply_outcome(
        h.handle_trash_task(&app.mutation_context(), "loose".to_string())
            .await,
    );
    let token_dir = TempDir::new().unwrap();
    let url = serve_once("500 Internal Server Error", r#"{"error":"boom"}"#)
        .await
        .0;
    h.client = Some(authed_client(url, &token_dir).into());

    app.apply_outcome(h.handle_empty_trash(&app.mutation_context()).await);

    assert!(
        find_task(&stored(&h).await, "loose").unwrap().is_trashed,
        "nothing removed locally when the server refuses"
    );
    assert_eq!(app.data.trashed_tasks.len(), 1);
    assert!(
        app.undo
            .feedback
            .as_deref()
            .is_some_and(|m| m.starts_with("Couldn't empty Trash")),
        "{:?}",
        app.undo.feedback
    );
    // The earlier trash is still undoable.
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert!(!find_task(&stored(&h).await, "loose").unwrap().is_trashed);
}

#[tokio::test]
async fn delete_header_with_an_unknown_id_is_a_silent_no_op() {
    let (h, mut app, _tmp, mut rx) = harness();

    app.apply_outcome(
        h.handle_delete_header(&app.mutation_context(), "ghost".to_string())
            .await,
    );

    assert!(app.undo.feedback.is_none());
    assert!(rx.try_recv().is_err(), "no sync signal");
    assert!(store_task(&h).is_some());
    assert!(!task_needs_sync(&h));
}

/// A failed local write must not be followed by the success text: the
/// status line keeps saying the change didn't save.
#[tokio::test]
async fn trash_whose_write_fails_keeps_the_failure_notice() {
    let (h, mut app, tmp, _rx) = seeded().await;
    let tasks_file = tmp.path().join("tasks.json");
    std::fs::remove_file(&tasks_file).unwrap();
    std::fs::create_dir(&tasks_file).unwrap();

    app.apply_outcome(
        h.handle_trash_task(&app.mutation_context(), "loose".to_string())
            .await,
    );

    assert_eq!(app.undo.feedback.as_deref(), Some(SAVE_FAILED));
    assert!(app.data.trashed_tasks.is_empty(), "nothing applied");
}

/// `a`'s project is in the Trash without it, as after a restore of the task.
async fn live_task_in_a_trashed_project(h: &StoreHandler, app: &mut App) {
    let store = h.store.lock().await;
    let trash = |project: &mut Project| project.is_trashed = true;
    store
        .update_entity::<Project>("p1", trash)
        .unwrap()
        .unwrap();
    let someday = |task: &mut Task| task.is_in_someday_maybe = true;
    store.update_entity::<Task>("a", someday).unwrap().unwrap();
    store.mark_synced::<Task>("a").unwrap();
    let workspace = store.load_workspace().unwrap();
    drop(store);
    app.replace_projects(workspace.projects);
    app.replace_tasks(workspace.tasks);
    app.rebuild_sidebar();
}

#[tokio::test]
async fn permanent_delete_of_a_project_keeps_and_pushes_its_live_tasks() {
    let (h, mut app, _tmp, _rx) = seeded().await;
    live_task_in_a_trashed_project(&h, &mut app).await;
    let ctx = app.mutation_context();
    let target = TrashEntity::Project("p1".to_string());
    app.apply_outcome(h.handle_permanent_delete(&ctx, target).await);

    let w = stored(&h).await;
    assert!(find_project(&w, "p1").is_none());
    let kept = find_task(&w, "a").unwrap();
    assert!(kept.project_id.is_none() && kept.is_in_someday_maybe);
    assert_eq!(find_task(&w, "a1").unwrap().parent_id.as_deref(), Some("a"));
    assert!(needs_sync(&h, EntityKind::Projects, "p1").await);
    assert!(needs_sync(&h, EntityKind::Tasks, "a").await);
    assert!(app.data.tasks.iter().any(|t| t.id == "a"));
}

/// Trashed on its own before its project was: it stays in the Trash. No undo
/// puts it, or a live task, back into the project.
#[tokio::test]
async fn a_task_trashed_before_its_project_outlives_it() {
    let (h, mut app, _tmp, _rx) = seeded().await;
    let ctx = app.mutation_context();
    app.apply_outcome(h.handle_trash_task(&ctx, "a1".to_string()).await);
    let mode = DeleteProjectMode::Cascade;
    let ctx = app.mutation_context();
    app.apply_outcome(h.handle_trash_project(&ctx, "p1".to_string(), mode).await);
    let target = TrashEntity::Project("p1".to_string());
    let ctx = app.mutation_context();
    app.apply_outcome(h.handle_permanent_delete(&ctx, target).await);

    let w = stored(&h).await;
    assert!(find_project(&w, "p1").is_none() && find_task(&w, "a").is_none());
    let kept = find_task(&w, "a1").unwrap();
    assert!(kept.is_trashed && kept.project_id.is_none() && kept.parent_id.is_none());
    assert!(app.data.trashed_tasks.iter().any(|t| t.id == "a1"));

    let undo = crate::undo::Direction::Undo;
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, undo).await;
    let w = stored(&h).await;
    assert!(find_task(&w, "a1").unwrap().project_id.is_none());
    assert_eq!(app.undo.feedback.as_deref(), Some("Nothing to undo"));
}

/// The server takes the task out of the project; the next pull brings that.
#[tokio::test]
async fn emptying_the_trash_keeps_a_live_task_of_a_trashed_project() {
    let (mut h, mut app, _tmp, _rx) = seeded().await;
    live_task_in_a_trashed_project(&h, &mut app).await;
    let token_dir = TempDir::new().unwrap();
    let url = serve_once("200 OK", r#"{"success":true,"tasks":0,"projects":1}"#)
        .await
        .0;
    h.client = Some(authed_client(url, &token_dir).into());
    app.apply_outcome(h.handle_empty_trash(&app.mutation_context()).await);
    let w = stored(&h).await;
    assert!(find_project(&w, "p1").is_none() && find_task(&w, "a").is_some());
    assert!(!needs_sync(&h, EntityKind::Tasks, "a").await);

    let pulled = Task {
        is_in_someday_maybe: true,
        ..task_in("a", None, None)
    };
    let store = h.store.lock().await;
    store.merge_delta(vec![pulled]).unwrap();
    app.replace_tasks(store.load_workspace().unwrap().tasks);
    drop(store);
    app.goto_gtd_view(&app::SidebarItem::SomedayMaybe);
    let shown = app.get_grouped_tasks();
    let is_a = |item: &app::DisplayItem| matches!(item, app::DisplayItem::Task(t) if t.id == "a");
    assert!(shown.iter().any(is_a), "{shown:?}");
}
