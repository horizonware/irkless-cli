//! Writes the server refuses: nothing the user wrote is destroyed.

use super::*;
use reqwest::StatusCode;

const TAG_ID: &str = "22222222-2222-4222-8222-222222222222";
const PLAN_ID: &str = "33333333-3333-4333-8333-333333333333";

fn tag(name: &str) -> Tag {
    Tag {
        id: TAG_ID.to_string(),
        name: name.to_string(),
        ..Default::default()
    }
}

fn plan(name: &str) -> Plan {
    Plan {
        id: PLAN_ID.to_string(),
        name: name.to_string(),
        ..Default::default()
    }
}

fn refuse(remote: &MockRemote, id: &str, status: StatusCode) {
    remote
        .upsert_statuses
        .lock()
        .unwrap()
        .insert(id.to_string(), status);
}

/// The set-aside records, parsed.
async fn set_aside(service: &SyncService) -> Vec<serde_json::Value> {
    let path = service.store.lock().await.set_aside_path();
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// The set-aside and tag-refusal notices sent so far.
fn notices(rx: &mut mpsc::Receiver<SyncEvent>) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let SyncEvent::SetAside(text) | SyncEvent::TagRejected(text) = event {
            out.push(text);
        }
    }
    out
}

/// A synced tag renamed locally, whose push answers `status`.
async fn renamed_tag(remote: &Arc<MockRemote>, status: StatusCode) -> (SyncService, TempDir) {
    let (service, tmp) = harness(remote.clone());
    {
        let store = service.store.lock().await;
        store.merge_snapshot(vec![tag("Errands")]).unwrap();
        store
            .update_entity::<Tag>(TAG_ID, |t| t.name = "Calls".to_string())
            .unwrap();
    }
    remote.full_snapshot.lock().unwrap().tags = vec![tag("Errands")];
    refuse(remote, TAG_ID, status);
    (service, tmp)
}

#[tokio::test]
async fn a_refused_tag_edit_is_set_aside_and_the_server_copy_restored() {
    for status in [StatusCode::BAD_REQUEST, StatusCode::UNPROCESSABLE_ENTITY] {
        let remote = Arc::new(MockRemote::default());
        let (mut service, _tmp) = renamed_tag(&remote, status).await;
        let (tx, mut rx) = mpsc::channel(16);

        service.sync_cycle(&tx).await;
        service.sync_cycle(&tx).await;

        let records = set_aside(&service).await;
        assert_eq!(records.len(), 1, "{status}");
        assert_eq!(records[0]["kind"], "tags");
        assert_eq!(records[0]["row"]["name"], "Calls");
        assert_eq!(
            records[0]["reason"],
            "refused by the server: Refused for a test"
        );
        let tags = service.store.lock().await.load_workspace().unwrap().tags;
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].name, "Errands");
        assert_eq!(notices(&mut rx), ["Refused for a test"], "told once");
    }
}

#[tokio::test]
async fn a_refused_plan_edit_is_set_aside_and_reported_once() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) = harness(remote.clone());
    service.plans_enabled = true;
    {
        let store = service.store.lock().await;
        store.merge_plans_snapshot(vec![plan("Weekend")]).unwrap();
        store
            .update_entity::<Plan>(PLAN_ID, |p| p.name = "Holiday".to_string())
            .unwrap();
    }
    remote.full_snapshot.lock().unwrap().plans = Some(vec![plan("Weekend")]);
    refuse(&remote, PLAN_ID, StatusCode::BAD_REQUEST);
    let (tx, mut rx) = mpsc::channel(16);

    service.sync_cycle(&tx).await;
    service.sync_cycle(&tx).await;

    assert_eq!(set_aside(&service).await[0]["row"]["name"], "Holiday");
    let notices = notices(&mut rx);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("set_aside.jsonl"), "{notices:?}");
}

/// The connection that cut the write short may fail the re-pull too: the
/// server's copy still comes back once a snapshot can be fetched.
#[tokio::test]
async fn a_failed_re_pull_is_retried_until_the_server_copy_is_back() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) = renamed_tag(&remote, StatusCode::BAD_REQUEST).await;
    *remote.full_offline.lock().unwrap() = true;
    let (tx, _rx) = mpsc::channel(32);

    service.sync_cycle(&tx).await;
    assert!(
        service
            .store
            .lock()
            .await
            .load_workspace()
            .unwrap()
            .tags
            .is_empty()
    );

    *remote.full_offline.lock().unwrap() = false;
    service.sync_cycle(&tx).await;

    let tags = service.store.lock().await.load_workspace().unwrap().tags;
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].name, "Errands");
}

#[tokio::test]
async fn an_edit_made_while_the_refused_push_ran_stays_in_the_store() {
    let remote = Arc::new(MockRemote::default());
    let (service, tmp) = renamed_tag(&remote, StatusCode::BAD_REQUEST).await;
    let dir = tmp.path().to_path_buf();
    *remote.during_upsert.lock().unwrap() = Some(Box::new(move || {
        Store::new_at(dir.clone())
            .unwrap()
            .update_entity::<Tag>(TAG_ID, |t| t.name = "Phone".to_string())
            .unwrap();
    }));
    let (tx, _rx) = mpsc::channel(8);

    service.push_changes(&tx).await.unwrap();

    let dirty = service
        .store
        .lock()
        .await
        .get_needing_sync::<Tag>()
        .unwrap();
    assert_eq!(dirty[0].entity.name, "Phone");
    assert!(set_aside(&service).await.is_empty());
}

#[tokio::test]
async fn a_refused_row_that_cannot_be_set_aside_stays_dirty() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = renamed_tag(&remote, StatusCode::BAD_REQUEST).await;
    let path = service.store.lock().await.set_aside_path();
    std::fs::create_dir(path).unwrap();
    let (tx, _rx) = mpsc::channel(8);

    let tally = service.push_changes(&tx).await.unwrap();

    assert_eq!((tally.failed, tally.rejected), (1, 0));
    let dirty = service
        .store
        .lock()
        .await
        .get_needing_sync::<Tag>()
        .unwrap();
    assert_eq!(dirty[0].entity.name, "Calls");
}

#[tokio::test]
async fn a_tag_refused_by_the_final_push_is_counted_for_the_exit_notice() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = renamed_tag(&remote, StatusCode::BAD_REQUEST).await;
    let store = service.store.clone();
    let (cmd_tx, cmd_rx) = mpsc::channel(1);
    let (tx, rx) = mpsc::channel(8);
    drop(rx);
    cmd_tx.send(SyncCommand::Shutdown).await.unwrap();

    service.run(cmd_rx, tx).await;

    assert_eq!(store.lock().await.take_set_aside_count(), 1);
}

#[tokio::test]
async fn the_client_refuses_an_incomplete_full_snapshot() {
    let full =
        r#"{"tasks":[],"projects":[],"areas":[],"tags":[],"serverTime":"2026-01-01T00:00:00Z"}"#;
    for (body, accepted) in [("{}", false), (full, true)] {
        let (base, _server) = crate::api::test_server::serve_once("200 OK", body).await;
        let (client, _tokens) = crate::api::test_server::client_for(base);
        let snapshot = RemoteSyncApi::fetch_full_snapshot(&client).await;
        assert_eq!(snapshot.is_ok(), accepted, "{body}");
    }
}
