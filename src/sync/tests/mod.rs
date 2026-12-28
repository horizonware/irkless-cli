//! `SyncService` tests against a mock `RemoteSyncApi` and a real on-disk
//! `Store` (moved out of `mod.rs` for its size budget).

use super::*;
use crate::api::wire::SyncData;
use crate::core::sync_metadata::{SyncState, WithSync};
use crate::models::{Collection, Plan, Tag, Task};
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, Ordering};
use tempfile::TempDir;

mod account;
mod accounts;
mod cut_off;
mod data_generation;
mod failing_kinds;
mod new_tags;
mod outages;
mod push_gate;
mod quitting;
mod recovery;
mod refused;
mod replayed_tags;
mod session;
mod store_current;
mod store_shape;
mod subtask_order;
mod two_processes;
mod undo;
mod undo_property;

#[derive(Default)]
struct MockRemote {
    etag: StdMutex<Option<String>>,
    trash_retention_days: StdMutex<Option<u32>>,
    rank_epoch: StdMutex<Option<char>>,
    data_generation: StdMutex<Option<u64>>,
    sync_data: StdMutex<SyncData>,
    /// Delta replies given before `sync_data`; `None` fails as if offline.
    delta_pages: StdMutex<std::collections::VecDeque<Option<SyncData>>>,
    full_snapshot: StdMutex<SyncData>,
    full_fetches: StdMutex<usize>,
    fetch_since: StdMutex<Vec<String>>,
    upserts: StdMutex<Vec<(EntityKind, String, UpsertPayload)>>,
    /// Response body per upserted id (the server's stored copy).
    upsert_responses: StdMutex<std::collections::HashMap<String, serde_json::Value>>,
    /// When set, every upsert fails.
    upsert_fails: StdMutex<bool>,
    /// Ids whose upsert the server refuses with a 400.
    upsert_rejects: StdMutex<Vec<String>>,
    /// Status answered per upserted id, for anything but that 400.
    upsert_statuses: StdMutex<std::collections::HashMap<String, reqwest::StatusCode>>,
    /// When set, an upsert never answers.
    upsert_hangs: StdMutex<bool>,
    /// Ids whose upsert never answers.
    upsert_hangs_for: StdMutex<Vec<String>>,
    /// The id of every upsert request, whatever came of it.
    attempts: StdMutex<Vec<String>>,
    /// A request is renewing the sign-in.
    refreshing: AtomicBool,
    /// Upserts that never answered.
    upsert_hung: StdMutex<usize>,
    /// When set, the full snapshot fails as if offline.
    full_offline: StdMutex<bool>,
    /// Refused upsert attempts.
    rejected_attempts: StdMutex<usize>,
    deletes: StdMutex<Vec<(EntityKind, String)>>,
    /// Runs inside every upsert, before it returns: a local write that
    /// lands while the row's push is in flight.
    during_upsert: StdMutex<Option<Box<dyn Fn() + Send>>>,
    /// When set, every upsert answers 402 with this body (the write gate).
    upsert_payment_required: StdMutex<Option<String>>,
    /// When set, the status probe answers a bodyless 402 (a locked account).
    status_payment_required: StdMutex<bool>,
    /// When set, the status probe fails as if offline.
    status_offline: StdMutex<bool>,
    /// When set, the status probe is refused: no session.
    signed_out: StdMutex<bool>,
    /// When set, the delta pull fails as if offline.
    delta_offline: StdMutex<bool>,
    status_probes: StdMutex<usize>,
    /// What `GET /users/me/billing` reports; `None` = no standing in it.
    billing: StdMutex<Option<crate::core::account::AccountStanding>>,
    billing_reads: StdMutex<usize>,
}

impl MockRemote {
    /// Whether a task carries a tag the server was never sent and never sent
    /// itself; it refuses the task then.
    fn names_unknown_tag(&self, data: &UpsertPayload) -> bool {
        let UpsertPayload::Task(task) = data else {
            return false;
        };
        let sent = self.upserts.lock().unwrap();
        let has = |id: &String| {
            sent.iter()
                .any(|(kind, sent, _)| *kind == EntityKind::Tags && sent == id)
                || [&self.full_snapshot, &self.sync_data]
                    .iter()
                    .any(|pulled| pulled.lock().unwrap().tags.iter().any(|t| t.id == *id))
        };
        !task.tag_ids.iter().all(has)
    }
}

fn payment_required(operation: &str, body: &str) -> anyhow::Error {
    anyhow::Error::new(crate::api::HttpStatusError {
        operation: operation.to_string(),
        status: reqwest::StatusCode::PAYMENT_REQUIRED,
        body: body.to_string(),
    })
}

const TASK_ID: &str = "11111111-1111-4111-8111-111111111111";

#[async_trait::async_trait]
impl RemoteSyncApi for MockRemote {
    fn is_refreshing(&self) -> bool {
        self.refreshing.load(Ordering::Relaxed)
    }

    async fn check_sync_status(&self) -> Result<SyncStatusProbe> {
        *self.status_probes.lock().unwrap() += 1;
        if *self.status_payment_required.lock().unwrap() {
            return Err(payment_required("Sync status check", ""));
        }
        if *self.signed_out.lock().unwrap() {
            return Err(crate::api::HttpStatusError {
                operation: "Sync status check".to_string(),
                status: reqwest::StatusCode::UNAUTHORIZED,
                body: String::new(),
            }
            .into());
        }
        if *self.status_offline.lock().unwrap() {
            anyhow::bail!("offline");
        }
        Ok(SyncStatusProbe {
            etag: self.etag.lock().unwrap().clone(),
            trash_retention_days: *self.trash_retention_days.lock().unwrap(),
            rank_epoch: *self.rank_epoch.lock().unwrap(),
            data_generation: *self.data_generation.lock().unwrap(),
        })
    }

    async fn fetch_changes_since(&self, since: &str) -> Result<SyncData> {
        self.fetch_since.lock().unwrap().push(since.to_string());
        if *self.delta_offline.lock().unwrap() {
            anyhow::bail!("offline");
        }
        if let Some(page) = self.delta_pages.lock().unwrap().pop_front() {
            return page.ok_or_else(|| anyhow::anyhow!("offline"));
        }
        Ok(self.sync_data.lock().unwrap().clone())
    }

    async fn fetch_full_snapshot(&self) -> Result<SyncData> {
        *self.full_fetches.lock().unwrap() += 1;
        if *self.full_offline.lock().unwrap() {
            anyhow::bail!("offline");
        }
        Ok(self.full_snapshot.lock().unwrap().clone())
    }

    async fn fetch_account_standing(
        &self,
    ) -> Result<Option<crate::core::account::AccountStanding>> {
        *self.billing_reads.lock().unwrap() += 1;
        Ok(self.billing.lock().unwrap().clone())
    }

    async fn delete_entity(&self, kind: EntityKind, id: &str) -> Result<()> {
        self.deletes.lock().unwrap().push((kind, id.to_string()));
        Ok(())
    }

    async fn upsert_entity(
        &self,
        kind: EntityKind,
        id: &str,
        data: UpsertPayload,
    ) -> Result<Option<serde_json::Value>> {
        self.attempts.lock().unwrap().push(id.to_string());
        let hangs = self
            .upsert_hangs_for
            .lock()
            .unwrap()
            .iter()
            .any(|h| h == id);
        if hangs || *self.upsert_hangs.lock().unwrap() {
            *self.upsert_hung.lock().unwrap() += 1;
            std::future::pending::<()>().await;
        }
        if *self.upsert_fails.lock().unwrap() {
            anyhow::bail!("offline");
        }
        if let Some(body) = self.upsert_payment_required.lock().unwrap().as_ref() {
            *self.rejected_attempts.lock().unwrap() += 1;
            return Err(payment_required(
                &format!("upsert {}/{id}", kind.as_api_path()),
                body,
            ));
        }
        if self.upsert_rejects.lock().unwrap().iter().any(|r| r == id) {
            *self.rejected_attempts.lock().unwrap() += 1;
            return Err(anyhow::Error::new(crate::api::HttpStatusError {
                operation: format!("upsert {}/{id}", kind.as_api_path()),
                status: reqwest::StatusCode::BAD_REQUEST,
                body: "Referenced taskIds not found".to_string(),
            }));
        }
        if self.names_unknown_tag(&data) {
            *self.rejected_attempts.lock().unwrap() += 1;
            return Err(anyhow::Error::new(crate::api::HttpStatusError {
                operation: format!("upsert {}/{id}", kind.as_api_path()),
                status: reqwest::StatusCode::BAD_REQUEST,
                body: r#"{"detail":"Referenced tagIds not found"}"#.to_string(),
            }));
        }
        let status = self.upsert_statuses.lock().unwrap().get(id).copied();
        if let Some(write) = self.during_upsert.lock().unwrap().as_ref() {
            write();
        }
        if let Some(status) = status {
            return Err(anyhow::Error::new(crate::api::HttpStatusError {
                operation: format!("upsert {}/{id}", kind.as_api_path()),
                status,
                body: r#"{"detail":"Refused for a test"}"#.to_string(),
            }));
        }
        self.upserts
            .lock()
            .unwrap()
            .push((kind, id.to_string(), data));
        let response = self.upsert_responses.lock().unwrap().get(id).cloned();
        Ok(response)
    }
}

fn task(id: &str, title: &str) -> Task {
    Task {
        id: id.to_string(),
        title: title.to_string(),
        is_in_inbox: true,
        ..Default::default()
    }
}

fn harness(remote: Arc<dyn RemoteSyncApi>) -> (SyncService, TempDir) {
    let tmp = TempDir::new().unwrap();
    let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
    (SyncService::new(Arc::new(Mutex::new(store)), remote), tmp)
}

#[tokio::test]
async fn etag_check_reports_change_without_advancing_cursor() {
    let remote = Arc::new(MockRemote::default());
    *remote.etag.lock().unwrap() = Some("server-v2".to_string());
    let (mut service, _tmp) = harness(remote);
    service.last_etag = Some("server-v1".to_string());

    let changed = service.check_for_changes().await.unwrap();

    assert_eq!(changed.as_deref(), Some("server-v2"));
    assert_eq!(
        service.last_etag.as_deref(),
        Some("server-v1"),
        "ETag advances only after fetch_and_merge succeeds"
    );
}

#[tokio::test]
async fn retention_header_is_persisted_and_handed_to_the_store() {
    let remote = Arc::new(MockRemote::default());
    *remote.etag.lock().unwrap() = Some("v1".to_string());
    *remote.trash_retention_days.lock().unwrap() = Some(14);
    let (mut service, _tmp) = harness(remote.clone());

    service.check_for_changes().await.unwrap();

    assert_eq!(service.trash_retention_days, Some(14));
    let store = service.store.lock().await;
    assert_eq!(store.trash_retention_days(), 14);
    assert_eq!(
        store.load_sync_state().unwrap().trash_retention_days,
        Some(14)
    );
    drop(store);

    // Absent header leaves the adopted value alone.
    *remote.trash_retention_days.lock().unwrap() = None;
    service.check_for_changes().await.unwrap();
    assert_eq!(service.trash_retention_days, Some(14));
}

#[tokio::test]
async fn fetch_and_merge_persists_etag_and_notifies_when_delta_has_changes() {
    let remote = Arc::new(MockRemote::default());
    *remote.sync_data.lock().unwrap() = SyncData {
        tasks: vec![task(TASK_ID, "From server")],
        server_time: Some("2026-05-20T08:00:00Z".to_string()),
        ..Default::default()
    };
    let remote_for_assert = Arc::clone(&remote);
    let (mut service, tmp) = harness(remote);
    service.last_sync_time = Some("2026-05-19T08:00:00Z".to_string());
    let (event_tx, mut event_rx) = mpsc::channel(4);

    service
        .fetch_and_merge(&event_tx, Some("server-v2".to_string()))
        .await
        .unwrap();

    assert_eq!(
        remote_for_assert.fetch_since.lock().unwrap().as_slice(),
        ["2026-05-19T08:00:00Z"]
    );
    assert!(matches!(
        event_rx.try_recv(),
        Ok(SyncEvent::ServerDataUpdated)
    ));

    let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
    let workspace = store.load_workspace().unwrap();
    assert_eq!(workspace.tasks[0].title, "From server");

    let persisted = store.load_sync_state().unwrap();
    assert_eq!(persisted.last_etag.as_deref(), Some("server-v2"));
    assert_eq!(
        persisted.last_sync_time.as_deref(),
        Some("2026-05-20T08:00:00Z")
    );
}

#[tokio::test]
async fn push_changes_upserts_dirty_task_and_marks_it_synced() {
    let remote = Arc::new(MockRemote::default());
    let remote_for_assert = Arc::clone(&remote);
    let (service, tmp) = harness(remote);
    {
        let store = service.store.lock().await;
        store.add_entity(task(TASK_ID, "Local")).unwrap();
    }
    let (event_tx, mut event_rx) = mpsc::channel(4);

    service.push_changes(&event_tx).await.unwrap();

    let upserts = remote_for_assert.upserts.lock().unwrap();
    assert_eq!(upserts.len(), 1);
    assert_eq!(upserts[0].0, EntityKind::Tasks);
    assert_eq!(upserts[0].1, TASK_ID);
    let body = serde_json::to_value(&upserts[0].2).unwrap();
    assert_eq!(body["title"], "Local");
    drop(upserts);

    assert!(matches!(
        event_rx.try_recv(),
        Ok(SyncEvent::PushComplete {
            synced: 1,
            failed: 0,
            ..
        })
    ));

    let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
    let dirty: Vec<WithSync<Task>> = store.get_needing_sync().unwrap();
    assert!(dirty.is_empty());
}

/// Push the writes of one `complete_parent` outcome, recorded against a
/// synced parent that sits first in the store file; returns the order of
/// the task requests the server saw.
async fn push_order_after(choice: crate::core::commands::ParentCompletion) -> Vec<String> {
    const PARENT: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    const DONE_KID: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    const OPEN_KID: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let kid = |id: &str, order: &str, done: bool| Task {
        parent_id: Some(PARENT.to_string()),
        is_completed: done,
        is_in_inbox: false,
        ..ranked(id, order)
    };
    let mut tasks = vec![
        ranked(PARENT, "0|h"),
        kid(DONE_KID, "0|i", true),
        kid(OPEN_KID, "0|j", false),
    ];
    {
        let store = service.store.lock().await;
        for t in &tasks {
            store.add_entity(t.clone()).unwrap();
            store.mark_synced::<Task>(&t.id).unwrap();
        }
        let changes = crate::core::commands::complete_parent(
            &mut tasks,
            PARENT,
            &choice,
            "2026-09-14T12:00:00Z",
        );
        for t in &changes.updated_tasks {
            let next = t.clone();
            store.update_entity::<Task>(&t.id, |s| *s = next).unwrap();
        }
    }
    let (event_tx, _event_rx) = mpsc::channel(4);
    service.push_changes(&event_tx).await.unwrap();
    let upserts = remote.upserts.lock().unwrap();
    upserts
        .iter()
        .map(|(_, id, _)| match id.as_str() {
            PARENT => "parent",
            OPEN_KID => "open kid",
            _ => "other",
        })
        .map(str::to_string)
        .collect()
}

/// The server completes every subtask still attached when the parent's
/// completion arrives, so one that moved out goes first.
#[tokio::test]
async fn moved_subtasks_are_pushed_before_the_parent_completion() {
    use crate::core::commands::ParentCompletion;
    use crate::core::gtd::GtdStatus;
    let choice = ParentCompletion::MoveOpenOut(GtdStatus::Anytime);
    assert_eq!(push_order_after(choice).await, ["open kid", "parent"]);
}

/// A trashed subtask is still attached: sent first, it would be completed too.
#[tokio::test]
async fn trashed_subtasks_are_pushed_after_the_parent_completion() {
    let choice = crate::core::commands::ParentCompletion::TrashOpen {
        batch_id: "dddddddd-dddd-4ddd-8ddd-dddddddddddd".to_string(),
    };
    assert_eq!(push_order_after(choice).await, ["parent", "open kid"]);
}

/// "Complete all" writes the parent first, so the server's cascade
/// stamps the children in the parent's own flush.
#[tokio::test]
async fn complete_all_pushes_the_parent_first() {
    let order = push_order_after(crate::core::commands::ParentCompletion::CompleteAll).await;
    assert_eq!(order, ["parent", "open kid"]);
}

const COLLECTION_ID: &str = "33333333-3333-4333-8333-333333333333";

#[tokio::test]
async fn push_changes_upserts_dirty_collection_and_marks_it_synced() {
    let remote = Arc::new(MockRemote::default());
    let remote_for_assert = Arc::clone(&remote);
    let (service, tmp) = harness(remote);
    {
        let store = service.store.lock().await;
        let collection = Collection {
            id: COLLECTION_ID.to_string(),
            name: "Deep Work".to_string(),
            icon: Some("folder".to_string()),
            match_logic: Some("all".to_string()),
            filter_rules: Some(serde_json::json!({"rules": [
                {"field": "flagged", "operator": "equals", "value": true}
            ]})),
            sort_order: 1,
            ..Default::default()
        };
        store.add_entity(collection).unwrap();
    }
    let (event_tx, _event_rx) = mpsc::channel(4);

    service.push_changes(&event_tx).await.unwrap();

    let upserts = remote_for_assert.upserts.lock().unwrap();
    assert_eq!(upserts.len(), 1);
    assert_eq!(upserts[0].0, EntityKind::Collections);
    assert_eq!(upserts[0].1, COLLECTION_ID);
    let body = serde_json::to_value(&upserts[0].2).unwrap();
    assert_eq!(body["name"], "Deep Work");
    assert_eq!(body["matchLogic"], "all");
    assert_eq!(body["filterRules"]["rules"][0]["field"], "flagged");
    assert!(body.get("id").is_none());
    drop(upserts);

    let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
    let dirty: Vec<WithSync<Collection>> = store.get_needing_sync().unwrap();
    assert!(dirty.is_empty());
}

#[tokio::test]
async fn push_changes_skips_collection_with_invalid_rules() {
    let remote = Arc::new(MockRemote::default());
    let remote_for_assert = Arc::clone(&remote);
    let (service, _tmp) = harness(remote);
    {
        let store = service.store.lock().await;
        let collection = Collection {
            id: COLLECTION_ID.to_string(),
            name: "Broken".to_string(),
            filter_rules: Some(serde_json::json!({"rules": [
                {"field": "bogus", "operator": "equals", "value": true}
            ]})),
            ..Default::default()
        };
        store.add_entity(collection).unwrap();
    }
    let (event_tx, _event_rx) = mpsc::channel(4);

    service.push_changes(&event_tx).await.unwrap();

    assert!(remote_for_assert.upserts.lock().unwrap().is_empty());
}

// ── Rank contract: adopt push responses, rank epoch resync ──────────

const TASK_ID_2: &str = "22222222-2222-4222-8222-222222222222";

fn ranked(id: &str, order: &str) -> Task {
    Task {
        order: Some(order.to_string()),
        ..task(id, id)
    }
}

/// A stored task and whether it still needs a push.
struct StoredTask {
    entity: Task,
    dirty: bool,
}

impl StoredTask {
    fn needs_sync(&self) -> bool {
        self.dirty
    }
}

async fn store_task(service: &SyncService, id: &str) -> Option<StoredTask> {
    let store = service.store.lock().await;
    let entity = store
        .load_workspace()
        .unwrap()
        .tasks
        .into_iter()
        .find(|t| t.id == id)?;
    let dirty = store
        .get_needing_sync::<Task>()
        .unwrap()
        .iter()
        .any(|t| t.entity.id == id);
    Some(StoredTask { entity, dirty })
}

/// Spec scenario "Server repairs a duplicate".
#[tokio::test]
async fn push_adopts_the_rank_the_server_stored() {
    let remote = Arc::new(MockRemote::default());
    let mut stored = serde_json::to_value(ranked(TASK_ID, "0|m")).unwrap();
    stored["order"] = serde_json::json!("0|m5");
    stored["@id"] = serde_json::json!(format!("/api/tasks/{TASK_ID}"));
    remote
        .upsert_responses
        .lock()
        .unwrap()
        .insert(TASK_ID.to_string(), stored);
    let (service, _tmp) = harness(remote);
    service
        .store
        .lock()
        .await
        .add_entity(ranked(TASK_ID, "0|m"))
        .unwrap();
    let (event_tx, _event_rx) = mpsc::channel(4);

    service.push_changes(&event_tx).await.unwrap();

    let row = store_task(&service, TASK_ID).await.unwrap();
    assert_eq!(
        row.entity.order.as_deref(),
        Some("0|m5"),
        "server rank adopted"
    );
    assert!(!row.needs_sync(), "adopted row is synced");
}

#[tokio::test]
async fn push_without_an_adoptable_response_just_marks_synced() {
    let remote = Arc::new(MockRemote::default());
    remote
        .upsert_responses
        .lock()
        .unwrap()
        .insert(TASK_ID.to_string(), serde_json::json!({"unexpected": true}));
    let (service, _tmp) = harness(remote);
    service
        .store
        .lock()
        .await
        .add_entity(ranked(TASK_ID, "0|m"))
        .unwrap();
    let (event_tx, _event_rx) = mpsc::channel(4);

    service.push_changes(&event_tx).await.unwrap();

    let row = store_task(&service, TASK_ID).await.unwrap();
    assert_eq!(row.entity.order.as_deref(), Some("0|m"));
    assert!(!row.needs_sync());
}

#[tokio::test]
async fn first_reported_rank_epoch_is_remembered_without_a_resync() {
    let remote = Arc::new(MockRemote::default());
    *remote.rank_epoch.lock().unwrap() = Some('0');
    let (mut service, _tmp) = harness(remote.clone());
    let (event_tx, _event_rx) = mpsc::channel(4);

    service.sync_cycle(&event_tx).await;

    assert_eq!(service.rank_epoch, Some('0'));
    assert_eq!(service.pending_epoch, None);
    assert_eq!(*remote.full_fetches.lock().unwrap(), 0, "no resync");
    let state = service.store.lock().await.load_sync_state().unwrap();
    assert_eq!(state.rank_epoch.as_deref(), Some("0"), "epoch persisted");
}

/// Spec scenario "Rebalanced while the CLI is running".
#[tokio::test]
async fn a_new_rank_epoch_pushes_pending_changes_then_loads_a_full_snapshot() {
    let remote = Arc::new(MockRemote::default());
    *remote.rank_epoch.lock().unwrap() = Some('1');
    *remote.etag.lock().unwrap() = Some("after-rebalance".to_string());
    // The rebalanced server state: same order, bucket 1.
    remote.full_snapshot.lock().unwrap().tasks =
        vec![ranked(TASK_ID, "1|hz"), ranked(TASK_ID_2, "1|hz1")];
    remote.full_snapshot.lock().unwrap().server_time = Some("2026-09-11T10:00:00Z".into());
    let (mut service, _tmp) = harness(remote.clone());
    service.rank_epoch = Some('0');
    {
        let store = service.store.lock().await;
        store.merge_snapshot(vec![ranked(TASK_ID, "0|a")]).unwrap();
        // An unpushed local edit made before the CLI saw the rebalance.
        store.add_entity(ranked(TASK_ID_2, "0|b")).unwrap();
    }
    let gate = RankGate::new();
    service = service.with_rank_gate(gate.clone());
    let (event_tx, mut event_rx) = mpsc::channel(8);

    service.sync_cycle(&event_tx).await;

    let pushed = remote
        .upserts
        .lock()
        .unwrap()
        .iter()
        .any(|(_, id, _)| id == TASK_ID_2);
    assert!(pushed, "pending change pushed before the snapshot");
    assert_eq!(
        *remote.full_fetches.lock().unwrap(),
        1,
        "full snapshot loaded"
    );
    assert_eq!(service.rank_epoch, Some('1'));
    assert_eq!(service.pending_epoch, None);
    assert!(!gate.is_frozen(), "gate released after the resync");
    let first = store_task(&service, TASK_ID).await.unwrap();
    let second = store_task(&service, TASK_ID_2).await.unwrap();
    assert_eq!(first.entity.order.as_deref(), Some("1|hz"));
    assert_eq!(second.entity.order.as_deref(), Some("1|hz1"));
    assert!(
        crate::core::rank::compare_by_rank(&first.entity, &second.entity).is_lt(),
        "same order as before the rebalance"
    );
    let state = service.store.lock().await.load_sync_state().unwrap();
    assert_eq!(state.rank_epoch.as_deref(), Some("1"));
    assert_eq!(state.last_etag.as_deref(), Some("after-rebalance"));
    let mut saw_update = false;
    while let Ok(event) = event_rx.try_recv() {
        saw_update |= matches!(event, SyncEvent::ServerDataUpdated);
    }
    assert!(saw_update, "TUI told to reload");
}

/// Spec scenario "Push fails during resync".
#[tokio::test]
async fn a_failed_push_defers_the_resync_and_keeps_local_data() {
    let remote = Arc::new(MockRemote::default());
    *remote.rank_epoch.lock().unwrap() = Some('1');
    *remote.upsert_fails.lock().unwrap() = true;
    remote.full_snapshot.lock().unwrap().tasks = vec![ranked(TASK_ID, "1|hz")];
    let (mut service, _tmp) = harness(remote.clone());
    service.rank_epoch = Some('0');
    service
        .store
        .lock()
        .await
        .add_entity(ranked(TASK_ID, "0|b"))
        .unwrap();
    let (event_tx, _event_rx) = mpsc::channel(8);

    service.sync_cycle(&event_tx).await;

    assert_eq!(*remote.full_fetches.lock().unwrap(), 0, "no snapshot");
    assert_eq!(service.rank_epoch, Some('0'), "epoch not advanced");
    assert_eq!(service.pending_epoch, Some('1'), "retried next poll");
    let row = store_task(&service, TASK_ID).await.unwrap();
    assert_eq!(row.entity.order.as_deref(), Some("0|b"), "local data kept");
    assert!(row.needs_sync(), "edit still pending");

    // Back online: the next cycle completes the resync.
    *remote.upsert_fails.lock().unwrap() = false;
    service.sync_cycle(&event_tx).await;
    assert_eq!(*remote.full_fetches.lock().unwrap(), 1);
    assert_eq!(service.rank_epoch, Some('1'));
}

#[tokio::test]
async fn a_delta_from_another_bucket_triggers_the_resync() {
    let remote = Arc::new(MockRemote::default());
    *remote.etag.lock().unwrap() = Some("v2".to_string());
    remote.sync_data.lock().unwrap().tasks = vec![ranked(TASK_ID, "1|hz")];
    remote.full_snapshot.lock().unwrap().tasks = vec![ranked(TASK_ID, "1|hz")];
    let (mut service, _tmp) = harness(remote.clone());
    service.rank_epoch = Some('0');
    let (event_tx, _event_rx) = mpsc::channel(8);

    service.sync_cycle(&event_tx).await;

    assert_eq!(
        *remote.full_fetches.lock().unwrap(),
        1,
        "resynced, not merged"
    );
    assert_eq!(service.rank_epoch, Some('1'));
}

/// Install a local write that runs while the push is in flight. The push
/// loop does not hold the store lock across the request.
fn write_during_push(
    remote: &MockRemote,
    service: &SyncService,
    write: impl Fn(&Store) + Send + 'static,
) {
    let store = service.store.clone();
    *remote.during_upsert.lock().unwrap() = Some(Box::new(move || {
        write(
            &store
                .try_lock()
                .expect("push holds no store lock mid-request"),
        );
    }));
}

fn pending_state(store: &Store, id: &str) -> Option<SyncState> {
    store
        .get_needing_sync::<Task>()
        .unwrap()
        .into_iter()
        .find(|t| t.entity.id == id)
        .map(|t| t.sync.sync_state)
}

#[tokio::test]
async fn a_new_row_deleted_during_its_first_push_is_deleted_on_the_server() {
    // e.g. undo of a create while the create is still being pushed.
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    service
        .store
        .lock()
        .await
        .add_entity(ranked(TASK_ID, "0|m"))
        .unwrap();
    write_during_push(&remote, &service, |store| {
        store.mark_deleted::<Task>(TASK_ID).unwrap();
    });
    let (event_tx, _event_rx) = mpsc::channel(4);

    service.push_changes(&event_tx).await.unwrap();
    *remote.during_upsert.lock().unwrap() = None;
    service.push_changes(&event_tx).await.unwrap();

    assert_eq!(
        remote.deletes.lock().unwrap().as_slice(),
        &[(EntityKind::Tasks, TASK_ID.to_string())],
        "the server copy the push created is deleted"
    );
    assert!(store_task(&service, TASK_ID).await.is_none());
}

#[tokio::test]
async fn a_delete_made_during_an_adopted_push_is_not_overwritten() {
    let remote = Arc::new(MockRemote::default());
    let mut stored = serde_json::to_value(ranked(TASK_ID, "0|m")).unwrap();
    stored["@id"] = serde_json::json!(format!("/api/tasks/{TASK_ID}"));
    remote
        .upsert_responses
        .lock()
        .unwrap()
        .insert(TASK_ID.to_string(), stored);
    let (service, _tmp) = harness(remote.clone());
    {
        let store = service.store.lock().await;
        store.add_entity(ranked(TASK_ID, "0|m")).unwrap();
        store.mark_synced::<Task>(TASK_ID).unwrap();
        store
            .update_entity::<Task>(TASK_ID, |t| t.title = "Edited".into())
            .unwrap();
    }
    write_during_push(&remote, &service, |store| {
        store.mark_deleted::<Task>(TASK_ID).unwrap();
    });
    let (event_tx, _event_rx) = mpsc::channel(4);

    service.push_changes(&event_tx).await.unwrap();

    let state = pending_state(&*service.store.lock().await, TASK_ID);
    assert_eq!(state, Some(SyncState::Deleted), "delete still pending");
}

#[tokio::test]
async fn an_edit_made_during_a_push_with_no_adoptable_response_stays_dirty() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    service
        .store
        .lock()
        .await
        .add_entity(ranked(TASK_ID, "0|m"))
        .unwrap();
    write_during_push(&remote, &service, |store| {
        store
            .update_entity::<Task>(TASK_ID, |t| t.title = "Edited".into())
            .unwrap();
    });
    let (event_tx, _event_rx) = mpsc::channel(4);

    service.push_changes(&event_tx).await.unwrap();

    let row = store_task(&service, TASK_ID).await.unwrap();
    assert_eq!(row.entity.title, "Edited");
    assert!(row.dirty, "the mid-push edit is pushed next cycle");
}

// -- Plans (`cli-plans` D1, D3) ---------------------------------------------
