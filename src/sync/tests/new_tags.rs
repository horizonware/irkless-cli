//! A tag typed along with a task is stored and sent like any other, before
//! the task that carries it: the server refuses a task with a tag it lacks.

use super::*;
use crate::app::{App, InputMode, PendingMutation, TaskFormState};
use crate::core::workspace::WorkspaceData;
use crate::runtime::{StoreHandler, process_next_mutation};
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use reqwest::StatusCode;

pub(super) const THEIRS: &str = "22222222-2222-4222-8222-222222222222";
pub(super) const A: &str = "33333333-3333-4333-8333-333333333333";
pub(super) const B: &str = "44444444-4444-4444-8444-444444444444";
pub(super) const OTHER_TASK: &str = "55555555-5555-4555-8555-555555555555";

pub(super) fn ui(service: &SyncService) -> (StoreHandler, App) {
    let (tx, _rx) = mpsc::channel(64);
    let handler = StoreHandler {
        store: service.store.clone(),
        sync_cmd_tx: tx,
        client: None,
    };
    let stored = service.store.try_lock().unwrap().load_workspace().unwrap();
    let app = App::new(vec![], vec![], stored.tasks, stored.tags, None);
    (handler, app)
}

/// `n`, the line, Enter.
pub(super) async fn capture(app: &mut App, handler: &StoreHandler, line: &str) {
    app.handle_key(KeyEvent::from(KeyCode::Char('n')));
    for c in line.chars() {
        app.handle_key(KeyEvent::from(KeyCode::Char(c)));
    }
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    process_next_mutation(app, handler).await;
}

pub(super) async fn act(app: &mut App, handler: &StoreHandler, mutation: PendingMutation) {
    app.undo.cooldown_until = None;
    app.enqueue_mutation(mutation);
    process_next_mutation(app, handler).await;
}

pub(super) fn stored(service: &SyncService) -> WorkspaceData {
    service.store.try_lock().unwrap().load_workspace().unwrap()
}

pub(super) async fn push(service: &SyncService) {
    let (tx, _rx) = mpsc::channel(8);
    service.push_changes(&tx).await.unwrap();
}

pub(super) fn server_tag(id: &str, name: &str) -> Tag {
    Tag {
        id: id.to_string(),
        name: name.to_string(),
        ..Tag::default()
    }
}

/// The copy version 0.2.1 left on a task, of a tag it stored nowhere else.
fn left_behind(id: &str, name: &str) -> Tag {
    Tag {
        custom_color: Some("#6b7280".to_string()),
        text_color: Some("#ffffff".to_string()),
        ..server_tag(id, name)
    }
}

pub(super) fn sent(remote: &MockRemote) -> Vec<(EntityKind, String)> {
    let upserts = remote.upserts.lock().unwrap();
    upserts.iter().map(|(k, id, _)| (*k, id.clone())).collect()
}

#[tokio::test]
async fn a_tag_typed_in_capture_goes_before_its_task() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let (handler, mut app) = ui(&service);

    capture(&mut app, &handler, "Call Sam #calls").await;
    let data = stored(&service);
    assert_eq!(data.tags.len(), 1);
    assert_eq!(data.tags[0].name, "calls");
    assert_eq!(data.tasks[0].tags[0].id, data.tags[0].id);
    assert_eq!(app.data.tags.len(), 1, "it shows in the Tags view");
    push(&service).await;

    let order = [
        (EntityKind::Tags, data.tags[0].id.clone()),
        (EntityKind::Tasks, data.tasks[0].id.clone()),
    ];
    assert_eq!(sent(&remote), order);
}

#[tokio::test]
async fn the_task_waits_while_its_new_tag_gets_no_answer() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let (handler, mut app) = ui(&service);
    capture(&mut app, &handler, "Call Sam #calls").await;
    let data = stored(&service);
    let (tag, task) = (data.tags[0].id.clone(), data.tasks[0].id.clone());
    let status = StatusCode::SERVICE_UNAVAILABLE;
    remote
        .upsert_statuses
        .lock()
        .unwrap()
        .insert(tag.clone(), status);

    push(&service).await;
    assert!(!remote.attempts.lock().unwrap().contains(&task));

    remote.upsert_statuses.lock().unwrap().clear();
    // What failed last goes last, so the task may take one pass more.
    push(&service).await;
    push(&service).await;
    let order = [(EntityKind::Tags, tag), (EntityKind::Tasks, task)];
    assert_eq!(sent(&remote), order);
}

#[tokio::test]
async fn the_task_goes_without_a_tag_the_server_refuses() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let (handler, mut app) = ui(&service);
    capture(&mut app, &handler, "Call Sam #calls").await;
    let data = stored(&service);
    remote
        .upsert_rejects
        .lock()
        .unwrap()
        .push(data.tags[0].id.clone());

    push(&service).await;

    assert_eq!(
        sent(&remote),
        [(EntityKind::Tasks, data.tasks[0].id.clone())]
    );
    assert!(service.store.lock().await.has_set_aside_notice());
}

#[tokio::test]
async fn a_name_another_device_took_meanwhile_uses_that_tag() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let (handler, mut app) = ui(&service);
    capture(&mut app, &handler, "Call Sam #calls").await;
    let data = stored(&service);
    remote
        .upsert_rejects
        .lock()
        .unwrap()
        .push(data.tags[0].id.clone());
    remote.full_snapshot.lock().unwrap().tags = vec![server_tag(THEIRS, "Calls")];

    push(&service).await;

    let after = stored(&service);
    assert_eq!(after.tags.len(), 1);
    assert_eq!(after.tasks[0].tags[0].id, THEIRS);
    assert_eq!(
        sent(&remote),
        [(EntityKind::Tasks, data.tasks[0].id.clone())]
    );
    assert!(!service.store.lock().await.has_set_aside_notice());
}

#[tokio::test]
async fn undo_and_redo_take_the_new_tag_along() {
    let (service, _tmp) = harness(Arc::new(MockRemote::default()));
    let (handler, mut app) = ui(&service);
    capture(&mut app, &handler, "Call Sam #calls").await;

    act(&mut app, &handler, PendingMutation::Undo).await;
    let undone = stored(&service);
    assert!(undone.tasks.is_empty() && undone.tags.is_empty());

    act(&mut app, &handler, PendingMutation::Redo).await;
    let redone = stored(&service);
    assert_eq!(redone.tags.len(), 1);
    assert_eq!(redone.tasks[0].tags[0].id, redone.tags[0].id);
}

#[tokio::test]
async fn undo_keeps_a_new_tag_that_is_on_another_task_by_then() {
    let (service, _tmp) = harness(Arc::new(MockRemote::default()));
    let (handler, mut app) = ui(&service);
    capture(&mut app, &handler, "Call Sam #calls").await;
    let tag = stored(&service).tags[0].clone();
    let other = Task {
        tags: vec![tag.clone()],
        ..task(TASK_ID, "Made in another window")
    };
    service.store.lock().await.add_entity(other).unwrap();

    act(&mut app, &handler, PendingMutation::Undo).await;
    let undone = stored(&service);
    assert_eq!(undone.tasks.len(), 1);
    assert_eq!(undone.tags.len(), 1, "the other task still has it");

    let renamed = "Phone calls".to_string();
    let store = service.store.lock().await;
    store
        .update_entity::<Tag>(&tag.id, |t| t.name.clone_from(&renamed))
        .unwrap();
    drop(store);
    act(&mut app, &handler, PendingMutation::Redo).await;
    let redone = stored(&service);
    assert_eq!(redone.tasks.len(), 2);
    assert_eq!(redone.tags[0].name, renamed, "redo leaves it as it is now");
}

#[tokio::test]
async fn undo_waits_while_the_new_tag_is_on_its_way() {
    let (service, _tmp) = harness(Arc::new(MockRemote::default()));
    let (handler, mut app) = ui(&service);
    capture(&mut app, &handler, "Call Sam #calls").await;
    let store = service.store.lock().await;
    let pass = store.push_gate().begin();
    drop(store);

    act(&mut app, &handler, PendingMutation::Undo).await;
    assert_eq!(stored(&service).tags.len(), 1);

    drop(pass);
    act(&mut app, &handler, PendingMutation::Undo).await;
    assert!(stored(&service).tags.is_empty());
}

#[tokio::test]
async fn a_tag_left_only_on_tasks_is_stored_after_all() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    {
        let store = service.store.lock().await;
        // The same name typed twice made two of them.
        for (id, tag) in [
            (TASK_ID, left_behind(A, "calls")),
            (OTHER_TASK, left_behind(B, "Calls")),
        ] {
            let tags = vec![tag];
            store
                .add_entity(Task {
                    tags,
                    ..task(id, id)
                })
                .unwrap();
        }
        // What starting does: the server's full list is merged first.
        store
            .merge_workspace_from_server(WorkspaceData::default())
            .unwrap();
    }

    let data = stored(&service);
    assert_eq!(data.tags.len(), 1);
    assert_eq!(data.tags[0].name, "calls");
    for task in &data.tasks {
        assert_eq!(task.tags[0].id, data.tags[0].id);
    }
    push(&service).await;
    assert_eq!(sent(&remote).len(), 3);
}

#[tokio::test]
async fn a_tag_left_on_a_task_becomes_the_servers_of_that_name() {
    let (service, _tmp) = harness(Arc::new(MockRemote::default()));
    let store = service.store.lock().await;
    let tags = vec![left_behind(A, "calls")];
    store
        .add_entity(Task {
            tags,
            ..task(TASK_ID, "One")
        })
        .unwrap();
    store
        .merge_workspace_from_server(WorkspaceData {
            tags: vec![server_tag(THEIRS, "Calls")],
            ..WorkspaceData::default()
        })
        .unwrap();

    let data = store.load_workspace().unwrap();
    assert_eq!(data.tags.len(), 1);
    assert_eq!(data.tasks[0].tags[0].id, THEIRS);
}

/// Made by any version, deleted on another device since: it stays gone, also
/// when it is grey. The server writes the text colour in capitals.
#[tokio::test]
async fn a_tag_deleted_elsewhere_does_not_come_back() {
    let (service, _tmp) = harness(Arc::new(MockRemote::default()));
    let store = service.store.lock().await;
    let grey = Tag {
        text_color: Some("#FFFFFF".to_string()),
        ..left_behind(A, "calls")
    };
    let tags = vec![grey, server_tag(B, "plain")];
    store
        .add_entity(Task {
            tags,
            ..task(TASK_ID, "One")
        })
        .unwrap();
    store
        .merge_workspace_from_server(WorkspaceData::default())
        .unwrap();

    let data = store.load_workspace().unwrap();
    assert!(data.tags.is_empty() && data.tasks[0].tags.is_empty());
}

#[tokio::test]
async fn a_new_tag_deleted_elsewhere_does_not_come_back_either() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let (handler, mut app) = ui(&service);
    capture(&mut app, &handler, "Call Sam #calls").await;
    let task = stored(&service).tasks[0].id.clone();
    let status = StatusCode::INTERNAL_SERVER_ERROR;
    remote.upsert_statuses.lock().unwrap().insert(task, status);
    push(&service).await;
    assert_eq!(sent(&remote).len(), 1, "only the tag got through");

    let store = service.store.lock().await;
    store
        .merge_workspace_from_server(WorkspaceData::default())
        .unwrap();
    let data = store.load_workspace().unwrap();
    assert!(data.tags.is_empty() && data.tasks[0].tags.is_empty());
}

pub(super) fn typed(text: &str) -> Vec<KeyEvent> {
    text.chars()
        .map(|c| KeyEvent::from(KeyCode::Char(c)))
        .collect()
}

/// Type `names` in the Tags field, each with Enter, and save the form.
async fn save_with_tags(app: &mut App, handler: &StoreHandler, names: &[&str]) {
    let form = app.modals.task_form.as_mut().unwrap();
    form.active_field = crate::app::TaskFormField::Tags;
    for name in names {
        for key in typed(name) {
            app.handle_key(key);
        }
        app.handle_key(KeyEvent::from(KeyCode::Enter));
    }
    let form = app.modals.task_form.take().unwrap();
    let mutation = match form.editing_task_id {
        Some(_) => PendingMutation::EditTask(form),
        None => PendingMutation::CreateTask(form),
    };
    act(app, handler, mutation).await;
}

#[tokio::test]
async fn tags_typed_in_the_edit_form_are_stored_once_each() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let store = service.store.lock().await;
    store
        .merge_snapshot(vec![task(TASK_ID, "Call Sam")])
        .unwrap();
    drop(store);
    let (handler, mut app) = ui(&service);
    app.modals.task_form = Some(TaskFormState::to_edit(&app.data.tasks[0], vec![], 0));
    app.input_mode = InputMode::CreateTask;

    save_with_tags(&mut app, &handler, &["calls", "Calls", "phone"]).await;

    let data = stored(&service);
    assert_eq!(data.tags.len(), 2);
    assert_eq!(data.tasks[0].tags.len(), 2);
    push(&service).await;
    let kinds: Vec<EntityKind> = sent(&remote).into_iter().map(|(k, _)| k).collect();
    let order = [EntityKind::Tags, EntityKind::Tags, EntityKind::Tasks];
    assert_eq!(kinds, order);

    act(&mut app, &handler, PendingMutation::Undo).await;
    let undone = stored(&service);
    assert!(undone.tags.is_empty() && undone.tasks[0].tags.is_empty());
}

#[tokio::test]
async fn a_tag_another_window_made_meanwhile_is_used() {
    let (service, _tmp) = harness(Arc::new(MockRemote::default()));
    let (handler, mut app) = ui(&service);
    let store = service.store.lock().await;
    store.add_entity(server_tag(THEIRS, "Calls")).unwrap();
    drop(store);

    capture(&mut app, &handler, "Call Sam #calls").await;

    let data = stored(&service);
    assert_eq!(data.tags.len(), 1);
    assert_eq!(data.tasks[0].tags[0].id, THEIRS);
    assert_eq!(app.data.tags[0].id, THEIRS);
}

#[tokio::test]
async fn a_tag_name_that_is_too_long_keeps_the_line_open() {
    let (service, _tmp) = harness(Arc::new(MockRemote::default()));
    let (handler, mut app) = ui(&service);
    let line = format!("Call Sam #{}", "x".repeat(256));

    capture(&mut app, &handler, &line).await;

    assert!(app.modals.capture.is_some());
    assert!(app.undo.feedback.as_ref().unwrap().contains("too long"));
    let data = stored(&service);
    assert!(data.tasks.is_empty() && data.tags.is_empty());
}

/// Data that was only ever here is taken into an account with its tags.
#[tokio::test]
async fn a_tag_left_only_on_tasks_is_stored_without_a_server_too() {
    let (service, _tmp) = harness(Arc::new(MockRemote::default()));
    let store = service.store.lock().await;
    let tags = vec![left_behind(A, "calls")];
    store
        .add_entity(Task {
            tags,
            ..task(TASK_ID, "One")
        })
        .unwrap();

    store.store_forgotten_tags().unwrap();
    let first = store.load_workspace().unwrap();
    assert_eq!(first.tags.len(), 1);
    assert_eq!(first.tasks[0].tags[0].id, first.tags[0].id);

    // Deleted here: the next start doesn't bring it back.
    store.mark_deleted::<Tag>(A).unwrap();
    store.strip_embedded_tag(A).unwrap();
    store.store_forgotten_tags().unwrap();
    assert!(store.load_workspace().unwrap().tags.is_empty());
}

/// Made in the tag form: its colour would be lost without a word.
#[tokio::test]
async fn a_new_tag_with_a_colour_is_set_aside_when_the_name_is_taken() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let red = Tag {
        custom_color: Some("#ff0000".to_string()),
        ..server_tag(A, "calls")
    };
    service.store.lock().await.add_entity(red).unwrap();
    remote.upsert_rejects.lock().unwrap().push(A.to_string());
    remote.full_snapshot.lock().unwrap().tags = vec![server_tag(THEIRS, "Calls")];

    push(&service).await;

    assert!(service.store.lock().await.has_set_aside_notice());
}

/// After an outage the tags have their turn behind the tasks: the task is
/// still sent at once when its tag gives way, not with the next poll.
#[tokio::test]
async fn a_task_that_waited_goes_once_its_tag_gave_way() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let (handler, mut app) = ui(&service);
    capture(&mut app, &handler, "Call Sam #calls").await;
    let data = stored(&service);
    let tag = data.tags[0].id.clone();
    let down = StatusCode::SERVICE_UNAVAILABLE;
    remote
        .upsert_statuses
        .lock()
        .unwrap()
        .insert(tag.clone(), down);
    push(&service).await;
    remote.upsert_statuses.lock().unwrap().clear();
    remote.upsert_rejects.lock().unwrap().push(tag);
    remote.full_snapshot.lock().unwrap().tags = vec![server_tag(THEIRS, "Calls")];

    let (tx, mut rx) = mpsc::channel(8);
    let tally = service.push_changes(&tx).await.unwrap();

    assert_eq!(
        sent(&remote),
        [(EntityKind::Tasks, data.tasks[0].id.clone())]
    );
    assert_eq!((tally.synced, tally.unsynced(), tally.rejected), (1, 0, 0));
    assert_eq!(*remote.full_fetches.lock().unwrap(), 1);
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    let shown = |e: &SyncEvent| matches!(e, SyncEvent::ServerDataUpdated);
    assert!(events.iter().any(shown), "the window shows that tag");
}

#[tokio::test]
async fn a_tag_gone_from_the_list_that_was_fetched_comes_off_unsent_tasks() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let store = service.store.lock().await;
    store.merge_snapshot(vec![server_tag(B, "old")]).unwrap();
    store.add_entity(server_tag(A, "calls")).unwrap();
    let tags = vec![server_tag(A, "calls"), server_tag(B, "old")];
    store
        .add_entity(Task {
            tags,
            ..task(TASK_ID, "Call Sam")
        })
        .unwrap();
    drop(store);
    remote.upsert_rejects.lock().unwrap().push(A.to_string());
    remote.full_snapshot.lock().unwrap().tags = vec![server_tag(THEIRS, "Calls")];

    push(&service).await;

    let data = stored(&service);
    let ids: Vec<&str> = data.tasks[0].tags.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, [THEIRS]);
    assert_eq!(sent(&remote), [(EntityKind::Tasks, TASK_ID.to_string())]);
}

/// The second pass doesn't make a refusal in the first go unsaid.
#[tokio::test]
async fn a_refused_row_is_named_when_a_tag_gives_way_in_the_same_push() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let (handler, mut app) = ui(&service);
    capture(&mut app, &handler, "Call Sam #calls").await;
    let tag = stored(&service).tags[0].id.clone();
    let down = StatusCode::SERVICE_UNAVAILABLE;
    remote
        .upsert_statuses
        .lock()
        .unwrap()
        .insert(tag.clone(), down);
    push(&service).await;
    remote.upsert_statuses.lock().unwrap().clear();
    capture(&mut app, &handler, "Refused").await;
    let tasks = stored(&service).tasks;
    let refused = tasks.iter().find(|t| t.title == "Refused").unwrap();
    let rejects = [tag, refused.id.clone()];
    remote.upsert_rejects.lock().unwrap().extend(rejects);
    remote.full_snapshot.lock().unwrap().tags = vec![server_tag(THEIRS, "Calls")];

    let (tx, _rx) = mpsc::channel(8);
    let tally = service.push_changes(&tx).await.unwrap();

    assert_eq!((tally.synced, tally.refused, tally.stuck.len()), (1, 1, 1));
    assert!(tally.stuck[0].contains("Refused"));
}
