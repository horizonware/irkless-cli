use super::*;
use crate::core::sync_metadata::SyncMetadata;
use tempfile::TempDir;

/// Create a Store backed by a temp directory for testing.
pub(super) fn test_store() -> (Store, TempDir) {
    let tmp = TempDir::new().expect("failed to create temp dir");
    let store = Store {
        data_dir: tmp.path().to_path_buf(),
        trash_retention_days: 30,
    };
    (store, tmp)
}

pub(super) fn make_task(id: &str, title: &str) -> Task {
    Task {
        id: id.to_string(),
        title: title.to_string(),
        is_completed: false,
        completion: None,
        order: None,
        project_id: None,
        project_name: None,
        area_id: None,
        area_name: None,
        parent_id: None,
        start_date: None,
        due_date: None,
        completed_at: None,
        is_flagged: false,
        is_in_today: false,
        is_in_someday_maybe: false,
        is_in_inbox: true,
        is_overdue: false,
        is_anytime: false,
        is_scheduled: false,
        is_waiting_for: false,
        is_delegated: false,
        is_recurring: false,
        is_template: false,
        template_id: None,
        instance_number: None,
        recurrence: None,
        notes: None,
        tags: vec![],
        attachments: vec![],
        subtasks: vec![],
        reminders: vec![],
        created_at: None,
        updated_at: None,
        is_logged: false,
        logged_area_name: None,
        logged_project_name: None,
        logged_parent_title: None,
        options: None,
        options_edited: false,
        task_type: None,
        is_trashed: false,
        trashed_at: None,
        trashed_batch_id: None,
        is_context_parent: false,
        is_inbox_departure: false,
        copy_attachments_from: None,
    }
}

// ── SyncMetadata state machine ──────────────────────────────────────

#[test]
fn update_of_an_unknown_id_leaves_the_file_untouched() {
    let (store, _dir) = test_store();
    store.add_entity(make_task("t1", "Keep")).unwrap();
    // Compact JSON: any rewrite would come back pretty-printed.
    let path = store.entity_path(EntityKind::Tasks);
    let compact = serde_json::to_string(
        &serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&path).unwrap()).unwrap(),
    )
    .unwrap();
    fs::write(&path, &compact).unwrap();

    let result = store
        .update_entity::<Task>("missing", |t| t.title = "x".into())
        .unwrap();

    assert!(result.is_none());
    assert_eq!(fs::read_to_string(&path).unwrap(), compact);
}

#[test]
fn test_sync_metadata_new_synced() {
    let meta = SyncMetadata::new_synced();
    assert_eq!(meta.sync_state, SyncState::Synced);
    assert!(meta.last_synced_at.is_some());
    assert!(!meta.needs_sync());
}

#[test]
fn test_sync_metadata_new_created() {
    let meta = SyncMetadata::new_created();
    assert_eq!(meta.sync_state, SyncState::New);
    assert!(meta.last_synced_at.is_none());
    assert!(meta.needs_sync());
}

#[test]
fn test_sync_metadata_transitions() {
    let mut meta = SyncMetadata::new_synced();
    assert!(!meta.needs_sync());

    meta.mark_updated();
    assert_eq!(meta.sync_state, SyncState::Updated);
    assert!(meta.needs_sync());

    meta.mark_synced();
    assert_eq!(meta.sync_state, SyncState::Synced);
    assert!(!meta.needs_sync());

    meta.mark_deleted();
    assert_eq!(meta.sync_state, SyncState::Deleted);
    assert!(meta.needs_sync());
}

// ── Store load/save roundtrip ───────────────────────────────────────

#[test]
fn test_load_nonexistent_returns_empty() {
    let (store, _tmp) = test_store();
    let tasks: Vec<WithSync<Task>> = store.load::<Task>().unwrap();
    assert!(tasks.is_empty());
}

#[test]
fn test_save_and_load_roundtrip() {
    let (store, _tmp) = test_store();
    let task = make_task("t1", "Test task");
    let wrapped = vec![WithSync::new_synced(task)];

    store.save(&wrapped).unwrap();
    let loaded: Vec<WithSync<Task>> = store.load::<Task>().unwrap();

    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].entity.id, "t1");
    assert_eq!(loaded[0].entity.title, "Test task");
    assert_eq!(loaded[0].sync.sync_state, SyncState::Synced);
}

// ── Entity operations ───────────────────────────────────────────────

#[test]
fn test_add_entity() {
    let (store, _tmp) = test_store();
    let task = make_task("t1", "Added task");
    assert!(store.add_entity(task).unwrap());

    let loaded: Vec<WithSync<Task>> = store.load::<Task>().unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].sync.sync_state, SyncState::New);
}

#[test]
fn test_update_entity() {
    let (store, _tmp) = test_store();
    let task = make_task("t1", "Original");
    store.save(&[WithSync::new_synced(task)]).unwrap();

    let result = store
        .update_entity::<Task>("t1", |t| {
            t.title = "Updated".to_string();
        })
        .unwrap();

    assert!(result.is_some());
    assert_eq!(result.unwrap().title, "Updated");

    let loaded: Vec<WithSync<Task>> = store.load::<Task>().unwrap();
    assert_eq!(loaded[0].entity.title, "Updated");
    assert_eq!(loaded[0].sync.sync_state, SyncState::Updated);
}

#[test]
fn test_update_nonexistent_entity() {
    let (store, _tmp) = test_store();
    let result = store
        .update_entity::<Task>("nope", |t| {
            t.title = "Updated".to_string();
        })
        .unwrap();
    assert!(result.is_none());
}

#[test]
fn test_mark_deleted_synced_entity() {
    let (store, _tmp) = test_store();
    let task = make_task("t1", "To delete");
    store.save(&[WithSync::new_synced(task)]).unwrap();

    let found = store.mark_deleted::<Task>("t1").unwrap();
    assert!(found);

    let loaded: Vec<WithSync<Task>> = store.load::<Task>().unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].sync.sync_state, SyncState::Deleted);
}

#[test]
fn test_mark_deleted_new_entity_removes_entirely() {
    let (store, _tmp) = test_store();
    let task = make_task("t1", "Never synced");
    store.save(&[WithSync::new_created(task)]).unwrap();

    let found = store.mark_deleted::<Task>("t1").unwrap();
    assert!(found);

    let loaded: Vec<WithSync<Task>> = store.load::<Task>().unwrap();
    assert!(loaded.is_empty(), "new entity should be removed entirely");
}

#[test]
fn test_remove_entity() {
    let (store, _tmp) = test_store();
    let t1 = make_task("t1", "Keep");
    let t2 = make_task("t2", "Remove");
    store
        .save(&[WithSync::new_synced(t1), WithSync::new_synced(t2)])
        .unwrap();

    assert!(store.remove_entity::<Task>("t2").unwrap());

    let loaded: Vec<WithSync<Task>> = store.load::<Task>().unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].entity.id, "t1");
}

// ── to_entities (filters deleted) ───────────────────────────────────

#[test]
fn test_to_entities_filters_deleted() {
    let (store, _tmp) = test_store();
    let t1 = WithSync::new_synced(make_task("t1", "Visible"));
    let mut t2 = WithSync::new_synced(make_task("t2", "Deleted"));
    t2.sync.mark_deleted();
    store.save(&[t1, t2]).unwrap();

    let entities: Vec<Task> = store.to_entities().unwrap();
    assert_eq!(entities.len(), 1);
    assert_eq!(entities[0].id, "t1");
}

// ── get_needing_sync ────────────────────────────────────────────────

#[test]
fn test_get_needing_sync() {
    let (store, _tmp) = test_store();
    let t1 = WithSync::new_synced(make_task("t1", "Synced"));
    let t2 = WithSync::new_created(make_task("t2", "New"));
    let mut t3 = WithSync::new_synced(make_task("t3", "Updated"));
    t3.sync.mark_updated();
    store.save(&[t1, t2, t3]).unwrap();

    let pending: Vec<WithSync<Task>> = store.get_needing_sync().unwrap();
    assert_eq!(pending.len(), 2);
}

// ── Merge from server ───────────────────────────────────────────────

#[test]
fn test_merge_preserves_local_changes() {
    let (store, _tmp) = test_store();

    // Local task with unsaved changes
    let mut local = WithSync::new_synced(make_task("t1", "Local edit"));
    local.sync.mark_updated();
    local.entity.title = "My local change".to_string();
    store.save(&[local]).unwrap();

    // Server sends an update for the same task
    let server_task = make_task("t1", "Server version");
    store.merge_delta(vec![server_task]).unwrap();

    let loaded: Vec<WithSync<Task>> = store.load::<Task>().unwrap();
    assert_eq!(
        loaded[0].entity.title, "My local change",
        "should preserve local edit"
    );
    assert_eq!(loaded[0].sync.sync_state, SyncState::Updated);
}

#[test]
fn test_merge_updates_synced_entities() {
    let (store, _tmp) = test_store();
    let local = WithSync::new_synced(make_task("t1", "Old"));
    store.save(&[local]).unwrap();

    let server_task = make_task("t1", "Updated from server");
    store.merge_delta(vec![server_task]).unwrap();

    let loaded: Vec<WithSync<Task>> = store.load::<Task>().unwrap();
    assert_eq!(loaded[0].entity.title, "Updated from server");
    assert_eq!(loaded[0].sync.sync_state, SyncState::Synced);
}

#[test]
fn test_merge_adds_new_server_entities() {
    let (store, _tmp) = test_store();
    let local = WithSync::new_synced(make_task("t1", "Existing"));
    store.save(&[local]).unwrap();

    let new_server = make_task("t2", "New from server");
    store.merge_delta(vec![new_server]).unwrap();

    let loaded: Vec<WithSync<Task>> = store.load::<Task>().unwrap();
    assert_eq!(loaded.len(), 2);
}

// ── Spec `cli-local-store` scenarios ────────────────────────────────

/// Seed `id` as synced, then apply an unpushed local title edit.
fn seed_edited(store: &Store, id: &str, title: &str) {
    store.merge_snapshot(vec![make_task(id, "Server")]).unwrap();
    store
        .update_entity::<Task>(id, |t| t.title = title.into())
        .unwrap();
}

fn stored(store: &Store, id: &str) -> Option<WithSync<Task>> {
    store
        .load::<Task>()
        .unwrap()
        .into_iter()
        .find(|e| e.entity.id == id)
}

#[test]
fn snapshot_unpushed_edit_outranks_the_server_row() {
    let (store, _tmp) = test_store();
    seed_edited(&store, "t1", "Local edit");

    store
        .merge_snapshot(vec![make_task("t1", "Server")])
        .unwrap();

    let t1 = stored(&store, "t1").unwrap();
    assert_eq!(t1.entity.title, "Local edit");
    assert!(t1.sync.needs_sync());
}

#[test]
fn snapshot_keeps_a_never_pushed_row() {
    let (store, _tmp) = test_store();
    store.add_entity(make_task("t2", "Offline")).unwrap();

    store.merge_snapshot(Vec::<Task>::new()).unwrap();

    let t2 = stored(&store, "t2").unwrap();
    assert!(t2.sync.needs_sync());
}

#[test]
fn snapshot_drops_a_purged_synced_row() {
    let (store, _tmp) = test_store();
    store
        .merge_snapshot(vec![make_task("t3", "Synced")])
        .unwrap();

    store.merge_snapshot(Vec::<Task>::new()).unwrap();

    assert!(stored(&store, "t3").is_none());
}

#[test]
fn snapshot_drops_an_unpushed_edit_to_a_purged_row() {
    let (store, _tmp) = test_store();
    seed_edited(&store, "t4", "Local edit");

    store.merge_snapshot(Vec::<Task>::new()).unwrap();

    assert!(stored(&store, "t4").is_none());
}

#[test]
fn delta_leaves_rows_outside_it_untouched() {
    let (store, _tmp) = test_store();
    store
        .merge_snapshot(vec![make_task("t1", "One"), make_task("t2", "Two")])
        .unwrap();
    let before = serde_json::to_value(stored(&store, "t2").unwrap()).unwrap();

    store.merge_delta(vec![make_task("t1", "One v2")]).unwrap();

    assert_eq!(stored(&store, "t1").unwrap().entity.title, "One v2");
    let after = serde_json::to_value(stored(&store, "t2").unwrap()).unwrap();
    assert_eq!(after, before);
}

#[test]
fn a_task_write_lands_in_the_tasks_file_only() {
    let (store, tmp) = test_store();

    store.add_entity(make_task("t1", "One")).unwrap();

    let files: Vec<String> = fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(files, vec!["tasks.json".to_string()]);
    assert_eq!(store.load::<Task>().unwrap()[0].entity.id, "t1");
}

#[test]
fn server_stamped_trashed_at_replaces_provisional_after_push() {
    let (store, _tmp) = test_store();
    // Trashed locally: provisional stamp, dirty.
    let mut local = WithSync::new_synced(make_task("t1", "Binned"));
    local.entity.is_trashed = true;
    local.entity.trashed_at = Some("2026-09-07T10:00:00+00:00".to_string());
    local.entity.trashed_batch_id = Some("batch-1".to_string());
    local.sync.mark_updated();
    store.save(&[local]).unwrap();

    // A pull arriving while the row is still dirty must not clobber it.
    let mut server = make_task("t1", "Binned");
    server.is_trashed = true;
    server.trashed_at = Some("2026-09-07T10:00:03+00:00".to_string());
    server.trashed_batch_id = Some("batch-1".to_string());
    store.merge_delta(vec![server.clone()]).unwrap();
    let loaded: Vec<WithSync<Task>> = store.load::<Task>().unwrap();
    assert_eq!(
        loaded[0].entity.trashed_at.as_deref(),
        Some("2026-09-07T10:00:00+00:00")
    );

    // Once the push has marked it synced, the server stamp wins.
    store.mark_synced::<Task>("t1").unwrap();
    store.merge_delta(vec![server]).unwrap();
    let loaded: Vec<WithSync<Task>> = store.load::<Task>().unwrap();
    assert!(loaded[0].entity.is_trashed);
    assert_eq!(
        loaded[0].entity.trashed_at.as_deref(),
        Some("2026-09-07T10:00:03+00:00")
    );
    assert_eq!(loaded[0].sync.sync_state, SyncState::Synced);
}

#[test]
fn resolve_trash_retention_prefers_server_value_from_sync_state() {
    let (mut store, _tmp) = test_store();
    assert_eq!(store.resolve_trash_retention_days(45).unwrap(), 45);
    store
        .save_sync_state(&PersistentSyncState {
            trash_retention_days: Some(14),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(store.resolve_trash_retention_days(45).unwrap(), 14);
    assert_eq!(store.trash_retention_days(), 14);
}

#[test]
fn remove_all_trashed_drops_rows_without_tombstones() {
    let (store, _tmp) = test_store();
    let live = WithSync::new_synced(make_task("live", "Live"));
    let mut binned = WithSync::new_synced(make_task("binned", "Binned"));
    binned.entity.is_trashed = true;
    store.save(&[live, binned]).unwrap();

    assert_eq!(store.remove_all_trashed().unwrap(), 1);
    let on_disk: Vec<WithSync<Task>> = store.load::<Task>().unwrap();
    assert_eq!(on_disk.len(), 1);
    assert_eq!(on_disk[0].entity.id, "live");
}

#[test]
fn merge_snapshot_reports_corrupt_local_cache() {
    let (store, _tmp) = test_store();
    fs::write(store.entity_path(EntityKind::Tasks), "{not valid json").unwrap();

    let err = store
        .merge_snapshot(vec![make_task("t2", "Server task")])
        .unwrap_err();
    let message = format!("{err:#}");

    assert!(message.contains("tasks.json"));
    assert!(message.contains("Failed to parse"));
}

// ── Sync state persistence ──────────────────────────────────────────

#[test]
fn test_sync_state_persistence() {
    let (store, _tmp) = test_store();

    let state = PersistentSyncState {
        last_etag: Some("abc123".to_string()),
        last_sync_time: Some("2025-01-01T00:00:00Z".to_string()),
        last_full_fetch: Some("2025-01-01T00:00:00Z".to_string()),
        trash_retention_days: None,
        rank_epoch: Some("1".to_string()),
        plans_enabled: false,
        data_generation: Some(3),
    };
    store.save_sync_state(&state).unwrap();

    let loaded = store.load_sync_state().unwrap();
    assert_eq!(loaded.last_etag, Some("abc123".to_string()));
    assert_eq!(
        loaded.rank_epoch.as_deref(),
        Some("1"),
        "rank epoch persisted"
    );
}

#[test]
fn test_sync_state_default_when_missing() {
    let (store, _tmp) = test_store();
    let state = store.load_sync_state().unwrap();
    assert!(state.last_etag.is_none());
    assert!(state.last_sync_time.is_none());
}

fn make_plan(id: &str) -> Plan {
    Plan {
        id: id.to_string(),
        name: id.to_string(),
        ..Plan::default()
    }
}

#[test]
fn full_payload_plans_key_sets_the_gate_and_merges() {
    let (store, _tmp) = test_store();
    assert!(!store.plans_enabled());
    store
        .adopt_plans_snapshot(Some(vec![make_plan("p1")]))
        .unwrap();
    assert!(store.plans_enabled());
    assert_eq!(store.load_workspace().unwrap().plans.len(), 1);

    // A server without plans closes the gate and leaves the cache alone.
    store.adopt_plans_snapshot(None).unwrap();
    assert!(!store.plans_enabled());
    assert_eq!(store.load_workspace().unwrap().plans.len(), 1);
}

#[test]
fn a_tombstone_beats_a_locally_edited_plan_in_deltas_and_snapshots() {
    let dead = |id: &str| Plan {
        deleted_at: Some("2026-09-22T00:00:00Z".into()),
        ..make_plan(id)
    };
    let edited = |store: &Store, id: &str| {
        store
            .update_entity::<Plan>(id, |p| p.name = "Edited".into())
            .unwrap();
    };
    let ids = |store: &Store| -> Vec<String> {
        store
            .load_workspace()
            .unwrap()
            .plans
            .into_iter()
            .map(|p| p.id)
            .collect()
    };

    let (store, _tmp) = test_store();
    store
        .merge_plans_snapshot(vec![make_plan("p1"), make_plan("p2")])
        .unwrap();
    edited(&store, "p1");
    store
        .merge_plans_delta(vec![dead("p1"), dead("p2")])
        .unwrap();
    assert!(
        ids(&store).is_empty(),
        "delta: edited or not, deleted is gone"
    );

    // A CLI-created plan still `New` (edited while its create was in
    // flight) that the web has since deleted.
    let (fresh, _tmp2) = test_store();
    fresh.add_entity(make_plan("p1")).unwrap();
    fresh
        .merge_plans_snapshot(vec![make_plan("p3"), dead("p1")])
        .unwrap();
    assert_eq!(ids(&fresh), vec!["p3"], "snapshot: same");
}

fn make_collection(id: &str, name: &str) -> Collection {
    serde_json::from_value(serde_json::json!({"id": id, "name": name})).unwrap()
}

#[test]
fn collections_cache_roundtrip() {
    let (store, _tmp) = test_store();
    assert!(store.load_collections().unwrap().is_empty());

    store
        .merge_snapshot(vec![
            make_collection("c1", "Errands"),
            make_collection("c2", "Deep Work"),
        ])
        .unwrap();
    let loaded = store.load_collections().unwrap();
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0].name, "Errands");
}

#[test]
fn merge_collections_upserts_by_id() {
    let (store, _tmp) = test_store();
    store
        .merge_snapshot(vec![make_collection("c1", "Errands")])
        .unwrap();

    store
        .merge_delta(vec![
            make_collection("c1", "Errands v2"),
            make_collection("c3", "Reading"),
        ])
        .unwrap();

    let loaded = store.load_collections().unwrap();
    assert_eq!(loaded.len(), 2);
    assert_eq!(
        loaded.iter().find(|c| c.id == "c1").unwrap().name,
        "Errands v2"
    );
    assert!(loaded.iter().any(|c| c.id == "c3"));
}

#[test]
fn merge_collections_preserves_local_dirty_entries() {
    let (store, _tmp) = test_store();
    store
        .merge_snapshot(vec![make_collection("c1", "Errands")])
        .unwrap();
    // Local edit marks the collection dirty.
    store
        .update_entity::<Collection>("c1", |c| {
            c.name = "Errands (local)".to_string();
        })
        .unwrap();
    // Locally-created collection, never synced.
    store
        .add_entity(make_collection("c2", "Local only"))
        .unwrap();

    // Neither a delta nor a full snapshot may clobber dirty entries.
    store
        .merge_delta(vec![make_collection("c1", "Errands (server)")])
        .unwrap();
    store
        .merge_snapshot(vec![make_collection("c1", "Errands (server)")])
        .unwrap();

    let loaded = store.load_collections().unwrap();
    assert_eq!(
        loaded.iter().find(|c| c.id == "c1").unwrap().name,
        "Errands (local)"
    );
    assert!(loaded.iter().any(|c| c.id == "c2"));

    // Once synced, the server version wins again.
    store.mark_synced::<Collection>("c1").unwrap();
    store
        .merge_delta(vec![make_collection("c1", "Errands (server)")])
        .unwrap();
    let loaded = store.load_collections().unwrap();
    assert_eq!(
        loaded.iter().find(|c| c.id == "c1").unwrap().name,
        "Errands (server)"
    );
}

#[test]
fn adopt_plans_snapshot_resets_an_unreadable_sync_state() {
    let (store, _tmp) = test_store();
    std::fs::write(store.sync_state_path(), "{not json").unwrap();
    assert!(store.load_sync_state().is_err());

    store.adopt_plans_snapshot(Some(vec![])).unwrap();

    let healed = store.load_sync_state().unwrap();
    assert!(healed.plans_enabled);
    assert_eq!(
        serde_json::to_value(PersistentSyncState {
            plans_enabled: true,
            ..PersistentSyncState::default()
        })
        .unwrap(),
        serde_json::to_value(&healed).unwrap(),
        "fresh state: no cursor, so the next sync is a full one"
    );
}

#[test]
fn arrivals_since_round_trips_and_reads_unknown_when_absent_or_corrupt() {
    let (store, _tmp) = test_store();
    assert_eq!(store.arrivals_since(), None, "never fetched");

    store.save_arrivals_since(Some("2026-12-14")).unwrap();
    assert_eq!(store.arrivals_since().as_deref(), Some("2026-12-14"));

    // A sync-state rewrite never touches it (its own file).
    store
        .save_sync_state(&PersistentSyncState::default())
        .unwrap();
    assert_eq!(store.arrivals_since().as_deref(), Some("2026-12-14"));

    store.save_arrivals_since(None).unwrap();
    assert_eq!(store.arrivals_since(), None, "null on the server");

    std::fs::write(store.data_dir().join("account.json"), "{not json").unwrap();
    assert_eq!(store.arrivals_since(), None, "corrupt reads as unknown");
}
