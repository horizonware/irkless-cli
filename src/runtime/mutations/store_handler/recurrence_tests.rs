//! Repeat-rule writes (`add-cli-repeat-rules`): the flow against a real
//! `Store` and a fake `RecurrenceApi`.

use std::cell::RefCell;

use serde_json::Value;

use super::handler_tests::{harness, store_task, task_needs_sync};
use super::*;
use crate::app::RecurrenceWrite;
use crate::core::recurrence::{Frequency, RepeatConfig};
use crate::runtime::mutations::recurrence::RecurrenceApi;

const TEMPLATE_JSON: &str = r#"{"id":"t1","title":"Original","isTemplate":true,"isRecurring":true,
    "dueDate":"2026-10-14T00:00:00+00:00",
    "recurrence":{"repeatMode":"schedule","rruleString":"FREQ=WEEKLY;BYDAY=MO,TH","timezone":"Europe/London"}}"#;

#[derive(Default)]
struct FakeApi {
    calls: RefCell<Vec<String>>,
    bodies: RefCell<Vec<Value>>,
    put_error: Option<&'static str>,
    get_error: bool,
    delete_error: Option<&'static str>,
}

#[async_trait::async_trait(?Send)]
impl RecurrenceApi for FakeApi {
    async fn put(&self, task_id: &str, body: &Value) -> anyhow::Result<String> {
        self.calls.borrow_mut().push(format!("PUT {task_id}"));
        self.bodies.borrow_mut().push(body.clone());
        match self.put_error {
            Some(e) => Err(anyhow::anyhow!(e)),
            None => Ok(task_id.to_string()),
        }
    }

    async fn delete(&self, template_id: &str) -> anyhow::Result<()> {
        self.calls
            .borrow_mut()
            .push(format!("DELETE {template_id}"));
        match self.delete_error {
            Some(e) => Err(anyhow::anyhow!(e)),
            None => Ok(()),
        }
    }

    async fn get_task(&self, task_id: &str) -> anyhow::Result<Task> {
        self.calls.borrow_mut().push(format!("GET {task_id}"));
        if self.get_error {
            return Err(anyhow::anyhow!("boom"));
        }
        Ok(serde_json::from_str(TEMPLATE_JSON)?)
    }

    async fn get_template_of(&self, instance_id: &str) -> anyhow::Result<Task> {
        self.calls
            .borrow_mut()
            .push(format!("TEMPLATE-OF {instance_id}"));
        Ok(serde_json::from_str(TEMPLATE_JSON)?)
    }
}

fn weekly_write() -> RecurrenceWrite {
    RecurrenceWrite {
        target_id: "t1".into(),
        focus_id: "t1".into(),
        config: RepeatConfig {
            frequency: Frequency::Weekly,
            weekdays: vec![1, 4],
            ..RepeatConfig::default()
        },
        timezone: "Europe/London".into(),
    }
}

#[tokio::test]
async fn set_sends_the_full_body_then_stores_the_template_as_synced_and_pulls() {
    let (h, mut app, _tmp, mut rx) = harness();
    let api = FakeApi::default();

    app.apply_outcome(h.set_recurrence_with(Some(&api), weekly_write()).await);

    assert_eq!(*api.calls.borrow(), ["PUT t1", "GET t1"]);
    let body = api.bodies.borrow()[0].clone();
    assert_eq!(body["repeatMode"], "schedule");
    assert_eq!(body["daysOfWeek"], serde_json::json!([1, 4]));
    assert_eq!(body["timezone"], "Europe/London");

    let stored = store_task(&h).unwrap();
    assert!(stored.is_template);
    assert_eq!(
        stored.recurrence.as_ref().unwrap().rrule_string,
        "FREQ=WEEKLY;BYDAY=MO,TH"
    );
    assert!(!task_needs_sync(&h), "the server's row is not dirtied");
    let cached = app.data.tasks.iter().find(|t| t.id == "t1").unwrap();
    assert!(cached.recurrence.is_some());
    assert!(
        app.undo
            .feedback
            .as_deref()
            .unwrap()
            .contains("can't be undone")
    );
    assert!(
        matches!(rx.try_recv(), Ok(sync::SyncCommand::EntityChanged)),
        "a pull is requested"
    );
    assert!(
        app.undo
            .history
            .peek_undo(&app.current_view_key())
            .is_none()
    );
}

#[tokio::test]
async fn offline_or_unsynced_sends_nothing_and_queues_nothing() {
    let (h, mut app, _tmp, mut rx) = harness();
    app.apply_outcome(h.set_recurrence_with(None, weekly_write()).await);
    assert!(app.undo.feedback.as_deref().unwrap().starts_with("Offline"));

    // A task created offline (SyncState::New).
    {
        let store = h.store.lock().await;
        store
            .add_entity(Task {
                id: "n1".into(),
                title: "New".into(),
                ..Task::default()
            })
            .unwrap();
    }
    let api = FakeApi::default();
    let mut write = weekly_write();
    write.target_id = "n1".into();
    app.apply_outcome(h.set_recurrence_with(Some(&api), write).await);
    assert_eq!(
        app.undo.feedback.as_deref(),
        Some("Sync first, then set the repeat")
    );
    assert!(api.calls.borrow().is_empty());
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn a_refusal_shows_the_servers_text_and_stores_nothing() {
    let (h, mut app, _tmp, mut rx) = harness();
    let api = FakeApi {
        put_error: Some("Subtasks cannot have recurrence"),
        ..FakeApi::default()
    };
    app.apply_outcome(h.set_recurrence_with(Some(&api), weekly_write()).await);
    assert_eq!(
        app.undo.feedback.as_deref(),
        Some("Subtasks cannot have recurrence")
    );
    assert!(!store_task(&h).unwrap().is_template);
    assert_eq!(*api.calls.borrow(), ["PUT t1"]);
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn an_invalid_config_is_never_sent() {
    let (h, mut app, _tmp, _rx) = harness();
    let api = FakeApi::default();
    let mut write = weekly_write();
    write.config.weekdays.clear();
    app.apply_outcome(h.set_recurrence_with(Some(&api), write).await);
    assert_eq!(
        app.undo.feedback.as_deref(),
        Some("Pick at least one weekday")
    );
    assert!(api.calls.borrow().is_empty());
}

#[tokio::test]
async fn a_failed_read_back_still_reports_the_save_and_pulls() {
    let (h, mut app, _tmp, mut rx) = harness();
    let api = FakeApi {
        get_error: true,
        ..FakeApi::default()
    };
    app.apply_outcome(h.set_recurrence_with(Some(&api), weekly_write()).await);
    let msg = app.undo.feedback.clone().unwrap();
    assert!(
        msg.starts_with("Repeat set") && msg.contains("next sync"),
        "{msg}"
    );
    assert!(matches!(
        rx.try_recv(),
        Ok(sync::SyncCommand::EntityChanged)
    ));
}

#[tokio::test]
async fn a_dirty_local_row_keeps_its_edit_but_gains_the_rule() {
    let (h, mut app, _tmp, _rx) = harness();
    {
        let store = h.store.lock().await;
        store
            .update_entity::<Task>("t1", |t| t.title = "Edited".into())
            .unwrap();
    }
    let api = FakeApi::default();
    app.apply_outcome(h.set_recurrence_with(Some(&api), weekly_write()).await);
    let stored = store_task(&h).unwrap();
    assert_eq!(stored.title, "Edited", "unpushed edit survives");
    assert!(stored.is_template && stored.recurrence.is_some());
}

#[tokio::test]
async fn stop_removes_the_template_quietly_detaches_instances_and_pulls() {
    let (h, mut app, _tmp, mut rx) = harness();
    {
        let store = h.store.lock().await;
        let template: Task = serde_json::from_str(TEMPLATE_JSON).unwrap();
        let tpl = Task {
            id: "tpl".into(),
            ..template
        };
        let inst = Task {
            id: "i1".into(),
            title: "Instance".into(),
            template_id: Some("tpl".into()),
            ..Task::default()
        };
        store.merge_delta(vec![tpl.clone(), inst.clone()]).unwrap();
        app.data.tasks.extend([tpl, inst]);
    }
    let api = FakeApi::default();

    app.apply_outcome(h.stop_recurrence_with(Some(&api), "tpl".into()).await);

    assert_eq!(*api.calls.borrow(), ["DELETE tpl"]);
    let (tasks, pushed) = {
        let store = h.store.lock().await;
        let all = store.load_workspace().unwrap().tasks;
        let pending = store.get_needing_sync::<Task>().unwrap();
        (all, pending)
    };
    assert!(
        !tasks.iter().any(|t| t.id == "tpl"),
        "template gone locally"
    );
    assert!(
        tasks
            .iter()
            .find(|t| t.id == "i1")
            .unwrap()
            .template_id
            .is_none(),
        "instances detached"
    );
    assert!(pushed.is_empty(), "nothing is pushed as a delete");
    assert!(!app.data.tasks.iter().any(|t| t.id == "tpl"));
    assert!(
        app.undo
            .feedback
            .as_deref()
            .unwrap()
            .contains("can't be undone")
    );
    assert!(matches!(
        rx.try_recv(),
        Ok(sync::SyncCommand::EntityChanged)
    ));
}

#[tokio::test]
async fn a_failed_stop_leaves_everything_in_place() {
    let (h, mut app, _tmp, mut rx) = harness();
    let api = FakeApi {
        delete_error: Some("nope"),
        ..FakeApi::default()
    };
    app.apply_outcome(h.stop_recurrence_with(Some(&api), "t1".into()).await);
    assert_eq!(app.undo.feedback.as_deref(), Some("nope"));
    assert!(store_task(&h).is_some());
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn fetching_a_template_stores_it_and_opens_the_editor() {
    let (h, mut app, _tmp, _rx) = harness();
    let instance = Task {
        id: "i1".into(),
        title: "Instance".into(),
        template_id: Some("t1".into()),
        ..Task::default()
    };
    app.data.tasks = vec![instance];
    let api = FakeApi::default();

    app.apply_outcome(
        h.fetch_template_with(&app.mutation_context(), Some(&api), "i1".into())
            .await,
    );

    assert_eq!(*api.calls.borrow(), ["TEMPLATE-OF i1"]);
    assert!(matches!(app.input_mode, crate::app::InputMode::RepeatForm));
    let form = app.repeat.form.as_ref().unwrap();
    assert_eq!(
        (form.target_id.as_str(), form.focus_id.as_str()),
        ("t1", "i1")
    );
    assert!(store_task(&h).unwrap().recurrence.is_some());
}

/// An undo entry recorded before a rule write holds the template's old rule
/// (replay puts whole snapshots). The write forgets such entries, as trash
/// and the auto sweep do, so an undo never restores the old rule locally.
async fn undo(h: &StoreHandler, app: &mut App) {
    crate::runtime::mutations::dispatch::run_history(app, h, crate::undo::Direction::Undo).await;
}

fn record_edit(app: &mut App, before: &Task) {
    let after = Task {
        title: "Edited".into(),
        ..before.clone()
    };
    let view = app.current_view_key();
    app.undo.history.record(
        view,
        "Edit task",
        vec![crate::undo::UndoOp::Update {
            before: crate::undo::EntitySnapshot::Task(Box::new(before.clone())),
            after: crate::undo::EntitySnapshot::Task(Box::new(after)),
        }],
    );
}

#[tokio::test]
async fn an_undo_from_before_a_stop_never_brings_the_template_back() {
    let (h, mut app, _tmp, _rx) = harness();
    let template: Task = serde_json::from_str(TEMPLATE_JSON).unwrap();
    let tpl = Task {
        id: "tpl".into(),
        ..template
    };
    h.store.lock().await.merge_delta(vec![tpl.clone()]).unwrap();
    app.data.tasks.push(tpl.clone());
    record_edit(&mut app, &tpl);

    app.apply_outcome(
        h.stop_recurrence_with(Some(&FakeApi::default()), "tpl".into())
            .await,
    );
    undo(&h, &mut app).await;

    let stored = h.store.lock().await.load_workspace().unwrap().tasks;
    assert!(!stored.iter().any(|t| t.id == "tpl"), "not put back");
    assert!(!app.data.tasks.iter().any(|t| t.id == "tpl"));
}

#[tokio::test]
async fn an_undo_from_before_a_rule_set_keeps_the_new_rule() {
    let (h, mut app, _tmp, _rx) = harness();
    let before = store_task(&h).unwrap();
    record_edit(&mut app, &before);

    app.apply_outcome(
        h.set_recurrence_with(Some(&FakeApi::default()), weekly_write())
            .await,
    );
    undo(&h, &mut app).await;

    let stored = store_task(&h).unwrap();
    assert!(stored.is_template && stored.recurrence.is_some());
    let cached = app.data.tasks.iter().find(|t| t.id == "t1").unwrap();
    assert!(cached.recurrence.is_some());
}
