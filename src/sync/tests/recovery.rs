//! Plan and tag recovery: tombstoned and refused plan writes, refused tag
//! writes (see `sync/recovery.rs`).

use super::*;

const PLAN_ID: &str = "22222222-2222-4222-8222-222222222222";
const PLAN_B: &str = "33333333-3333-4333-8333-333333333333";

fn plan(id: &str, name: &str) -> Plan {
    Plan {
        id: id.to_string(),
        name: name.to_string(),
        options: Some(serde_json::json!({"includeDue": false, "futureKey": 7})),
        ..Plan::default()
    }
}

async fn plan_ids(service: &SyncService) -> Vec<String> {
    let store = service.store.lock().await;
    store
        .load_workspace()
        .unwrap()
        .plans
        .into_iter()
        .map(|p| p.id)
        .collect()
}

fn plan_upserts(remote: &MockRemote) -> Vec<String> {
    remote
        .upserts
        .lock()
        .unwrap()
        .iter()
        .filter(|(k, _, _)| *k == EntityKind::Plans)
        .map(|(_, id, _)| id.clone())
        .collect()
}

#[tokio::test]
async fn a_server_without_plans_gets_no_plan_push() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) = harness(remote.clone());
    let (tx, _rx) = mpsc::channel(8);
    service
        .store
        .lock()
        .await
        .add_entity(plan(PLAN_ID, "Weekend"))
        .unwrap();

    // Delta without a `plans` key: the gate stays closed.
    service.fetch_and_merge(&tx, None).await.unwrap();
    assert!(!service.plans_enabled);
    service.push_changes(&tx).await.unwrap();
    assert!(plan_upserts(&remote).is_empty());

    // A delta that carries `plans` opens it (persisted), and the push goes.
    remote.sync_data.lock().unwrap().plans = Some(Vec::new());
    service.fetch_and_merge(&tx, None).await.unwrap();
    assert!(service.plans_enabled);
    assert!(service.store.lock().await.plans_enabled());
    service.push_changes(&tx).await.unwrap();
    assert_eq!(plan_upserts(&remote), vec![PLAN_ID]);
}

#[tokio::test]
async fn a_plan_push_is_the_whole_object_with_unknown_options() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) = harness(remote.clone());
    service.plans_enabled = true;
    let (tx, _rx) = mpsc::channel(8);
    let mut p = plan(PLAN_ID, "Weekend");
    p.is_active = true;
    p.task_ids = vec![TASK_ID.to_string()];
    p.sort_order = 3;
    service.store.lock().await.add_entity(p).unwrap();

    service.push_changes(&tx).await.unwrap();

    let upserts = remote.upserts.lock().unwrap();
    let (_, _, body) = &upserts[0];
    let body = serde_json::to_value(body).unwrap();
    assert_eq!(
        body,
        serde_json::json!({
            "name": "Weekend", "glyph": null,
            "options": {"includeDue": false, "futureKey": 7},
            "sortOrder": 3, "isActive": true,
            "taskIds": [TASK_ID], "projectIds": []
        })
    );
}

#[tokio::test]
async fn a_tombstoned_plan_leaves_the_store() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) = harness(remote.clone());
    let (tx, _rx) = mpsc::channel(8);
    remote.sync_data.lock().unwrap().plans =
        Some(vec![plan(PLAN_ID, "Weekend"), plan(PLAN_B, "Evening")]);
    service.fetch_and_merge(&tx, None).await.unwrap();
    assert_eq!(plan_ids(&service).await.len(), 2);

    let mut dead = plan(PLAN_ID, "Weekend");
    dead.deleted_at = Some("2026-09-22T00:00:00Z".to_string());
    remote.sync_data.lock().unwrap().plans = Some(vec![dead]);
    service.fetch_and_merge(&tx, None).await.unwrap();

    assert_eq!(plan_ids(&service).await, vec![PLAN_B]);
}

#[tokio::test]
async fn a_refused_plan_write_is_dropped_and_the_server_copy_re_pulled() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) = harness(remote.clone());
    service.plans_enabled = true;
    let (tx, _rx) = mpsc::channel(8);
    // Local: a membership edit on a synced plan naming a task the server
    // no longer has.
    let server_copy = plan(PLAN_ID, "Weekend");
    {
        let store = service.store.lock().await;
        store
            .merge_plans_snapshot(vec![server_copy.clone()])
            .unwrap();
        store
            .update_entity::<Plan>(PLAN_ID, |p| {
                p.task_ids.push(TASK_ID.to_string());
            })
            .unwrap();
    }
    remote
        .upsert_rejects
        .lock()
        .unwrap()
        .push(PLAN_ID.to_string());
    remote.full_snapshot.lock().unwrap().plans = Some(vec![server_copy]);

    service.sync_cycle(&tx).await;

    // Pushed once, not retried; the server's copy is back, synced.
    assert_eq!(*remote.rejected_attempts.lock().unwrap(), 1);
    assert_eq!(*remote.full_fetches.lock().unwrap(), 1);
    {
        let store = service.store.lock().await;
        let plans = store.load_workspace().unwrap().plans;
        assert_eq!(plans.len(), 1);
        assert!(plans[0].task_ids.is_empty());
        assert!(store.get_needing_sync::<Plan>().unwrap().is_empty());
    }
    service.sync_cycle(&tx).await;
    assert_eq!(
        *remote.rejected_attempts.lock().unwrap(),
        1,
        "never retried"
    );
    assert!(plan_upserts(&remote).is_empty());
}

#[tokio::test]
async fn a_refused_task_write_still_retries() {
    let remote = Arc::new(MockRemote::default());
    let (service, _tmp) = harness(remote.clone());
    let (tx, _rx) = mpsc::channel(8);
    service
        .store
        .lock()
        .await
        .add_entity(task(TASK_ID, "Keep"))
        .unwrap();
    remote
        .upsert_rejects
        .lock()
        .unwrap()
        .push(TASK_ID.to_string());

    let tally = service.push_changes(&tx).await.unwrap();

    assert_eq!((tally.failed, tally.refused, tally.rejected), (0, 1, 0));
    let store = service.store.lock().await;
    assert_eq!(store.get_needing_sync::<Task>().unwrap().len(), 1);
}

#[tokio::test]
async fn a_stale_plan_edit_never_revives_a_plan_deleted_elsewhere() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) = harness(remote.clone());
    service.plans_enabled = true;
    let (tx, _rx) = mpsc::channel(8);
    {
        let store = service.store.lock().await;
        store
            .merge_plans_snapshot(vec![plan(PLAN_ID, "Weekend")])
            .unwrap();
        // A write made from the stale in-memory copy (e.g. a slot pick)
        // after the web deleted the plan, before the next pull.
        store
            .update_entity::<Plan>(PLAN_ID, |p| p.is_active = false)
            .unwrap();
    }
    let mut dead = plan(PLAN_ID, "Weekend");
    dead.deleted_at = Some("2026-09-22T06:37:53Z".to_string());
    remote.sync_data.lock().unwrap().plans = Some(vec![dead]);

    // The push on quit — no pull of its own.
    service.push_changes(&tx).await.unwrap();

    assert!(plan_upserts(&remote).is_empty(), "no PUT, so no revive");
    assert!(plan_ids(&service).await.is_empty());
}

const TAG_ID: &str = "22222222-2222-4222-8222-222222222222";

fn named_tag(name: &str) -> Tag {
    Tag {
        id: TAG_ID.to_string(),
        name: name.to_string(),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_refused_tag_write_is_dropped_shown_and_the_server_tag_wins() {
    let remote = Arc::new(MockRemote::default());
    let (mut service, _tmp) = harness(remote.clone());
    let (tx, mut rx) = mpsc::channel(8);
    let server_copy = named_tag("Errands");
    {
        let store = service.store.lock().await;
        store.merge_snapshot(vec![server_copy.clone()]).unwrap();
        // A task carrying the (about to be renamed) tag, synced.
        let mut t = task(TASK_ID, "Post parcel");
        t.tags = vec![server_copy.clone()];
        store.merge_snapshot(vec![t]).unwrap();
        store
            .update_entity::<Tag>(TAG_ID, |t| t.name = "Calls".to_string())
            .unwrap();
        store
            .patch_without_sync::<Task>(TASK_ID, |t| {
                t.tags[0].name = "Calls".to_string();
            })
            .unwrap();
    }
    remote
        .upsert_rejects
        .lock()
        .unwrap()
        .push(TAG_ID.to_string());
    remote.full_snapshot.lock().unwrap().tags = vec![server_copy];

    service.sync_cycle(&tx).await;

    assert_eq!(*remote.rejected_attempts.lock().unwrap(), 1);
    {
        let store = service.store.lock().await;
        let ws = store.load_workspace().unwrap();
        assert_eq!(ws.tags[0].name, "Errands");
        assert_eq!(
            ws.tasks[0].tags[0].name, "Errands",
            "embedded copy restored"
        );
        assert!(store.get_needing_sync::<Tag>().unwrap().is_empty());
    }
    assert!(matches!(
        std::iter::from_fn(|| rx.try_recv().ok()).last(),
        Some(SyncEvent::SetAside)
    ));
    let notice = service.store.lock().await.take_set_aside_notice().unwrap();
    assert!(notice.contains("Referenced taskIds not found"), "{notice}");
    service.sync_cycle(&tx).await;
    assert_eq!(
        *remote.rejected_attempts.lock().unwrap(),
        1,
        "never retried"
    );
}
