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

/// What the TUI shows about set-aside changes for the events so far.
async fn notices(service: &SyncService, rx: &mut mpsc::Receiver<SyncEvent>) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if matches!(event, SyncEvent::SetAside) {
            out.extend(service.store.lock().await.take_set_aside_notice());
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
        let notices = notices(&service, &mut rx).await;
        assert_eq!(notices.len(), 1, "told once");
        assert!(notices[0].contains("tag: Refused for a test"));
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
    let notices = notices(&service, &mut rx).await;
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

    assert_eq!((tally.refused, tally.rejected), (1, 0));
    let dirty = service
        .store
        .lock()
        .await
        .get_needing_sync::<Tag>()
        .unwrap();
    assert_eq!(dirty[0].entity.name, "Calls");
}

#[tokio::test]
async fn a_tag_refused_by_the_final_push_is_told_on_exit() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = renamed_tag(&remote, StatusCode::BAD_REQUEST).await;
    let store = service.store.clone();
    let (cmd_tx, cmd_rx) = mpsc::channel(1);
    let (tx, rx) = mpsc::channel(8);
    drop(rx);
    cmd_tx.send(SyncCommand::Shutdown).await.unwrap();

    service.run(cmd_rx, tx).await;

    let notice = store.lock().await.take_set_aside_notice().unwrap();
    assert!(notice.contains("Refused for a test"), "{notice}");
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

const GONE_ID: &str = "44444444-4444-4444-8444-444444444444";

/// A poll reporting a new data generation, with two edited tasks pending:
/// one the snapshot has, one it lacks. Both pushes answer `status`.
async fn pending_over_a_new_generation(
    remote: &Arc<MockRemote>,
    status: Option<StatusCode>,
) -> (SyncService, TempDir) {
    let (mut service, tmp) = harness(remote.clone());
    service.data_generation = Some(1);
    *remote.data_generation.lock().unwrap() = Some(2);
    remote.full_snapshot.lock().unwrap().tasks = vec![task(TASK_ID, "Server")];
    {
        let store = service.store.lock().await;
        store
            .merge_snapshot(vec![task(TASK_ID, "Server"), task(GONE_ID, "Server")])
            .unwrap();
        for id in [TASK_ID, GONE_ID] {
            store
                .update_entity::<Task>(id, |t| t.title = format!("Edited {id}"))
                .unwrap();
            if let Some(status) = status {
                refuse(remote, id, status);
            }
        }
    }
    (service, tmp)
}

#[tokio::test]
async fn refused_rows_do_not_hold_a_resync_back_and_are_not_lost() {
    for status in [StatusCode::BAD_REQUEST, StatusCode::UNPROCESSABLE_ENTITY] {
        let remote = Arc::new(MockRemote::default());
        let (mut service, _tmp) = pending_over_a_new_generation(&remote, Some(status)).await;
        let (tx, mut rx) = mpsc::channel(16);

        service.sync_cycle(&tx).await;

        assert_eq!(service.data_generation, Some(2), "{status}: resynced");
        let dirty = service
            .store
            .lock()
            .await
            .get_needing_sync::<Task>()
            .unwrap();
        assert_eq!(dirty.len(), 1, "the row the server has keeps its edit");
        assert_eq!(dirty[0].entity.title, format!("Edited {TASK_ID}"));
        let records = set_aside(&service).await;
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["row"]["title"], format!("Edited {GONE_ID}"));
        assert_eq!(notices(&service, &mut rx).await.len(), 1);
    }
}

#[tokio::test]
async fn an_invalid_row_does_not_hold_a_resync_back_and_is_not_lost() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) = pending_over_a_new_generation(&remote, None).await;
    let too_long = "x".repeat(300);
    service
        .store
        .lock()
        .await
        .update_entity::<Task>(GONE_ID, |t| t.title.clone_from(&too_long))
        .unwrap();
    let (tx, _rx) = mpsc::channel(16);

    service.sync_cycle(&tx).await;

    assert_eq!(service.data_generation, Some(2));
    assert_eq!(set_aside(&service).await[0]["row"]["title"], too_long);
}

#[tokio::test]
async fn a_push_that_may_still_get_through_holds_the_resync_back() {
    for status in [
        StatusCode::UNAUTHORIZED,
        StatusCode::PAYMENT_REQUIRED,
        StatusCode::CONFLICT,
        StatusCode::TOO_MANY_REQUESTS,
        StatusCode::INTERNAL_SERVER_ERROR,
        StatusCode::SERVICE_UNAVAILABLE,
    ] {
        let remote = Arc::new(MockRemote::default());
        let (mut service, _tmp) = pending_over_a_new_generation(&remote, Some(status)).await;
        let (tx, _rx) = mpsc::channel(16);

        service.sync_cycle(&tx).await;

        assert_eq!(service.data_generation, Some(1), "{status}: deferred");
        assert_eq!(*remote.full_fetches.lock().unwrap(), 0, "{status}");
        assert!(
            remote.fetch_since.lock().unwrap().is_empty(),
            "{status}: no delta over a pending resync"
        );
        let store = service.store.lock().await;
        assert_eq!(store.get_needing_sync::<Task>().unwrap().len(), 2);
    }
}

/// The set-aside file can't be read: the pull still lands and the edit stays.
#[tokio::test]
async fn an_unreadable_set_aside_file_does_not_stop_the_pulls() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) =
        pending_over_a_new_generation(&remote, Some(StatusCode::BAD_REQUEST)).await;
    let path = service.store.lock().await.set_aside_path();
    std::fs::create_dir(path).unwrap();
    remote.full_snapshot.lock().unwrap().tasks = vec![task(FROM_SERVER, "From server")];
    let (tx, _rx) = mpsc::channel(16);

    service.sync_cycle(&tx).await;

    assert_eq!(service.data_generation, Some(2), "resynced");
    let tasks = service.store.lock().await.load_workspace().unwrap().tasks;
    let mut titles: Vec<String> = tasks.into_iter().map(|t| t.title).collect();
    titles.sort();
    let edited = [format!("Edited {TASK_ID}"), format!("Edited {GONE_ID}")];
    assert_eq!(titles, [&edited[0], &edited[1], "From server"]);
}

const FROM_SERVER: &str = "66666666-6666-4666-8666-666666666666";

/// Quitting in the middle of a cycle: nobody reads its events any more, so
/// the words are kept for the exit.
#[tokio::test]
async fn a_tag_refused_while_the_app_quits_is_told_on_exit() {
    for read_no_more in [true, false] {
        let remote = Arc::new(MockRemote::default());
        let (mut service, _tmp) = renamed_tag(&remote, StatusCode::BAD_REQUEST).await;
        let (tx, rx) = mpsc::channel(8);
        let _unread = (!read_no_more).then_some(rx);

        service.sync_cycle(&tx).await;
        service.push_changes(&tx).await.unwrap();

        let store = service.store.lock().await;
        let notice = store.take_set_aside_notice().expect("still to be told");
        assert!(notice.contains("Refused for a test"), "{notice}");
    }
}

/// A full channel only delays the signal.
#[tokio::test]
async fn a_signal_the_channel_had_no_room_for_is_sent_again() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote);
    service.store.lock().await.note_set_aside(1);
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(SyncEvent::StoreCurrent).unwrap();

    service.signal_set_aside(&tx).await;
    assert!(notices(&service, &mut rx).await.is_empty());
    service.signal_set_aside(&tx).await;
    assert_eq!(notices(&service, &mut rx).await.len(), 1);
}

/// A task carrying a tag the server refused, and never had, would be refused
/// too, for ever: it is pushed without it, with a copy of the link kept.
#[tokio::test]
async fn a_task_loses_a_tag_the_server_refused_and_is_pushed() {
    // `maybe_sent`: an earlier push of the tag went unanswered, so only the
    // re-pull can tell, which here only works the second time.
    for maybe_sent in [false, true] {
        let remote = Arc::new(MockRemote::default());
        let (mut service, _tmp) = harness(remote.clone());
        {
            let store = service.store.lock().await;
            store.add_entity(tag("Dup")).unwrap();
            let mut tagged = task(TASK_ID, "Tagged");
            tagged.tags = vec![tag("Dup")];
            store.add_entity(tagged).unwrap();
            if maybe_sent {
                store.mark_sent::<Tag>(TAG_ID).unwrap();
            }
        }
        refuse(&remote, TAG_ID, StatusCode::BAD_REQUEST);
        *remote.full_offline.lock().unwrap() = true;
        let (tx, _rx) = mpsc::channel(64);

        service.sync_cycle(&tx).await;
        *remote.full_offline.lock().unwrap() = false;
        remote.full_snapshot.lock().unwrap().tasks = vec![task(TASK_ID, "Tagged")];
        service.sync_cycle(&tx).await;
        if !maybe_sent {
            let upserts = remote.upserts.lock().unwrap();
            let body = serde_json::to_value(&upserts[0].2).unwrap();
            assert_eq!(body["tagIds"], serde_json::json!([]), "the first push");
        }

        let tasks = service.store.lock().await.load_workspace().unwrap().tasks;
        assert!(tasks[0].tags.is_empty(), "maybe sent: {maybe_sent}");
        let records = set_aside(&service).await;
        assert_eq!(records[0]["row"]["name"], "Dup");
        if !maybe_sent {
            assert_eq!(records[1]["row"]["title"], "Tagged");
            assert_eq!(records[1]["row"]["tags"][0]["id"], TAG_ID);
        }
    }
}

/// Another device deleted a tag that an edited task here still carries.
#[tokio::test]
async fn an_edited_task_loses_a_tag_the_server_no_longer_has() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) = harness(remote.clone());
    service.store_shape = 0;
    let mut tagged = task(TASK_ID, "Tagged");
    tagged.tags = vec![tag("Gone")];
    {
        let store = service.store.lock().await;
        store.merge_snapshot(vec![tag("Gone")]).unwrap();
        store.merge_snapshot(vec![tagged]).unwrap();
        store
            .update_entity::<Task>(TASK_ID, |t| t.title = "Edited".to_string())
            .unwrap();
    }
    refuse(&remote, TASK_ID, StatusCode::BAD_REQUEST);
    remote.full_snapshot.lock().unwrap().tasks = vec![task(TASK_ID, "Tagged")];
    let (tx, _rx) = mpsc::channel(64);

    service.sync_cycle(&tx).await;

    let store = service.store.lock().await;
    let dirty = store.get_needing_sync::<Task>().unwrap();
    assert_eq!(dirty[0].entity.title, "Edited");
    assert!(dirty[0].entity.tags.is_empty());
    let words = store.take_set_aside_notice().expect("told");
    assert!(words.contains("1 change couldn't be synced"), "{words}");
    drop(store);
    assert_eq!(
        set_aside(&service).await[0]["row"]["tags"][0]["name"],
        "Gone"
    );
}

/// A tag deleted here doesn't come back on the tasks a pull brings before the
/// delete was sent.
#[tokio::test]
async fn a_pull_does_not_put_a_deleted_tag_back_on_a_task() {
    let (service, _tmp) = harness(Arc::new(MockRemote::default()));
    let mut tagged = task(TASK_ID, "Tagged");
    tagged.tags = vec![tag("Errands")];
    let store = service.store.lock().await;
    store.merge_snapshot(vec![tag("Errands")]).unwrap();
    store.mark_deleted::<Tag>(TAG_ID).unwrap();

    store
        .merge_workspace_from_server(WorkspaceData {
            tasks: vec![tagged],
            tags: vec![tag("Errands")],
            ..WorkspaceData::default()
        })
        .unwrap();

    assert!(store.load_workspace().unwrap().tasks[0].tags.is_empty());
    assert!(!store.set_aside_path().exists());
}

/// Rows that are stuck are told apart from those that go the next time, by
/// name and with the reason.
#[tokio::test]
async fn a_pass_names_the_rows_only_the_user_can_fix() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    {
        let store = service.store.lock().await;
        store.add_entity(task(TASK_ID, "Refused")).unwrap();
        store.add_entity(task(GONE_ID, &"x".repeat(300))).unwrap();
        store.add_entity(task(FROM_SERVER, "Later")).unwrap();
    }
    refuse(&remote, TASK_ID, StatusCode::UNPROCESSABLE_ENTITY);
    refuse(&remote, FROM_SERVER, StatusCode::BAD_GATEWAY);
    let (tx, mut rx) = mpsc::channel(8);

    service.push_changes(&tx).await.unwrap();

    let Ok(SyncEvent::PushComplete {
        failed, refused, ..
    }) = rx.try_recv()
    else {
        panic!("no report");
    };
    assert_eq!(failed, 1);
    assert_eq!(refused[0], "“Refused”: Refused for a test");
    assert!(refused[1].starts_with("“xxx") && refused[1].contains("…”: "));
    assert_eq!(refused.len(), 2);
}
