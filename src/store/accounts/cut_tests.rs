use super::*;
use serde_json::{Value, json};
use std::fs;

const DAY: &str = "2099-01-01";

fn row(id: &str, state: &str, fields: &Value) -> Value {
    let mut row = json!({"id": id, "title": id, "name": id, "order": "0|hz",
        "_sync": {"syncState": state, "locallyModifiedAt": "2026-12-01T00:00:00Z"}});
    let fields = fields.as_object().unwrap().clone();
    row.as_object_mut().unwrap().extend(fields);
    row
}

/// Every kind has a synced row `gone` and a new one, `here`.
fn cut(tasks: &[(&str, Value)]) -> (tempfile::TempDir, Store) {
    let dir = tempfile::TempDir::new().unwrap();
    let store = Store::new_at(dir.path().to_path_buf()).unwrap();
    let both = |kind: &str, fields: &Value| {
        let rows = json!([
            row(&format!("{kind}-gone"), "synced", &json!({})),
            row(&format!("{kind}-here"), "new", fields)
        ]);
        fs::write(dir.path().join(format!("{kind}s.json")), rows.to_string()).unwrap();
    };
    both("area", &json!({}));
    both(
        "project",
        &json!({"areaId": "area-gone", "areaName": "x",
        "copyAttachmentsFrom": {"type": "task", "id": "task-gone"}}),
    );
    both("tag", &json!({"parentId": "tag-gone"}));
    both(
        "plan",
        &json!({"taskIds": ["task-gone", "here"], "projectIds": ["project-gone", "project-here"]}),
    );
    let mut rows = vec![row("task-gone", "updated", &json!({}))];
    rows.extend(tasks.iter().map(|(id, fields)| row(id, "new", fields)));
    fs::write(dir.path().join("tasks.json"), json!(rows).to_string()).unwrap();
    store
        .keep_only_never_sent(&HashSet::from(["in-account".to_string()]))
        .unwrap();
    (dir, store)
}

fn task(fields: Value) -> Option<Task> {
    let (_dir, store) = cut(&[("here", json!({})), ("it", fields)]);
    let mut tasks = store.load_workspace().unwrap().tasks;
    assert!(tasks.iter().all(|t| t.id != "task-gone"));
    tasks.retain(|t| t.id == "it");
    tasks.pop()
}

#[test]
fn rows_name_only_rows_that_are_kept() {
    let (_dir, store) = cut(&[("here", json!({}))]);
    let data = store.load_workspace().unwrap();
    assert_eq!(data.areas.len(), 1);
    assert_eq!(data.projects.len(), 1);
    assert_eq!(data.projects[0].area_id, None);
    assert_eq!(data.projects[0].area_name, None);
    assert_eq!(data.projects[0].copy_attachments_from, None);
    assert_eq!(data.tags.len(), 1);
    assert_eq!(data.tags[0].parent_id, None);
    let plans = store.load::<Plan>().unwrap();
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].entity.task_ids, ["here"]);
    assert_eq!(plans[0].entity.project_ids, ["project-here"]);
}

/// Each of these would be in no list at all.
#[test]
fn a_task_that_loses_its_place_goes_to_the_inbox() {
    for place in [
        json!({"projectId": "project-gone", "projectName": "x"}),
        json!({"areaId": "area-gone", "areaName": "x"}),
        json!({"parentId": "task-gone"}),
        json!({"parentId": "task-gone", "projectId": "project-gone", "isTemplate": true}),
    ] {
        let task = task(place.clone()).unwrap();
        assert!(task.is_in_inbox && !task.is_template, "{place}");
        let names = (task.project_id, task.area_id, task.parent_id);
        assert_eq!(names, (None, None, None), "{place}");
        assert_eq!((task.project_name, task.area_name), (None, None), "{place}");
    }
    let dated = task(json!({"projectId": "project-gone", "startDate": DAY})).unwrap();
    assert!(dated.is_anytime && !dated.is_in_inbox);
    assert_eq!(dated.start_date.as_deref(), Some(DAY));
}

#[test]
fn a_task_that_still_has_a_place_keeps_it() {
    let someday = task(json!({"projectId": "project-gone", "isInSomedayMaybe": true})).unwrap();
    assert!(someday.is_in_someday_maybe && !someday.is_in_inbox);
    for place in [
        json!({"projectId": "project-here", "areaId": "area-gone"}),
        json!({"projectId": "project-gone", "areaId": "area-here"}),
        json!({"parentId": "here", "projectId": "project-gone"}),
        json!({"parentId": "task-gone", "projectId": "project-here"}),
        json!({}),
    ] {
        assert!(!task(place.clone()).unwrap().is_in_inbox, "{place}");
    }
}

#[test]
fn tags_that_are_gone_come_off() {
    let tags = json!([{"id": "tag-gone", "name": "a"},
        {"id": "tag-here", "name": "b", "parentId": "tag-gone"}]);
    let tags = task(json!({"tags": tags})).unwrap().tags;
    assert_eq!(tags.len(), 1);
    assert_eq!((tags[0].name.as_str(), &tags[0].parent_id), ("b", &None));
}

#[test]
fn a_header_goes_with_its_project() {
    let header = |project: &str| task(json!({"type": "header", "projectId": project}));
    assert!(header("project-gone").is_none());
    assert!(header("project-here").is_some());
}

/// It isn't stored here yet, but the next pull brings it.
#[test]
fn a_row_may_name_what_is_in_the_account() {
    let kept = task(json!({"projectId": "in-account", "projectName": "P"})).unwrap();
    assert_eq!(kept.project_id.as_deref(), Some("in-account"));
    assert_eq!(kept.project_name.as_deref(), Some("P"));
    let kept = task(json!({"parentId": "in-account"})).unwrap();
    assert_eq!(kept.parent_id.as_deref(), Some("in-account"));
}

/// Versions up to 0.2.1 left it nowhere else.
#[test]
fn a_tag_that_is_only_on_a_task_goes_along() {
    let tag = json!({"id": "typed", "name": "calls",
        "customColor": "#6b7280", "textColor": "#ffffff"});
    let (_dir, store) = cut(&[("it", json!({"tags": [tag]}))]);
    let data = store.load_workspace().unwrap();
    assert!(data.tags.iter().any(|t| t.id == "typed"));
    assert_eq!(data.tasks[0].tags[0].id, "typed");
}
