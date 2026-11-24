//! Store-backed tests for subtask status and container writes
//! (`cli-subtasks`): each gesture is one `ChangeSet`, so one undo entry that
//! restores every row it touched.

use std::sync::Arc;

use tempfile::TempDir;
use tokio::sync::{Mutex, mpsc};

use super::StoreHandler;
use crate::app::{App, MoveTarget};
use crate::core::commands::GtdFlag;
use crate::models::{Project, Task};
use crate::runtime::mutations::MutationHandler;

fn family() -> Vec<Task> {
    let t = |id: &str, parent: Option<&str>, order: &str| Task {
        id: id.to_string(),
        title: id.to_string(),
        parent_id: parent.map(str::to_string),
        project_id: Some("p1".to_string()),
        order: Some(order.to_string()),
        is_anytime: parent.is_none(),
        ..Task::default()
    };
    vec![
        t("p", None, "0|h"),
        t("c1", Some("p"), "0|hi"),
        t("c2", Some("p"), "0|hj"),
    ]
}

fn harness() -> (StoreHandler, App, TempDir) {
    let tmp = TempDir::new().unwrap();
    let store = crate::store::Store::new_at(tmp.path().to_path_buf()).unwrap();
    let projects = vec![
        Project {
            id: "p1".to_string(),
            name: "One".to_string(),
            ..Project::default()
        },
        Project {
            id: "p2".to_string(),
            name: "Two".to_string(),
            ..Project::default()
        },
    ];
    store.merge_snapshot(projects.clone()).unwrap();
    store.merge_snapshot(family()).unwrap();
    let (tx, _rx) = mpsc::channel(16);
    let handler = StoreHandler {
        store: Arc::new(Mutex::new(store)),
        sync_cmd_tx: tx,
        client: None,
    };
    let app = App::new(
        vec![],
        projects,
        family(),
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

#[tokio::test]
async fn undo_of_an_inbox_detach_restores_parent_and_order() {
    let (h, mut app, _tmp) = harness();
    app.apply_outcome(
        h.handle_set_gtd_flag(&app.mutation_context(), "c1".to_string(), GtdFlag::Inbox)
            .await,
    );
    let c1 = stored(&h, "c1");
    assert!(c1.parent_id.is_none() && c1.is_in_inbox);
    assert_ne!(c1.order.as_deref(), Some("0|hi"), "detach re-ranks");

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    let c1 = stored(&h, "c1");
    assert_eq!(c1.parent_id.as_deref(), Some("p"));
    assert_eq!(c1.order.as_deref(), Some("0|hi"));
    assert!(!c1.is_in_inbox);
}

/// Spec "Undoing a cross-group move" (`cli-gtd-status-grouping`).
#[tokio::test]
async fn undo_of_a_status_group_move_restores_status_and_date() {
    use crate::core::status_groups::GroupMove;
    let (h, mut app, _tmp) = harness();
    let before = stored(&h, "p");
    app.apply_outcome(
        h.handle_move_to_status_group(
            &app.mutation_context(),
            "p".to_string(),
            GroupMove::Upcoming("2099-01-02".to_string()),
        )
        .await,
    );
    let moved = stored(&h, "p");
    assert_eq!(moved.start_date.as_deref(), Some("2099-01-02T00:00:00Z"));
    assert_eq!(moved.order, before.order, "no rank write");
    assert_eq!(
        app.undo.feedback.as_deref(),
        Some("Scheduled task for Fri 2 Jan")
    );

    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    let undone = stored(&h, "p");
    assert_eq!(undone.start_date, before.start_date);
    assert_eq!(undone.is_anytime, before.is_anytime);
    assert_eq!(undone.order, before.order);
}

#[tokio::test]
async fn undo_of_a_subtask_status_restores_it() {
    let (h, mut app, _tmp) = harness();
    app.apply_outcome(
        h.handle_set_gtd_flag(
            &app.mutation_context(),
            "c2".to_string(),
            GtdFlag::SomedayMaybe,
        )
        .await,
    );
    assert!(stored(&h, "c2").is_in_someday_maybe);
    assert_eq!(stored(&h, "c2").parent_id.as_deref(), Some("p"));
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    assert!(!stored(&h, "c2").is_in_someday_maybe);
}

#[tokio::test]
async fn one_undo_restores_a_hierarchy_move() {
    let (h, mut app, _tmp) = harness();
    let target = MoveTarget::Project("p2".to_string(), "Two".to_string(), None);
    app.apply_outcome(
        h.handle_move_task(&app.mutation_context(), "c1".to_string(), target)
            .await,
    );
    for id in ["p", "c1", "c2"] {
        assert_eq!(stored(&h, id).project_id.as_deref(), Some("p2"), "{id}");
    }
    crate::runtime::mutations::dispatch::run_history(&mut app, &h, crate::undo::Direction::Undo)
        .await;
    for id in ["p", "c1", "c2"] {
        assert_eq!(stored(&h, id).project_id.as_deref(), Some("p1"), "{id}");
    }
}
