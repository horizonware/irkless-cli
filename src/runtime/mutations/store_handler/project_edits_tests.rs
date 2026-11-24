//! Tests for project edit / area edit (`add-cli-project-area-edit`); the
//! logic lives in the `MutationHandler` trait defaults (`handler.rs`).

use super::handler_tests::harness;
use super::*;
use crate::core::commands::{
    AreaEditPatch, ProjectCompletion, ProjectEditPatch, project_date_part,
};
use crate::sync::payload::{area_to_api_json, project_to_api_json};

fn stored(h: &StoreHandler) -> crate::core::workspace::WorkspaceData {
    h.store.try_lock().unwrap().load_workspace().unwrap()
}

fn seed(h: &StoreHandler, app: &mut App) {
    let project: Project = serde_json::from_value(serde_json::json!({
        "id": "p1", "name": "Website", "areaId": "a1", "order": "0|hz",
        "notes": "Web notes", "dueDate": "2026-11-07T00:00:00+00:00",
        "reviewInterval": 14
    }))
    .unwrap();
    let area = Area {
        id: "a1".to_string(),
        name: "Wrok".to_string(),
        cue_color: Some("#0F766E".to_string()),
        ..Default::default()
    };
    let store = h.store.try_lock().unwrap();
    store.merge_snapshot(vec![project.clone()]).unwrap();
    store.merge_snapshot(vec![area.clone()]).unwrap();
    app.data.projects = vec![project];
    app.data.areas = vec![area];
}

fn patch(project: &Project) -> ProjectEditPatch {
    ProjectEditPatch {
        name: project.name.clone(),
        notes: project.notes.clone(),
        is_flagged: project.is_flagged,
        is_someday_maybe: project.is_someday_maybe,
        start_date: project_date_part(project.start_date.as_deref()),
        due_date: project_date_part(project.due_date.as_deref()),
        review_interval: project.review_interval.unwrap_or(14),
        area_id: project.area_id.clone(),
    }
}

#[tokio::test]
async fn edit_is_stored_with_its_mask_and_pushes_only_edited_fields() {
    let (h, mut app, _tmp, _rx) = harness();
    seed(&h, &mut app);
    let mut p = patch(&app.data.projects[0]);
    p.is_flagged = true;
    p.due_date = None;
    app.apply_outcome(
        h.handle_edit_project(&app.mutation_context(), "p1".to_string(), p)
            .await,
    );

    let project = stored(&h)
        .projects
        .into_iter()
        .find(|p| p.id == "p1")
        .unwrap();
    assert!(project.is_flagged && project.due_date.is_none());
    assert_eq!(project.notes.as_deref(), Some("Web notes"));
    let body = serde_json::to_value(project_to_api_json(&project)).unwrap();
    assert_eq!(body["isFlagged"], true);
    assert!(body.get("dueDate").is_some_and(serde_json::Value::is_null));
    assert!(body.get("notes").is_none(), "unedited notes stay unsent");
    assert!(app.data.projects[0].is_flagged, "App reflects the edit");
}

#[tokio::test]
async fn undo_restores_the_edit_and_marks_it_for_push() {
    let (h, mut app, _tmp, _rx) = harness();
    seed(&h, &mut app);
    let mut p = patch(&app.data.projects[0]);
    p.due_date = None;
    p.name = "Site".to_string();
    app.apply_outcome(
        h.handle_edit_project(&app.mutation_context(), "p1".to_string(), p)
            .await,
    );
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;

    let project = stored(&h)
        .projects
        .into_iter()
        .find(|p| p.id == "p1")
        .unwrap();
    assert_eq!(project.name, "Website");
    assert_eq!(
        project_date_part(project.due_date.as_deref()).as_deref(),
        Some("2026-11-07")
    );
    assert!(project.edits.due, "the restored date is pushed back");
}

#[tokio::test]
async fn someday_is_one_undo_entry_that_restores_flag_and_start() {
    let (h, mut app, _tmp, _rx) = harness();
    seed(&h, &mut app);
    let mut p = patch(&app.data.projects[0]);
    p.start_date = Some("2026-11-01".to_string());
    app.apply_outcome(
        h.handle_edit_project(&app.mutation_context(), "p1".to_string(), p)
            .await,
    );
    let mut p = patch(&app.data.projects[0]);
    p.is_someday_maybe = true;
    app.apply_outcome(
        h.handle_edit_project(&app.mutation_context(), "p1".to_string(), p)
            .await,
    );

    let on = stored(&h)
        .projects
        .into_iter()
        .find(|p| p.id == "p1")
        .unwrap();
    assert!(on.is_someday_maybe && on.start_date.is_none());
    let body = serde_json::to_value(project_to_api_json(&on)).unwrap();
    assert_eq!(body["isSomedayMaybe"], true);
    assert!(body["startDate"].is_null());

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    let back = stored(&h)
        .projects
        .into_iter()
        .find(|p| p.id == "p1")
        .unwrap();
    assert!(!back.is_someday_maybe);
    assert_eq!(
        project_date_part(back.start_date.as_deref()).as_deref(),
        Some("2026-11-01")
    );
    assert!(back.edits.someday && back.edits.start, "undo is pushed");
}

#[tokio::test]
async fn area_edit_saves_name_and_notes_keeps_cue_and_clear_sends_empty() {
    let (h, mut app, _tmp, _rx) = harness();
    seed(&h, &mut app);
    let edit = |name: &str, notes: &str| AreaEditPatch {
        name: name.to_string(),
        notes: Some(notes.to_string()),
    };
    app.apply_outcome(
        h.handle_edit_area(
            &app.mutation_context(),
            "a1".to_string(),
            edit("Work", "# Goals\nship"),
        )
        .await,
    );
    let area = stored(&h).areas.into_iter().find(|a| a.id == "a1").unwrap();
    assert_eq!(area.name, "Work");
    assert_eq!(area.notes.as_deref(), Some("# Goals\nship"));
    assert_eq!(area.cue_color.as_deref(), Some("#0F766E"));

    // Clearing the notes persists and sends "": the server's area update
    // ignores a null `notes`, so null would never clear.
    app.apply_outcome(
        h.handle_edit_area(&app.mutation_context(), "a1".to_string(), edit("Work", ""))
            .await,
    );
    let cleared = stored(&h).areas.into_iter().find(|a| a.id == "a1").unwrap();
    assert_eq!(cleared.notes.as_deref(), Some(""));
    let body = serde_json::to_value(area_to_api_json(&cleared)).unwrap();
    assert_eq!(body.get("notes"), Some(&serde_json::json!("")));

    // One save = one undo entry: undo restores the notes, not the old name too.
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    let back = stored(&h).areas.into_iter().find(|a| a.id == "a1").unwrap();
    assert_eq!(back.notes.as_deref(), Some("# Goals\nship"));
    assert_eq!(back.name, "Work");
}

fn seed_open_tasks(h: &StoreHandler, app: &mut App) {
    let tasks: Vec<Task> = ["venue", "invites"]
        .iter()
        .map(|id| Task {
            id: (*id).to_string(),
            title: (*id).to_string(),
            project_id: Some("p1".to_string()),
            ..Task::default()
        })
        .collect();
    h.store
        .try_lock()
        .unwrap()
        .merge_snapshot(tasks.clone())
        .unwrap();
    app.data.tasks = tasks;
}

#[tokio::test]
async fn complete_all_is_one_undo_entry_with_the_project() {
    let (h, mut app, _tmp, _rx) = harness();
    seed(&h, &mut app);
    seed_open_tasks(&h, &mut app);
    app.apply_outcome(
        h.handle_complete_project(
            &app.mutation_context(),
            "p1".to_string(),
            Some(ProjectCompletion::CompleteAll),
        )
        .await,
    );

    let ws = stored(&h);
    let project = ws.projects.iter().find(|p| p.id == "p1").unwrap();
    assert!(project.is_completed && project.edits.completion);
    let body = serde_json::to_value(project_to_api_json(project)).unwrap();
    assert_eq!(body["isCompleted"], true);
    assert!(
        ws.tasks
            .iter()
            .filter(|t| t.project_id.as_deref() == Some("p1"))
            .all(|t| t.is_completed)
    );

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    let ws = stored(&h);
    let project = ws.projects.iter().find(|p| p.id == "p1").unwrap();
    assert!(!project.is_completed, "one undo reopens the project");
    assert!(project.edits.completion, "and pushes the reopen");
    assert!(
        ws.tasks
            .iter()
            .filter(|t| t.project_id.as_deref() == Some("p1"))
            .all(|t| !t.is_completed)
    );
}

#[tokio::test]
async fn sweep_logs_the_completed_project_and_reopen_unlogs_it() {
    let (h, mut app, _tmp, _rx) = harness();
    seed(&h, &mut app);
    app.apply_outcome(
        h.handle_complete_project(&app.mutation_context(), "p1".to_string(), None)
            .await,
    );
    app.apply_outcome(h.handle_cleanup_logbook(&app.mutation_context()).await);
    let logged = stored(&h)
        .projects
        .into_iter()
        .find(|p| p.id == "p1")
        .unwrap();
    assert!(logged.is_logged && logged.completed_at.is_some());

    app.apply_outcome(
        h.handle_reopen_project(&app.mutation_context(), "p1".to_string())
            .await,
    );
    let open = stored(&h)
        .projects
        .into_iter()
        .find(|p| p.id == "p1")
        .unwrap();
    assert!(!open.is_logged && !open.is_completed && open.completed_at.is_none());
}
