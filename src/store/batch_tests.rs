//! `store::batch`: same result as the single-op writes, and all-or-nothing.

use super::tests::{make_task, test_store};
use super::*;
use crate::models::Project;

fn project(id: &str, name: &str) -> Project {
    Project {
        id: id.to_string(),
        name: name.to_string(),
        ..Project::default()
    }
}

/// Synced t1 + t2 and synced p1, as after a pull.
fn seed(store: &Store) {
    store
        .merge_snapshot(vec![make_task("t1", "One"), make_task("t2", "Two")])
        .unwrap();
    store.merge_snapshot(vec![project("p1", "P")]).unwrap();
}

fn file(store: &Store, kind: EntityKind) -> Option<String> {
    fs::read_to_string(store.entity_path(kind)).ok()
}

#[test]
fn a_batch_writes_exactly_what_the_single_op_writes_would() {
    let (one_by_one, _a) = test_store();
    let (batched, _b) = test_store();
    seed(&one_by_one);
    seed(&batched);

    one_by_one.add_entity(make_task("t3", "Three")).unwrap();
    one_by_one
        .update_entity::<Task>("t1", |t| t.title = "Uno".into())
        .unwrap();
    one_by_one.mark_deleted::<Task>("t2").unwrap();
    one_by_one.mark_deleted::<Task>("t3").unwrap();
    one_by_one
        .add_entity(make_task("t1", "dup ignored"))
        .unwrap();
    one_by_one
        .update_entity::<Task>("nope", |t| t.title = "x".into())
        .unwrap();
    one_by_one.add_entity(project("p2", "Q")).unwrap();

    let mut batch = batched.batch();
    assert!(batch.add(make_task("t3", "Three")).unwrap());
    assert!(
        batch
            .update::<Task>("t1", |t| t.title = "Uno".into())
            .unwrap()
            .is_some()
    );
    assert!(batch.mark_deleted::<Task>("t2").unwrap());
    assert!(
        batch.mark_deleted::<Task>("t3").unwrap(),
        "never synced: dropped"
    );
    assert!(!batch.add(make_task("t1", "dup ignored")).unwrap());
    assert!(
        batch
            .update::<Task>("nope", |t| t.title = "x".into())
            .unwrap()
            .is_none()
    );
    assert!(batch.add(project("p2", "Q")).unwrap());
    batch.commit().unwrap();

    for kind in [EntityKind::Tasks, EntityKind::Projects, EntityKind::Areas] {
        assert_eq!(
            timeless(&one_by_one, kind),
            timeless(&batched, kind),
            "{kind:?}"
        );
    }
}

/// A file's JSON with the wall-clock sync stamps blanked (the two stores
/// run microseconds apart); states and `writeSeq` still compare.
fn timeless(store: &Store, kind: EntityKind) -> Option<serde_json::Value> {
    let mut json: serde_json::Value = serde_json::from_str(&file(store, kind)?).unwrap();
    for row in json.as_array_mut().unwrap() {
        let sync = row["_sync"].as_object_mut().unwrap();
        for stamp in ["lastSyncedAt", "locallyModifiedAt"] {
            if sync.contains_key(stamp) {
                sync.insert(stamp.into(), serde_json::Value::Null);
            }
        }
    }
    Some(json)
}

#[test]
fn nothing_is_written_before_commit_or_when_nothing_changed() {
    let (store, _tmp) = test_store();
    seed(&store);
    let before = file(&store, EntityKind::Tasks);

    let mut batch = store.batch();
    batch.add(make_task("t3", "Three")).unwrap();
    drop(batch);
    assert_eq!(file(&store, EntityKind::Tasks), before, "dropped batch");

    let mut batch = store.batch();
    batch
        .update::<Task>("nope", |t| t.title = "x".into())
        .unwrap();
    batch.mark_deleted::<Area>("nope").unwrap();
    batch.commit().unwrap();
    assert_eq!(file(&store, EntityKind::Tasks), before);
    assert_eq!(file(&store, EntityKind::Areas), None, "no file created");
}

fn temps(dir: &std::path::Path) -> usize {
    let names = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name());
    names
        .filter(|name| name.to_string_lossy().ends_with(".tmp"))
        .count()
}

#[test]
fn a_temp_write_failure_leaves_every_file_untouched() {
    let (store, tmp) = test_store();
    seed(&store);
    let tasks = file(&store, EntityKind::Tasks);
    let projects = file(&store, EntityKind::Projects);
    // Refuses the projects write (tasks first).
    fs::write(tmp.path().join("projects.blocked"), "").unwrap();

    let mut batch = store.batch();
    batch.add(make_task("t3", "Three")).unwrap();
    batch.add(project("p2", "Q")).unwrap();
    assert!(batch.commit().is_err());

    assert_eq!(file(&store, EntityKind::Tasks), tasks);
    assert_eq!(file(&store, EntityKind::Projects), projects);
    assert_eq!(temps(tmp.path()), 0, "temp file cleaned up");
}

#[test]
fn a_rename_failure_puts_the_already_swapped_files_back() {
    let (store, tmp) = test_store();
    seed(&store);
    let tasks = file(&store, EntityKind::Tasks);
    let projects = file(&store, EntityKind::Projects);

    let mut batch = store.batch();
    batch.add(make_task("t3", "Three")).unwrap();
    batch.add(project("p2", "Q")).unwrap();
    batch
        .add(Area {
            id: "a1".into(),
            name: "A".into(),
            ..Area::default()
        })
        .unwrap();
    // Tasks swap in first, then projects fails: tasks must be restored and
    // areas.json (absent before) must not appear.
    batch.fail_rename_of = Some(EntityKind::Projects);
    assert!(batch.commit().is_err());

    assert_eq!(file(&store, EntityKind::Tasks), tasks);
    assert_eq!(file(&store, EntityKind::Projects), projects);
    assert_eq!(file(&store, EntityKind::Areas), None);
    assert_eq!(temps(tmp.path()), 0);
}

#[test]
fn a_rollback_removes_a_file_the_batch_created() {
    let (store, _tmp) = test_store();
    let mut batch = store.batch();
    batch.add(make_task("t1", "One")).unwrap();
    batch.add(project("p1", "P")).unwrap();
    batch.fail_rename_of = Some(EntityKind::Projects);
    assert!(batch.commit().is_err());
    assert_eq!(file(&store, EntityKind::Tasks), None);
}

/// Killed between the two, a tag without its task is left, not the reverse.
#[test]
fn a_new_tag_is_swapped_in_before_its_task() {
    let (store, _tmp) = test_store();
    let mut batch = store.batch();
    batch.add(make_task("t1", "One")).unwrap();
    batch.add(crate::models::Tag::default()).unwrap();
    assert_eq!(batch.swap_order(), [EntityKind::Tags, EntityKind::Tasks]);
}
