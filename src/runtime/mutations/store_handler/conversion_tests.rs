//! Tests for task ⇄ project conversion (`add-cli-task-project-conversion`);
//! the logic lives in the `MutationHandler` trait defaults (`handler.rs`).

use super::handler_tests::harness;
use super::*;
use crate::sync::payload::{project_to_api_json, task_to_api_json};

fn stored(h: &StoreHandler) -> crate::core::workspace::WorkspaceData {
    h.store.try_lock().unwrap().load_workspace().unwrap()
}

fn seed(h: &StoreHandler, app: &mut App) {
    let t = |id: &str, parent: Option<&str>, order: &str| Task {
        id: id.to_string(),
        title: id.to_string(),
        parent_id: parent.map(str::to_string),
        order: Some(order.to_string()),
        is_anytime: true,
        ..Task::default()
    };
    let tasks = vec![
        t("offsite", None, "0|h"),
        t("venue", Some("offsite"), "0|i"),
    ];
    h.store
        .try_lock()
        .unwrap()
        .merge_snapshot(tasks.clone())
        .unwrap();
    app.data.tasks = tasks;
}

#[tokio::test]
async fn promote_round_trips_through_store_undo_and_redo() {
    let (h, mut app, _tmp, _rx) = harness();
    seed(&h, &mut app);
    app.apply_outcome(
        h.handle_promote_task(&app.mutation_context(), "offsite".to_string(), None)
            .await,
    );

    let ws = stored(&h);
    let project = ws
        .projects
        .iter()
        .find(|p| p.name == "offsite")
        .expect("project");
    let body = serde_json::to_value(project_to_api_json(project)).unwrap();
    assert_eq!(body["copyAttachmentsFrom"]["type"], "task");
    assert_eq!(body["copyAttachmentsFrom"]["id"], "offsite");
    let venue = ws.tasks.iter().find(|t| t.id == "venue").unwrap();
    assert_eq!(venue.project_id.as_deref(), Some(project.id.as_str()));
    let body = serde_json::to_value(task_to_api_json(venue)).unwrap();
    assert_eq!(body["isTrashed"], false, "sent explicitly");
    assert!(
        body.get("copyAttachmentsFrom").is_none(),
        "only on the created row"
    );
    assert!(
        ws.tasks
            .iter()
            .find(|t| t.id == "offsite")
            .unwrap()
            .is_trashed
    );
    assert_eq!(app.undo.feedback.as_deref(), Some("Converted to project"));

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    let ws = stored(&h);
    assert!(
        !ws.projects.iter().any(|p| p.name == "offsite"),
        "project removed"
    );
    let source = ws.tasks.iter().find(|t| t.id == "offsite").unwrap();
    assert!(!source.is_trashed, "task restored");
    let venue = ws.tasks.iter().find(|t| t.id == "venue").unwrap();
    assert_eq!(venue.parent_id.as_deref(), Some("offsite"));
    assert_eq!(venue.order.as_deref(), Some("0|i"));

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Redo)
        .await;
    assert!(stored(&h).projects.iter().any(|p| p.name == "offsite"));
}

#[tokio::test]
async fn promoting_a_someday_task_keeps_someday_without_a_warning() {
    let (h, mut app, _tmp, _rx) = harness();
    seed(&h, &mut app);
    app.data.tasks[0].is_in_someday_maybe = true;
    h.store
        .try_lock()
        .unwrap()
        .merge_snapshot(app.data.tasks.clone())
        .unwrap();
    app.apply_outcome(
        h.handle_promote_task(&app.mutation_context(), "offsite".to_string(), None)
            .await,
    );
    assert_eq!(app.undo.feedback.as_deref(), Some("Converted to project"));
    let project = stored(&h)
        .projects
        .into_iter()
        .find(|p| p.name == "offsite")
        .expect("project created");
    assert!(project.is_someday_maybe);
    let body = serde_json::to_value(project_to_api_json(&project)).unwrap();
    assert_eq!(body["isSomedayMaybe"], true, "the create carries the flag");
}

#[test]
fn the_copy_hint_is_stored_locally_and_gone_from_the_adopted_server_copy() {
    let created = Project {
        id: "p1".to_string(),
        name: "P".to_string(),
        copy_attachments_from: Some(crate::models::CopyAttachmentsFrom {
            kind: crate::models::CopySource::Task,
            id: "t1".to_string(),
        }),
        ..Project::default()
    };
    let stored = serde_json::to_value(&created).unwrap();
    assert_eq!(
        stored["_copyAttachmentsFrom"]["id"], "t1",
        "survives a restart"
    );
    let server: Project =
        serde_json::from_value(serde_json::json!({"id": "p1", "name": "P", "areaId": null}))
            .unwrap();
    assert!(
        server.copy_attachments_from.is_none(),
        "adopting the create drops it"
    );
}

#[tokio::test]
async fn refusal_writes_nothing_and_says_why() {
    let (h, mut app, _tmp, _rx) = harness();
    seed(&h, &mut app);
    app.apply_outcome(
        h.handle_promote_task(&app.mutation_context(), "ghost".to_string(), None)
            .await,
    );
    assert!(stored(&h).projects.is_empty());
    assert_eq!(app.undo.feedback.as_deref(), Some("Nothing to convert"));
}
