//! The server completes the open subtasks of a task that gets completed. So a
//! subtask and its parent must arrive in an order that leaves the subtask as
//! the user left it, whichever of the two an outage holds up.

use super::*;
use crate::app::{App, PendingMutation};
use crate::core::commands::ParentCompletion;
use crate::core::gtd::GtdStatus;
use crate::runtime::{StoreHandler, process_next_mutation};
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

const P: &str = "aaaaaaaa-0000-4000-8000-000000000001";
const C: &str = "aaaaaaaa-0000-4000-8000-000000000002";
const Q: &str = "aaaaaaaa-0000-4000-8000-000000000003";
const BATCH: &str = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    Dropped,
    TimedOut,
}

/// The server's side of a task write: completing or trashing a task does the
/// same to the subtasks it has at that moment, and the server alone sets
/// `completedAt`.
#[derive(Default)]
struct Cascading {
    rows: StdMutex<BTreeMap<String, Value>>,
    /// How many more requests about a row fail.
    faults: StdMutex<HashMap<String, (usize, Fault)>>,
    log: StdMutex<Vec<String>>,
}

impl Cascading {
    fn store(&self, id: &str, mut body: Value) {
        let mut rows = self.rows.lock().unwrap();
        let old = rows.get(id).cloned().unwrap_or(Value::Null);
        let turned = |key: &str| body[key] == true && old[key] != true;
        let (completed, trashed) = (turned("isCompleted"), turned("isTrashed"));
        for child in rows.values_mut().filter(|row| row["parentId"] == id) {
            if completed && child["isCompleted"] != true {
                child["isCompleted"] = json!(true);
                child["completion"] = json!(1.0);
                child["completedAt"] = json!("2026-12-28T12:00:00+00:00");
            }
            if trashed {
                child["isTrashed"] = json!(true);
            }
        }
        body["completedAt"] = match (body["isCompleted"] == true, &old["completedAt"]) {
            (false, _) => Value::Null,
            (true, Value::Null) => json!("2026-12-28T12:00:00+00:00"),
            (true, at) => at.clone(),
        };
        rows.insert(id.to_string(), body);
    }

    fn tasks(&self) -> Vec<Task> {
        let rows = self.rows.lock().unwrap();
        rows.iter()
            .map(|(id, body)| {
                let mut row = body.clone();
                row["id"] = json!(id);
                serde_json::from_value(row).unwrap()
            })
            .collect()
    }
}

#[async_trait::async_trait]
impl RemoteSyncApi for Cascading {
    async fn check_sync_status(&self) -> Result<SyncStatusProbe> {
        anyhow::bail!("not used")
    }

    async fn fetch_changes_since(&self, _since: &str) -> Result<SyncData> {
        Ok(SyncData::default())
    }

    async fn fetch_full_snapshot(&self) -> Result<SyncData> {
        anyhow::bail!("not used")
    }

    async fn fetch_account_standing(&self) -> Result<Option<AccountStanding>> {
        Ok(None)
    }

    async fn delete_entity(&self, _kind: EntityKind, id: &str) -> Result<()> {
        self.rows.lock().unwrap().remove(id);
        Ok(())
    }

    async fn upsert_entity(
        &self,
        _kind: EntityKind,
        id: &str,
        data: UpsertPayload,
    ) -> Result<Option<Value>> {
        if let Some((left, fault)) = self.faults.lock().unwrap().get_mut(id)
            && *left > 0
        {
            *left -= 1;
            match fault {
                Fault::Dropped => anyhow::bail!("connection lost"),
                Fault::TimedOut => return Err(super::super::queue::Stalled.into()),
            }
        }
        self.log.lock().unwrap().push(id.to_string());
        self.store(id, serde_json::to_value(&data).unwrap());
        Ok(None)
    }
}

/// What the user can see of a task: completed, when (or not), trashed, parent,
/// title.
type Seen = (String, bool, bool, bool, Option<String>, String);

fn seen(tasks: &[Task]) -> Vec<Seen> {
    let mut seen: Vec<Seen> = tasks
        .iter()
        .map(|t| {
            (
                t.id.clone(),
                t.is_completed,
                t.completed_at.is_some(),
                t.is_trashed,
                t.parent_id.clone(),
                t.title.clone(),
            )
        })
        .collect();
    seen.sort();
    seen
}

#[derive(Debug, Clone, Copy)]
enum Case {
    MovedOut,
    ToAnotherParent,
    Trashed,
    EditedThenAll,
    CompleteAll,
    Reopened,
    ReopenedThenParentEdited,
    AddedToCompleted,
}

const CASES: [Case; 8] = [
    Case::MovedOut,
    Case::ToAnotherParent,
    Case::Trashed,
    Case::EditedThenAll,
    Case::CompleteAll,
    Case::Reopened,
    Case::ReopenedThenParentEdited,
    Case::AddedToCompleted,
];

async fn edit(service: &SyncService, id: &str, change: impl FnOnce(&mut Task)) {
    let store = service.store.lock().await;
    store.update_entity::<Task>(id, change).unwrap();
}

/// Do what the case says; the parent and its open subtask are synced.
async fn play(case: Case, service: &SyncService) {
    let (tx, _rx) = mpsc::channel(64);
    let handler = StoreHandler {
        store: service.store.clone(),
        sync_cmd_tx: tx,
        client: None,
    };
    let mut app = App::new(vec![], vec![], vec![], vec![], None);
    let complete = |how| PendingMutation::CompleteParent(P.to_string(), how);
    let all = || complete(ParentCompletion::CompleteAll);
    if matches!(
        case,
        Case::Reopened | Case::ReopenedThenParentEdited | Case::AddedToCompleted
    ) {
        // Otherwise an open subtask opens its parent again.
        edit(service, P, |t| t.set_completion_independent(true)).await;
    }
    let steps = match case {
        Case::MovedOut => vec![complete(ParentCompletion::MoveOpenOut(GtdStatus::Anytime))],
        Case::Trashed => vec![complete(ParentCompletion::TrashOpen {
            batch_id: BATCH.to_string(),
        })],
        Case::ToAnotherParent => {
            edit(service, C, |t| t.parent_id = Some(Q.to_string())).await;
            vec![PendingMutation::ToggleCompletion(P.to_string())]
        }
        Case::EditedThenAll => {
            edit(service, C, |t| t.title = "Edited".to_string()).await;
            vec![all()]
        }
        Case::CompleteAll => vec![all()],
        Case::Reopened | Case::ReopenedThenParentEdited => {
            vec![all(), PendingMutation::ToggleCompletion(C.to_string())]
        }
        Case::AddedToCompleted => vec![all()],
    };
    for step in steps {
        let store = service.store.lock().await;
        app.data.tasks = store.load_workspace().unwrap().tasks;
        drop(store);
        app.enqueue_mutation(step);
        process_next_mutation(&mut app, &handler).await;
    }
    match case {
        Case::ReopenedThenParentEdited => {
            edit(service, P, |t| t.title = "Parent, edited".to_string()).await;
        }
        Case::AddedToCompleted => {
            let new = Task {
                parent_id: Some(P.to_string()),
                ..task("aaaaaaaa-0000-4000-8000-000000000009", "Added")
            };
            service.store.lock().await.add_entity(new).unwrap();
        }
        _ => {}
    }
}

async fn run(case: Case, late: Option<(&str, usize, Fault)>) -> Result<(), String> {
    let remote = Arc::new(Cascading::default());
    let (service, _tmp) = harness(remote.clone());
    {
        let child = Task {
            parent_id: Some(P.to_string()),
            ..task(C, "Child")
        };
        let rows = vec![task(P, "Parent"), child, task(Q, "Other parent")];
        for row in &rows {
            let body = super::super::payload::task_to_api_json(row);
            remote.store(&row.id, serde_json::to_value(&body).unwrap());
        }
        service.store.lock().await.merge_snapshot(rows).unwrap();
    }
    play(case, &service).await;
    let wanted = seen(&service.store.lock().await.load_workspace().unwrap().tasks);
    if let Some((id, times, fault)) = late {
        let faults = HashMap::from([(id.to_string(), (times, fault))]);
        *remote.faults.lock().unwrap() = faults;
    }

    let (tx, _rx) = mpsc::channel(256);
    for _ in 0..40 {
        service.push_changes(&tx).await.unwrap();
        // The pull that follows each push.
        let store = service.store.lock().await;
        store.merge_snapshot(remote.tasks()).unwrap();
    }

    let store = service.store.lock().await;
    let unsent = store.count_needing_sync();
    let (server, here) = (
        seen(&remote.tasks()),
        seen(&store.load_workspace().unwrap().tasks),
    );
    let log = remote.log.lock().unwrap();
    let order: Vec<&str> = log.iter().map(|id| &id[id.len() - 1..]).collect();
    if unsent == 0 && server == wanted && here == wanted {
        return Ok(());
    }
    Err(format!(
        "{case:?}, {late:?}, sent {order:?}, unsent {unsent}\n  wanted {wanted:?}\n  server {server:?}"
    ))
}

#[tokio::test]
async fn a_subtask_ends_up_as_the_user_left_it_whatever_is_late() {
    let mut wrong = Vec::new();
    for case in CASES {
        wrong.extend(run(case, None).await.err());
        for id in [P, C] {
            for times in 1..=4 {
                for fault in [Fault::Dropped, Fault::TimedOut] {
                    wrong.extend(run(case, Some((id, times, fault))).await.err());
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}

/// A parent the server refuses isn't going to land: nothing waits for it.
#[tokio::test]
async fn an_open_subtask_does_not_wait_for_a_refused_parent() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    {
        let store = service.store.lock().await;
        let child = Task {
            parent_id: Some(P.to_string()),
            ..task(C, "Child")
        };
        store
            .merge_snapshot(vec![task(P, "Parent"), child])
            .unwrap();
    }
    edit(&service, C, |t| t.title = "Edited".to_string()).await;
    edit(&service, P, |t| t.is_completed = true).await;
    let status = StatusCode::UNPROCESSABLE_ENTITY;
    let refusals = HashMap::from([(P.to_string(), status)]);
    remote.upsert_statuses.lock().unwrap().extend(refusals);
    let (tx, _rx) = mpsc::channel(8);

    let tally = service.push_changes(&tx).await.unwrap();

    assert_eq!(*remote.attempts.lock().unwrap(), [P, C]);
    assert_eq!((tally.synced, tally.waiting), (1, 0));

    // Nor in a later pass, for a later edit.
    edit(&service, C, |t| t.title = "Edited again".to_string()).await;
    let tally = service.push_changes(&tx).await.unwrap();
    assert_eq!((tally.synced, tally.waiting), (1, 0));
}

/// One that may still land is waited for, but holds only its own subtasks.
#[tokio::test]
async fn only_the_open_subtasks_wait_for_a_late_completion() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    {
        let store = service.store.lock().await;
        let child = Task {
            parent_id: Some(P.to_string()),
            ..task(C, "Child")
        };
        let rows = vec![task(P, "Parent"), child, task(Q, "Other")];
        store.merge_snapshot(rows).unwrap();
    }
    edit(&service, C, |t| t.title = "Edited".to_string()).await;
    edit(&service, P, |t| t.is_completed = true).await;
    edit(&service, Q, |t| t.title = "Edited".to_string()).await;
    let status = StatusCode::INTERNAL_SERVER_ERROR;
    let refusals = HashMap::from([(P.to_string(), status)]);
    remote.upsert_statuses.lock().unwrap().extend(refusals);
    let (tx, _rx) = mpsc::channel(8);

    let tally = service.push_changes(&tx).await.unwrap();
    assert_eq!((tally.synced, tally.failed, tally.waiting), (1, 1, 1));

    remote.upsert_statuses.lock().unwrap().clear();
    remote.attempts.lock().unwrap().clear();
    service.push_changes(&tx).await.unwrap();
    assert_eq!(*remote.attempts.lock().unwrap(), [P, C]);
}

/// A synced parent that was completed and its edited open subtask, the
/// parent's push answered with `status`.
async fn failing_parent(status: StatusCode) -> (Arc<MockRemote>, SyncService, TempDir) {
    let remote = Arc::new(MockRemote::default());
    let (service, tmp) = harness(remote.clone());
    let child = Task {
        parent_id: Some(P.to_string()),
        ..task(C, "Child")
    };
    let rows = vec![task(P, "Parent"), child];
    service.store.lock().await.merge_snapshot(rows).unwrap();
    edit(&service, P, |t| t.is_completed = true).await;
    edit(&service, C, |t| t.title = "Edited".to_string()).await;
    let answers = HashMap::from([(P.to_string(), status)]);
    remote.upsert_statuses.lock().unwrap().extend(answers);
    (remote, service, tmp)
}

/// Run passes until the subtask is sent; the requests about the parent by then.
async fn parent_requests_before_child(
    remote: &MockRemote,
    service: &SyncService,
    passes: usize,
) -> Option<usize> {
    let (tx, _rx) = mpsc::channel(512);
    for _ in 0..passes {
        service.push_changes(&tx).await.unwrap();
        let attempts = remote.attempts.lock().unwrap();
        if let Some(at) = attempts.iter().position(|id| id == C) {
            return Some(at);
        }
    }
    None
}

/// After three errors the next pass sends both, the parent first; after five
/// timeouts the parent sits passes out and the subtask goes without it.
#[tokio::test]
async fn a_subtask_stops_waiting_for_a_parent_that_keeps_failing() {
    for (status, wanted) in [(403, 4), (404, 4), (409, 4), (413, 4), (500, 4), (504, 5)] {
        let (remote, service, _tmp) = failing_parent(StatusCode::from_u16(status).unwrap()).await;
        let requests = parent_requests_before_child(&remote, &service, 60).await;
        assert_eq!(requests, Some(wanted), "{status}");
    }
}

#[tokio::test]
async fn an_outage_of_everything_never_ends_the_wait() {
    for status in [429, 502, 503] {
        let (remote, service, _tmp) = failing_parent(StatusCode::from_u16(status).unwrap()).await;
        let requests = parent_requests_before_child(&remote, &service, 30).await;
        assert_eq!(requests, None, "{status}");

        remote.upsert_statuses.lock().unwrap().clear();
        remote.attempts.lock().unwrap().clear();
        let requests = parent_requests_before_child(&remote, &service, 1).await;
        assert_eq!(requests, Some(1), "{status}");
    }
}

#[tokio::test]
async fn an_edit_of_the_parent_starts_the_wait_again() {
    let (remote, service, _tmp) = failing_parent(StatusCode::INTERNAL_SERVER_ERROR).await;
    let sent = parent_requests_before_child(&remote, &service, 2).await;
    assert_eq!(sent, None);
    edit(&service, P, |t| t.title = "Parent, edited".to_string()).await;
    let requests = parent_requests_before_child(&remote, &service, 60).await;
    assert_eq!(requests, Some(2 + 4));
}

/// Errors on every row: the parent still goes first once they end.
#[tokio::test]
async fn a_parent_given_up_on_still_goes_before_its_subtask() {
    let status = StatusCode::INTERNAL_SERVER_ERROR;
    let (remote, service, _tmp) = failing_parent(status).await;
    let answers = HashMap::from([(C.to_string(), status)]);
    remote.upsert_statuses.lock().unwrap().extend(answers);
    let (tx, _rx) = mpsc::channel(512);
    for _ in 0..10 {
        service.push_changes(&tx).await.unwrap();
    }
    remote.upsert_statuses.lock().unwrap().clear();
    remote.attempts.lock().unwrap().clear();
    service.push_changes(&tx).await.unwrap();
    assert_eq!(*remote.attempts.lock().unwrap(), [P, C]);
}
