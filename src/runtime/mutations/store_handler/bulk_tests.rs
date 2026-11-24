//! Tests for bulk actions on the marked tasks (`add-cli-multi-select`); the
//! logic lives in the `MutationHandler` trait defaults (`handler.rs`).

use super::handler_tests::harness;
use super::*;
use crate::core::commands::BulkAction;

fn stored(h: &StoreHandler) -> crate::core::workspace::WorkspaceData {
    h.store.try_lock().unwrap().load_workspace().unwrap()
}

#[tokio::test]
async fn a_bulk_move_is_one_undo_entry() {
    let (h, mut app, _tmp, _rx) = harness();
    let tasks: Vec<Task> = ["a", "b", "c"]
        .iter()
        .enumerate()
        .map(|(i, id)| Task {
            id: (*id).to_string(),
            title: (*id).to_string(),
            order: Some(format!("0|{}", ["h", "i", "j"][i])),
            ..Task::default()
        })
        .collect();
    let project: Project =
        serde_json::from_value(serde_json::json!({"id": "work", "name": "Work", "areaId": null}))
            .unwrap();
    {
        let store = h.store.try_lock().unwrap();
        store.merge_snapshot(tasks.clone()).unwrap();
        store.merge_snapshot(vec![project.clone()]).unwrap();
    }
    app.data.tasks = tasks;
    app.data.projects = vec![project];
    let ids = vec!["a".to_string(), "b".to_string(), "c".to_string()];
    app.apply_outcome(
        h.handle_bulk(
            &app.mutation_context(),
            BulkAction::Move(commands::LocationTarget::Project("work".to_string())),
            ids,
        )
        .await,
    );
    let in_work = |h: &StoreHandler| {
        stored(h)
            .tasks
            .iter()
            .filter(|t| t.project_id.as_deref() == Some("work"))
            .count()
    };
    assert_eq!(in_work(&h), 3);

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert_eq!(in_work(&h), 0, "one undo returns all three");
}
