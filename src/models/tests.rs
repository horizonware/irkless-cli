use super::*;

#[test]
fn task_options_round_trip_verbatim_with_unknown_keys() {
    let json = serde_json::json!({
        "id": "t1", "title": "T", "projectId": null, "areaId": null,
        "loggedParentTitle": "Parent",
        "options": {
            "subtaskCompletion": "independent",
            "onComplete": [{"action": "createTask", "title": "Next"}],
            "futureKey": {"nested": [1, 2, 3]}
        }
    });
    let task: Task = serde_json::from_value(json.clone()).unwrap();
    assert!(task.is_completion_independent());
    assert_eq!(task.logged_parent_title.as_deref(), Some("Parent"));
    assert!(!task.options_edited);
    let stored = serde_json::to_value(&task).unwrap();
    assert_eq!(stored["options"], json["options"]);
    assert!(
        stored.get("_optionsEdited").is_none(),
        "marker absent while false"
    );
}

#[test]
fn switching_the_completion_option_keeps_every_other_key() {
    let mut task = Task {
        options: Some(serde_json::json!({"onComplete": [{"a": 1}], "x": true})),
        ..Task::default()
    };
    task.set_completion_independent(true);
    assert!(task.is_completion_independent());
    assert!(task.options_edited);
    assert_eq!(
        task.options.as_ref().unwrap()["onComplete"],
        serde_json::json!([{"a": 1}])
    );
    task.set_completion_independent(false);
    assert_eq!(
        task.options,
        Some(serde_json::json!({"onComplete": [{"a": 1}], "x": true})),
        "mirror removes the key"
    );
    let mut plain = Task::default();
    plain.set_completion_independent(false);
    assert!(
        plain.options.is_none() && !plain.options_edited,
        "no-op stays untouched"
    );
    for mirror in [
        None,
        Some(serde_json::json!(null)),
        Some(serde_json::json!({})),
    ] {
        let t = Task {
            options: mirror,
            ..Task::default()
        };
        assert!(!t.is_completion_independent());
    }
}

#[test]
fn test_task_deserialize_from_api_json() {
    let json = serde_json::json!({
        "id": "task-1",
        "title": "Buy groceries",
        "isCompleted": false,
        "isFlagged": true,
        "isInToday": true,
        "isInInbox": false,
        "isAnytime": false,
        "projectId": "proj-1",
        "tags": [],
        "notes": "Don't forget milk"
    });
    let task: Task = serde_json::from_value(json).unwrap();
    assert_eq!(task.id, "task-1");
    assert_eq!(task.title, "Buy groceries");
    assert!(!task.is_completed);
    assert!(task.is_flagged);
    assert!(task.is_in_today);
    assert_eq!(task.project_id, Some("proj-1".to_string()));
    assert_eq!(task.notes, Some("Don't forget milk".to_string()));
}

#[test]
fn test_task_deserialize_minimal() {
    // Only required fields — all #[serde(default)] fields should default
    let json = serde_json::json!({
        "id": "task-2",
        "title": "Minimal task"
    });
    let task: Task = serde_json::from_value(json).unwrap();
    assert_eq!(task.id, "task-2");
    assert!(!task.is_completed);
    assert!(!task.is_flagged);
    assert!(!task.is_in_today);
    assert!(task.project_id.is_none());
    assert!(task.tags.is_empty());
    assert!(task.attachments.is_empty());
}

#[test]
fn test_task_serialize_roundtrip() {
    let json = serde_json::json!({
        "id": "task-rt",
        "title": "Roundtrip",
        "isCompleted": true,
        "isFlagged": false,
        "dueDate": "2025-12-25T00:00:00Z"
    });
    let task: Task = serde_json::from_value(json).unwrap();
    let serialized = serde_json::to_value(&task).unwrap();
    let task2: Task = serde_json::from_value(serialized).unwrap();
    assert_eq!(task.id, task2.id);
    assert_eq!(task.title, task2.title);
    assert_eq!(task.is_completed, task2.is_completed);
    assert_eq!(task.due_date, task2.due_date);
}

#[test]
fn test_project_deserialize() {
    let json = serde_json::json!({
        "id": "proj-1",
        "name": "Home Renovation",
        "areaId": "area-1",
        "isOverdueForReview": true,
        "isDueSoonForReview": false
    });
    let proj: Project = serde_json::from_value(json).unwrap();
    assert_eq!(proj.name, "Home Renovation");
    assert_eq!(proj.area_id, Some("area-1".to_string()));
    assert!(proj.is_overdue_for_review);
}

#[test]
fn trash_fields_round_trip_unchanged_on_task_and_project() {
    let task: Task = serde_json::from_value(serde_json::json!({
        "id": "t1",
        "title": "Binned",
        "isTrashed": true,
        "trashedAt": "2026-09-01T10:00:00+00:00",
        "trashedBatchId": "batch-1"
    }))
    .unwrap();
    assert!(task.is_trashed);
    assert_eq!(
        task.trashed_at.as_deref(),
        Some("2026-09-01T10:00:00+00:00")
    );
    assert_eq!(task.trashed_batch_id.as_deref(), Some("batch-1"));
    let out = serde_json::to_value(&task).unwrap();
    assert_eq!(out["isTrashed"], true);
    assert_eq!(out["trashedAt"], "2026-09-01T10:00:00+00:00");
    assert_eq!(out["trashedBatchId"], "batch-1");

    let project: Project = serde_json::from_value(serde_json::json!({
        "id": "p1",
        "name": "Binned project",
        "isTrashed": true,
        "trashedAt": "2026-09-01T10:00:00+00:00",
        "trashedBatchId": "batch-1"
    }))
    .unwrap();
    assert!(project.is_trashed);
    let out = serde_json::to_value(&project).unwrap();
    assert_eq!(out["isTrashed"], true);
    assert_eq!(out["trashedBatchId"], "batch-1");
}

#[test]
fn trash_fields_default_when_absent_or_null() {
    // Item responses omit null keys; the sync payload sends them as null.
    let absent: Task = serde_json::from_value(serde_json::json!({
        "id": "t1",
        "title": "Live"
    }))
    .unwrap();
    assert!(!absent.is_trashed);
    assert!(absent.trashed_at.is_none());
    assert!(absent.trashed_batch_id.is_none());

    let nulls: Task = serde_json::from_value(serde_json::json!({
        "id": "t1",
        "title": "Live",
        "isTrashed": false,
        "trashedAt": null,
        "trashedBatchId": null
    }))
    .unwrap();
    assert!(!nulls.is_trashed);
    assert!(nulls.trashed_at.is_none());
    assert!(nulls.trashed_batch_id.is_none());

    let project: Project = serde_json::from_value(serde_json::json!({
        "id": "p1",
        "name": "Live",
        "trashedAt": null
    }))
    .unwrap();
    assert!(!project.is_trashed);
    assert!(project.trashed_at.is_none());
}

#[test]
fn test_area_deserialize() {
    let json = serde_json::json!({
        "id": "area-1",
        "name": "Personal"
    });
    let area: Area = serde_json::from_value(json).unwrap();
    assert_eq!(area.name, "Personal");
    assert!(area.notes.is_none());
}

#[test]
fn test_tag_with_hierarchy() {
    let json = serde_json::json!({
        "id": "tag-child",
        "name": "Subtag",
        "parentId": "tag-parent",
        "customColor": "#ff0000"
    });
    let tag: Tag = serde_json::from_value(json).unwrap();
    assert_eq!(tag.parent_id, Some("tag-parent".to_string()));
    assert_eq!(tag.custom_color, Some("#ff0000".to_string()));
}

#[test]
fn legacy_colour_class_renders_when_no_custom_colour() {
    let tag: Tag = serde_json::from_value(serde_json::json!({
        "id": "t", "name": "Old", "colorStyleClass": "tag_colour_3"
    }))
    .unwrap();
    assert_eq!(tag.display_color(), Some("#10B981"));
    let custom = Tag {
        custom_color: Some("#112233".to_string()),
        ..tag.clone()
    };
    assert_eq!(custom.display_color(), Some("#112233"));
    let unknown = Tag {
        color_style_class: Some("nope".to_string()),
        ..Tag::default()
    };
    assert_eq!(unknown.display_color(), None);
}

#[test]
fn test_collection_deserialize() {
    let json = serde_json::json!({
        "id": "col-1",
        "name": "Errands",
        "icon": "🛒",
        "filterRules": {"rules": [{"field": "tags", "operator": "contains_any", "value": ["t1"]}]},
        "matchLogic": "all",
        "sortOrder": 3
    });
    let collection: Collection = serde_json::from_value(json).unwrap();
    assert_eq!(collection.id, "col-1");
    assert_eq!(collection.name, "Errands");
    assert_eq!(collection.icon.as_deref(), Some("🛒"));
    assert_eq!(collection.match_logic.as_deref(), Some("all"));
    assert_eq!(collection.sort_order, 3);
    assert!(collection.filter_rules.is_some());
}

#[test]
fn test_collection_deserialize_minimal() {
    let json = serde_json::json!({"id": "c1", "name": "Focus"});
    let collection: Collection = serde_json::from_value(json).unwrap();
    assert!(collection.icon.is_none());
    assert!(collection.filter_rules.is_none());
    assert_eq!(collection.sort_order, 0);
}

#[test]
fn plan_round_trip_keeps_unknown_option_keys() {
    let json = serde_json::json!({
        "id": "p1", "name": "Weekend", "glyph": "coffee",
        "options": {"includeDue": true, "futureKey": [1, 2]},
        "sortOrder": 2, "isActive": true,
        "taskIds": ["t1"], "projectIds": ["pr1"],
        "deletedAt": null, "createdAt": "2026-09-09T08:53:23+00:00"
    });
    let plan: Plan = serde_json::from_value(json).unwrap();
    assert!(plan.is_active);
    assert_eq!(plan.task_ids, vec!["t1"]);
    let back = serde_json::to_value(&plan).unwrap();
    assert_eq!(back["options"]["futureKey"], serde_json::json!([1, 2]));
    assert_eq!(back["options"]["includeDue"], serde_json::json!(true));
}

#[test]
fn area_cue_color_is_optional_nullable_and_round_trips() {
    let old_cache = serde_json::json!({"id": "a1", "name": "Home"});
    let area: Area = serde_json::from_value(old_cache).unwrap();
    assert_eq!(area.cue_color, None);

    let cleared = serde_json::json!({"id": "a1", "name": "Home", "cueColor": null});
    let area: Area = serde_json::from_value(cleared).unwrap();
    assert_eq!(area.cue_color, None);

    let cued = serde_json::json!({"id": "a1", "name": "Home", "cueColor": "#0F766E"});
    let area: Area = serde_json::from_value(cued).unwrap();
    assert_eq!(area.cue_color.as_deref(), Some("#0F766E"));
    let back = serde_json::to_value(&area).unwrap();
    assert_eq!(back["cueColor"], "#0F766E");
}

/// Wire-shape samples for the fields that went from strings / raw JSON to
/// types: known values, the empty default, values this build doesn't know,
/// and absent keys. Shapes from `TaskPresenter.php` (reminders), the dev
/// server (recurrence, 2026-10-13) and `conversion.rs` (copy source).
fn typed_field_samples() -> serde_json::Value {
    serde_json::json!({
        "tasks": [
            {"id": "r1", "title": "Schedule", "recurrence": {
                "repeatMode": "schedule", "rruleString": "FREQ=WEEKLY;BYDAY=MO,TH",
                "dateAnchor": "due_date", "timezone": "Europe/London"}},
            {"id": "r2", "title": "On completion", "recurrence": {
                "repeatMode": "on_completion", "rruleString": "FREQ=DAILY",
                "completionIntervalDays": 3}},
            {"id": "r3", "title": "Unknown mode", "recurrence": {"repeatMode": "lunar"}},
            {"id": "r4", "title": "No mode", "recurrence": {"rruleString": "FREQ=YEARLY"}},
            {"id": "m1", "title": "Reminders", "reminders": [
                {"id": "0190a1b2-0000-7000-8000-000000000001",
                 "scheduledAt": "2026-10-20T09:00:00+00:00", "message": null, "isSent": false},
                {"id": "0190a1b2-0000-7000-8000-000000000002",
                 "scheduledAt": "2026-10-21T09:00:00+00:00", "message": "Call",
                 "isSent": true, "snoozedUntil": "2026-10-21T10:00:00+00:00"}
            ]},
            {"id": "c1", "title": "From project",
             "_copyAttachmentsFrom": {"type": "project", "id": "p9"}},
            {"id": "c2", "title": "From the future",
             "_copyAttachmentsFrom": {"type": "note", "id": "n1"}}
        ],
        "projects": [
            {"id": "p1", "name": "From task", "_copyAttachmentsFrom": {"type": "task", "id": "t9"}}
        ]
    })
}

/// Serialise every task/project in `mock_data.json` plus the typed-field
/// samples, and pin the exact bytes. Written BEFORE `repeat_mode`,
/// `CopyAttachmentsFrom.kind` and `Task.reminders` got types: the types
/// must leave the wire byte-identical, unknown values included.
#[test]
fn typed_fields_serialise_byte_identically() {
    use sha2::{Digest, Sha256};
    let mock: serde_json::Value =
        serde_json::from_str(include_str!("../../mock_data.json")).unwrap();
    let samples = typed_field_samples();
    let mut out = String::new();
    for source in [&mock, &samples] {
        let tasks: Vec<Task> = serde_json::from_value(source["tasks"].clone()).unwrap();
        let projects: Vec<Project> = serde_json::from_value(source["projects"].clone()).unwrap();
        out.push_str(&serde_json::to_string(&tasks).unwrap());
        out.push_str(&serde_json::to_string(&projects).unwrap());
    }
    // Spot checks that read without the hash.
    assert!(out.contains(r#""repeatMode":"lunar""#), "unknown mode kept");
    assert!(
        out.contains(r#""snoozedUntil":"2026-10-21T10:00:00+00:00""#),
        "unknown key kept"
    );
    assert!(out.contains(r#""_copyAttachmentsFrom":{"type":"note","id":"n1"}"#));
    let digest = format!("{:x}", Sha256::digest(out.as_bytes()));
    assert_eq!(
        digest, "067fda9d77b264eecadd8ab387d18306f6cd9d7ffee49113d05a45a649772c7f",
        "serialised bytes changed"
    );
}

#[test]
fn repeat_mode_and_copy_source_map_known_values_and_keep_the_rest() {
    let mode = |s: &str| serde_json::from_value::<RepeatMode>(serde_json::json!(s)).unwrap();
    assert_eq!(mode("schedule"), RepeatMode::Schedule);
    assert_eq!(mode("on_completion"), RepeatMode::OnCompletion);
    assert_eq!(mode("lunar"), RepeatMode::Other("lunar".into()));
    assert_eq!(RepeatMode::default(), mode(""));
    for s in ["schedule", "on_completion", "lunar", ""] {
        assert_eq!(serde_json::to_value(mode(s)).unwrap(), serde_json::json!(s));
    }
    let source = |s: &str| serde_json::from_value::<CopySource>(serde_json::json!(s)).unwrap();
    assert_eq!(source("task"), CopySource::Task);
    assert_eq!(source("project"), CopySource::Project);
    assert_eq!(source("note"), CopySource::Other("note".into()));
    assert_eq!(
        serde_json::to_value(source("note")).unwrap(),
        serde_json::json!("note")
    );
}

#[test]
fn reminder_reads_the_presenter_shape_and_keeps_unknown_keys() {
    let tasks = typed_field_samples()["tasks"].clone();
    let tasks: Vec<Task> = serde_json::from_value(tasks).unwrap();
    let reminders = &tasks.iter().find(|t| t.id == "m1").unwrap().reminders;
    assert_eq!(reminders.len(), 2);
    assert!(!reminders[0].is_sent && reminders[0].message.is_none());
    assert_eq!(reminders[1].message.as_deref(), Some("Call"));
    assert_eq!(
        reminders[1].extra.get("snoozedUntil"),
        Some(&serde_json::json!("2026-10-21T10:00:00+00:00"))
    );
    assert!(reminders[0].extra.is_empty());
}

/// `cli-forecast-ghosts`: the slot and the rule's skips / stop come from the
/// server, are kept in the store, and are never pushed.
#[test]
fn recurrence_slot_fields_are_kept_read_only() {
    let template: Task = serde_json::from_value(serde_json::json!({
        "id": "tpl", "title": "T", "projectId": null, "areaId": null, "isTemplate": true,
        "recurrence": {"repeatMode": "schedule", "rruleString": "FREQ=DAILY",
            "exdates": ["2027-01-05"], "stoppedAt": "2027-01-06T10:00:00+00:00"},
    }))
    .unwrap();
    let rule = template.recurrence.as_ref().unwrap();
    assert_eq!(
        rule.exdates.as_deref(),
        Some(&["2027-01-05".to_string()][..])
    );
    assert_eq!(
        rule.stopped_at.as_deref(),
        Some("2027-01-06T10:00:00+00:00")
    );
    let stored = serde_json::to_value(&template).unwrap();
    assert_eq!(
        stored["recurrence"]["exdates"],
        serde_json::json!(["2027-01-05"])
    );

    let empty: RecurrenceRule = serde_json::from_value(serde_json::json!({"exdates": []})).unwrap();
    assert_eq!(empty.exdates, Some(vec![]), "known: nothing skipped");
    let stale: RecurrenceRule = serde_json::from_value(serde_json::json!({})).unwrap();
    assert_eq!(stale.exdates, None, "unknown");
    assert!(
        serde_json::to_value(&stale)
            .unwrap()
            .get("exdates")
            .is_none()
    );

    let instance: Task = serde_json::from_value(serde_json::json!({
        "id": "i", "title": "I", "projectId": null, "areaId": null,
        "templateId": "tpl", "occurrenceDate": "2027-01-04",
    }))
    .unwrap();
    assert_eq!(instance.occurrence_date.as_deref(), Some("2027-01-04"));
    assert_eq!(
        serde_json::to_value(&instance).unwrap()["occurrenceDate"],
        "2027-01-04"
    );
    for task in [&template, &instance] {
        let crate::sync::payload::UpsertPayload::Task(payload) =
            crate::sync::payload::task_to_api_json(task)
        else {
            panic!("a task payload");
        };
        let body = serde_json::to_value(payload).unwrap();
        for key in ["occurrenceDate", "exdates", "stoppedAt", "recurrence"] {
            assert!(body.get(key).is_none(), "{key} is never pushed");
        }
    }
}
