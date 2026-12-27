//! Changes that can't stay in the store are copied out before they go.

use super::*;
use crate::models::{Plan, Tag, Task};
use crate::store::SyncState;
use tempfile::TempDir;

fn store() -> (Store, TempDir) {
    let tmp = TempDir::new().unwrap();
    (Store::new_at(tmp.path().to_path_buf()).unwrap(), tmp)
}

fn full_file() -> String {
    "x".repeat(usize::try_from(MAX_BYTES).unwrap())
}

fn task(id: &str, title: &str) -> Task {
    Task {
        id: id.to_string(),
        title: title.to_string(),
        ..Task::default()
    }
}

fn tag(id: &str, name: &str) -> Tag {
    Tag {
        id: id.to_string(),
        name: name.to_string(),
        ..Tag::default()
    }
}

fn synced_then_edited(store: &Store, id: &str, title: &str) {
    store.merge_delta(vec![task(id, "Server")]).unwrap();
    store
        .update_entity::<Task>(id, |t| t.title = title.to_string())
        .unwrap();
}

fn records(store: &Store) -> Vec<serde_json::Value> {
    fs::read_to_string(store.set_aside_path())
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn task_states(store: &Store) -> Vec<(String, SyncState)> {
    store
        .load::<Task>()
        .unwrap()
        .into_iter()
        .map(|e| (e.entity.id, e.sync.sync_state))
        .collect()
}

#[test]
fn an_edit_to_a_row_the_snapshot_lacks_is_set_aside() {
    let (store, _tmp) = store();
    synced_then_edited(&store, "t1", "Hours of notes");

    store.merge_snapshot(Vec::<Task>::new()).unwrap();

    assert!(task_states(&store).is_empty());
    let records = records(&store);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["kind"], "tasks");
    assert_eq!(records[0]["row"]["title"], "Hours of notes");
    let notice = store.take_set_aside_notice().unwrap();
    assert!(
        notice.starts_with("1 change couldn't be synced"),
        "{notice}"
    );
    assert!(notice.contains("set_aside.jsonl"), "{notice}");
    assert_eq!(store.take_set_aside_notice(), None, "told once");
}

#[test]
fn a_pending_delete_the_snapshot_lacks_stays_pending() {
    let (store, _tmp) = store();
    store.merge_snapshot(vec![task("t1", "Server")]).unwrap();
    store.mark_deleted::<Task>("t1").unwrap();

    store.merge_snapshot(Vec::<Task>::new()).unwrap();

    assert_eq!(
        task_states(&store),
        vec![("t1".to_string(), SyncState::Deleted)]
    );
    assert!(records(&store).is_empty());
}

#[test]
fn a_repeated_server_id_is_stored_once_the_last_row_winning() {
    let (store, _tmp) = store();
    store
        .merge_snapshot(vec![tag("a", "First"), tag("b", "B"), tag("a", "Last")])
        .unwrap();
    let names = |store: &Store| -> Vec<String> {
        let tags = store.load_workspace().unwrap().tags;
        tags.into_iter().map(|t| t.name).collect()
    };
    assert_eq!(names(&store), ["Last", "B"]);

    store
        .merge_delta(vec![tag("c", "First"), tag("c", "Last")])
        .unwrap();
    assert_eq!(names(&store), ["Last", "B", "Last"]);
}

#[test]
fn a_repeated_server_id_never_beats_the_local_edit() {
    let (store, _tmp) = store();
    synced_then_edited(&store, "t1", "Mine");

    store
        .merge_snapshot(vec![task("t1", "One"), task("t1", "Two")])
        .unwrap();

    let tasks = store.load_workspace().unwrap().tasks;
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].title, "Mine");
}

#[test]
fn an_edited_plan_deleted_on_the_server_is_set_aside() {
    let (store, _tmp) = store();
    let plan = |id: &str| Plan {
        id: id.to_string(),
        name: id.to_string(),
        ..Plan::default()
    };
    store.merge_plans_snapshot(vec![plan("p1")]).unwrap();
    store
        .update_entity::<Plan>("p1", |p| p.name = "Edited".to_string())
        .unwrap();
    store.add_entity(plan("p2")).unwrap();
    let dead = |id: &str| Plan {
        deleted_at: Some("2026-09-22T00:00:00Z".to_string()),
        ..plan(id)
    };

    let dropped = store
        .drop_tombstoned_plans(&[dead("p1"), dead("p2")])
        .unwrap();

    assert_eq!(dropped, 2);
    let records = records(&store);
    assert_eq!(records[0]["row"]["name"], "Edited");
    assert_eq!(records[1]["row"]["name"], "p2");
    let notice = store.take_set_aside_notice().unwrap();
    assert!(notice.starts_with("2 changes"), "{notice}");
}

#[test]
fn a_full_file_keeps_the_rows_in_the_store() {
    let (store, _tmp) = store();
    fs::write(store.set_aside_path(), full_file()).unwrap();
    synced_then_edited(&store, "t1", "Mine");

    store.merge_snapshot(Vec::<Task>::new()).unwrap();

    assert_eq!(
        task_states(&store),
        vec![("t1".to_string(), SyncState::Updated)]
    );
    assert_eq!(
        fs::metadata(store.set_aside_path()).unwrap().len(),
        MAX_BYTES
    );
    let notice = store.take_set_aside_notice().unwrap();
    assert!(notice.contains("it is full"), "{notice}");
    store.merge_snapshot(Vec::<Task>::new()).unwrap();
    assert_eq!(store.take_set_aside_notice(), None, "told once");
}

/// A file that can't be used is treated like a full one: the pull goes on,
/// the edit stays, and the user hears why.
#[test]
fn a_file_that_cannot_be_used_keeps_the_rows_and_the_merge_goes_on() {
    let (store, _tmp) = store();
    fs::create_dir(store.set_aside_path()).unwrap();
    synced_then_edited(&store, "t1", "Mine");

    store.merge_snapshot(vec![task("t2", "Other")]).unwrap();

    assert_eq!(
        task_states(&store),
        vec![
            ("t2".to_string(), SyncState::Synced),
            ("t1".to_string(), SyncState::Updated)
        ]
    );
    let notice = store.take_set_aside_notice().unwrap();
    assert!(
        notice.contains("can't be read") && notice.contains("set_aside.jsonl"),
        "{notice}"
    );
    assert_eq!(store.take_set_aside_notice(), None);

    // It works again, then breaks again: that is news.
    fs::remove_dir(store.set_aside_path()).unwrap();
    store.merge_snapshot(vec![task("t2", "Other")]).unwrap();
    assert!(
        store
            .take_set_aside_notice()
            .unwrap()
            .starts_with("1 change")
    );
    fs::remove_file(store.set_aside_path()).unwrap();
    fs::create_dir(store.set_aside_path()).unwrap();
    synced_then_edited(&store, "t1", "Mine");
    store.merge_snapshot(vec![task("t2", "Other")]).unwrap();
    assert!(store.take_set_aside_notice().is_some());
}

/// The size decides before the file is read: a full one costs nothing, even
/// if it already holds the row.
#[test]
fn a_full_file_is_not_searched() {
    let (store, _tmp) = store();
    synced_then_edited(&store, "t1", "Mine");
    let rows = store.load::<Task>().unwrap();
    assert!(store.set_aside(&rows, "why"));
    assert!(store.set_aside(&rows, "why"), "already in it");

    let mut text = fs::read_to_string(store.set_aside_path()).unwrap();
    text.push_str(&full_file());
    fs::write(store.set_aside_path(), text).unwrap();

    assert!(!store.set_aside(&rows, "why"));
}

#[test]
fn records_append_after_a_cut_off_line_and_are_not_repeated() {
    let (store, _tmp) = store();
    fs::write(store.set_aside_path(), "{\"cut\":").unwrap();
    synced_then_edited(&store, "t1", "Mine");
    let rows = store.load::<Task>().unwrap();

    assert!(store.set_aside(&rows, "why"));
    assert!(store.set_aside(&rows, "why"));

    let text = fs::read_to_string(store.set_aside_path()).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], "{\"cut\":");
    let row: WithSync<Task> = serde_json::from_value(
        serde_json::from_str::<serde_json::Value>(lines[1]).unwrap()["row"].take(),
    )
    .unwrap();
    assert_eq!(row.entity.title, "Mine");
}

#[cfg(unix)]
#[test]
fn the_file_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let (store, _tmp) = store();
    synced_then_edited(&store, "t1", "Mine");
    store.merge_snapshot(Vec::<Task>::new()).unwrap();
    let mode = fs::metadata(store.set_aside_path())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

/// The app died before it could say so: the next start does, once.
#[test]
fn a_notice_not_shown_before_a_crash_is_shown_after_it() {
    let (store, tmp) = store();
    let reopen = || Store::new_at(tmp.path().to_path_buf()).unwrap();
    synced_then_edited(&store, "t1", "Mine");
    store.merge_snapshot(Vec::<Task>::new()).unwrap();

    let words = reopen().take_set_aside_notice().unwrap();
    assert!(words.contains("1 change couldn't be synced"), "{words}");
    assert_eq!(reopen().take_set_aside_notice(), None, "told");

    synced_then_edited(&store, "t2", "Mine too");
    synced_then_edited(&store, "t3", "And this");
    store.merge_snapshot(Vec::<Task>::new()).unwrap();
    let words = reopen().take_set_aside_notice().unwrap();
    assert!(words.contains("2 changes"), "only the new ones: {words}");

    fs::remove_file(store.set_aside_path()).unwrap();
    assert_eq!(reopen().take_set_aside_notice(), None, "tidied up");
}
