//! Conversion from local domain models to backend upsert payloads.
//!
//! These builders deliberately do not serialize the full domain models. Upsert
//! IDs live in the URL path, server-managed/read-only fields are omitted, and
//! relation objects such as `Task::tags` are flattened to request fields such
//! as `tagIds`. Keeping this boundary explicit mirrors the frontend
//! `prepare*ForApi` helpers and prevents accidental writes of cached server
//! metadata.

use crate::core::commands::project_date_part;
use crate::models::{Area, Collection, CopyAttachmentsFrom, Plan, Project, Tag, Task};
use serde::Serialize;
use serde_json::json;

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub(crate) enum UpsertPayload {
    Task(TaskApiPayload),
    Area(AreaApiPayload),
    Project(ProjectApiPayload),
    Tag(TagApiPayload),
    Collection(CollectionApiPayload),
    Plan(PlanApiPayload),
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaskApiPayload {
    pub title: String,
    pub notes: Option<String>,
    pub is_completed: bool,
    pub completion: Option<f32>,
    pub completed_at: Option<String>,
    pub start_date: Option<String>,
    pub due_date: Option<String>,
    pub is_flagged: bool,
    pub area_id: Option<String>,
    pub project_id: Option<String>,
    pub tag_ids: Vec<String>,
    pub is_in_inbox: bool,
    pub is_in_today: bool,
    pub is_anytime: bool,
    pub is_in_someday_maybe: bool,
    pub is_waiting_for: bool,
    pub is_delegated: bool,
    pub parent_id: Option<String>,
    pub order: Option<String>,
    pub is_logged: bool,
    #[serde(rename = "type")]
    pub task_type: Option<crate::models::TaskType>,
    // Trash fields travel on every upsert: omitting them from a later edit
    // would PUT the row back without the flag and un-trash it server-side.
    pub is_trashed: bool,
    pub trashed_at: Option<String>,
    pub trashed_batch_id: Option<String>,
    /// Sent only when the task form changed an option: the server replaces
    /// the whole object when the key is present and leaves it untouched when
    /// absent, so omitting it keeps web-set options (`onComplete`) intact.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copy_attachments_from: Option<CopyAttachmentsFrom>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AreaApiPayload {
    pub name: String,
    pub notes: Option<String>,
    pub order: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectApiPayload {
    pub name: String,
    pub description: Option<String>,
    pub area_id: Option<String>,
    pub order: Option<String>,
    pub review_interval: Option<i32>,
    pub last_reviewed_at: Option<String>,
    pub is_trashed: bool,
    pub trashed_at: Option<String>,
    pub trashed_batch_id: Option<String>,
    /// Sent only when edited (`Project.edits`); `Some(None)` clears.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_flagged: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_date: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due_date: Option<Option<String>>,
    /// Sent only when the CLI changed it (`edits.someday`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_someday_maybe: Option<bool>,
    /// Sent only when the CLI changed completion (`edits.completion`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_completed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_logged: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copy_attachments_from: Option<CopyAttachmentsFrom>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TagApiPayload {
    pub name: String,
    pub custom_color: Option<String>,
    pub parent_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CollectionApiPayload {
    pub name: String,
    pub icon: Option<String>,
    pub match_logic: String,
    pub sort_order: i64,
    pub filter_rules: serde_json::Value,
}

/// A whole plan (`cli-plans` D3): every write sends every field, so the
/// server's copy is exactly the local one. `options` goes back verbatim —
/// keys this client does not know survive (the server also merges shallowly).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PlanApiPayload {
    pub name: String,
    pub glyph: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<serde_json::Value>,
    pub sort_order: i64,
    pub is_active: bool,
    pub task_ids: Vec<String>,
    pub project_ids: Vec<String>,
}

pub(crate) fn plan_to_api_json(plan: &Plan) -> UpsertPayload {
    UpsertPayload::Plan(PlanApiPayload {
        name: plan.name.clone(),
        glyph: plan.glyph.clone(),
        options: plan.options.clone(),
        sort_order: plan.sort_order,
        is_active: plan.is_active,
        task_ids: plan.task_ids.clone(),
        project_ids: plan.project_ids.clone(),
    })
}

/// Convert a Task to an API body. `id` is intentionally excluded — it lives in the URL path.
pub(crate) fn task_to_api_json(task: &Task) -> UpsertPayload {
    UpsertPayload::Task(TaskApiPayload {
        title: task.title.clone(),
        notes: task.notes.clone(),
        is_completed: task.is_completed,
        completion: task.completion,
        completed_at: task.completed_at.clone(),
        start_date: task.start_date.clone(),
        due_date: task.due_date.clone(),
        is_flagged: task.is_flagged,
        area_id: task.area_id.clone(),
        project_id: task.project_id.clone(),
        tag_ids: task.tags.iter().map(|t| t.id.clone()).collect(),
        is_in_inbox: task.is_in_inbox,
        is_in_today: task.is_in_today,
        is_anytime: task.is_anytime,
        is_in_someday_maybe: task.is_in_someday_maybe,
        is_waiting_for: task.is_waiting_for,
        is_delegated: task.is_delegated,
        parent_id: task.parent_id.clone(),
        order: task.order.clone(),
        is_logged: task.is_logged,
        task_type: task.task_type,
        is_trashed: task.is_trashed,
        trashed_at: task.trashed_at.clone(),
        trashed_batch_id: task.trashed_batch_id.clone(),
        options: if task.options_edited {
            Some(task.options.clone().unwrap_or(serde_json::Value::Null))
        } else {
            None
        },
        copy_attachments_from: task.copy_attachments_from.clone(),
    })
}

pub(crate) fn area_to_api_json(area: &Area) -> UpsertPayload {
    UpsertPayload::Area(AreaApiPayload {
        name: area.name.clone(),
        notes: area.notes.clone(),
        order: area.order.clone(),
    })
}

pub(crate) fn project_to_api_json(project: &Project) -> UpsertPayload {
    let edits = project.edits;
    UpsertPayload::Project(ProjectApiPayload {
        name: project.name.clone(),
        description: project.description.clone(),
        area_id: project.area_id.clone(),
        order: project.order.clone(),
        review_interval: project.review_interval,
        last_reviewed_at: project.last_reviewed_at.clone(),
        is_trashed: project.is_trashed,
        trashed_at: project.trashed_at.clone(),
        trashed_batch_id: project.trashed_batch_id.clone(),
        notes: edits.notes.then(|| project.notes.clone()),
        is_flagged: edits.flag.then_some(project.is_flagged),
        start_date: edits
            .start
            .then(|| project_date_part(project.start_date.as_deref())),
        due_date: edits
            .due
            .then(|| project_date_part(project.due_date.as_deref())),
        is_someday_maybe: edits.someday.then_some(project.is_someday_maybe),
        is_completed: edits.completion.then_some(project.is_completed),
        completed_at: edits.completion.then(|| project.completed_at.clone()),
        is_logged: edits.completion.then_some(project.is_logged),
        copy_attachments_from: project.copy_attachments_from.clone(),
    })
}

pub(crate) fn tag_to_api_json(tag: &Tag) -> UpsertPayload {
    UpsertPayload::Tag(TagApiPayload {
        name: tag.name.clone(),
        custom_color: tag.custom_color.clone(),
        parent_id: tag.parent_id.clone(),
    })
}

/// Convert a Collection to an API body. Absent `matchLogic`/`filterRules`
/// normalise to the web defaults (`all` / `{"rules": []}`).
pub(crate) fn collection_to_api_json(collection: &Collection) -> UpsertPayload {
    UpsertPayload::Collection(CollectionApiPayload {
        name: collection.name.clone(),
        icon: collection.icon.clone(),
        match_logic: collection
            .match_logic
            .clone()
            .unwrap_or_else(|| "all".to_string()),
        sort_order: collection.sort_order,
        filter_rules: collection
            .filter_rules
            .clone()
            .unwrap_or_else(|| json!({"rules": []})),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::TaskType;
    use serde_json::{Value, json};

    fn assert_omits_id(value: &Value) {
        assert!(
            value.get("id").is_none(),
            "upsert payload must keep id in the URL path only"
        );
    }

    #[test]
    fn task_payload_never_carries_the_repeat_rule_or_template_flags() {
        let task = Task {
            id: "t".to_string(),
            title: "Water plants".to_string(),
            is_template: true,
            is_recurring: true,
            template_id: Some("tpl".to_string()),
            instance_number: Some(2),
            recurrence: Some(crate::models::RecurrenceRule {
                repeat_mode: crate::models::RepeatMode::Schedule,
                rrule_string: "FREQ=WEEKLY;BYDAY=MO,TH".to_string(),
                ..Default::default()
            }),
            ..Task::default()
        };
        let value = serde_json::to_value(task_to_api_json(&task)).unwrap();
        for key in [
            "recurrence",
            "isTemplate",
            "isRecurring",
            "templateId",
            "instanceNumber",
        ] {
            assert!(value.get(key).is_none(), "{key} must never be sent");
        }
    }

    #[test]
    fn task_payload_uses_backend_field_names_and_omits_id() {
        let task = Task {
            id: "task-1".to_string(),
            title: "Write payload tests".to_string(),
            notes: Some("typed body".to_string()),
            completion: Some(0.5),
            area_id: Some("area-1".to_string()),
            project_id: Some("project-1".to_string()),
            tags: vec![Tag {
                id: "tag-1".to_string(),
                name: "Rust".to_string(),
                ..Default::default()
            }],
            task_type: Some(TaskType::Task),
            ..Default::default()
        };

        let value = serde_json::to_value(task_to_api_json(&task)).unwrap();

        assert_eq!(value["title"], "Write payload tests");
        assert_eq!(value["areaId"], "area-1");
        assert_eq!(value["projectId"], "project-1");
        assert_eq!(value["tagIds"], json!(["tag-1"]));
        assert_eq!(value["type"], "task");
        assert_omits_id(&value);
    }

    #[test]
    fn task_payload_sends_options_only_after_a_form_edit() {
        let mut task = Task {
            id: "task-1".to_string(),
            title: "Renamed".to_string(),
            options: Some(json!({"onComplete": [{"action": "createTask"}]})),
            logged_parent_title: Some("Never sent".to_string()),
            ..Default::default()
        };
        let value = serde_json::to_value(task_to_api_json(&task)).unwrap();
        assert!(
            value.get("options").is_none(),
            "an unrelated edit sends no options key"
        );
        assert!(value.get("loggedParentTitle").is_none());

        task.set_completion_independent(true);
        let value = serde_json::to_value(task_to_api_json(&task)).unwrap();
        assert_eq!(
            value["options"],
            json!({"onComplete": [{"action": "createTask"}], "subtaskCompletion": "independent"})
        );
    }

    #[test]
    fn task_payload_carries_trash_fields_both_ways() {
        let trashed = Task {
            id: "task-1".to_string(),
            title: "Binned".to_string(),
            is_trashed: true,
            trashed_at: Some("2026-09-01T10:00:00+00:00".to_string()),
            trashed_batch_id: Some("batch-1".to_string()),
            ..Default::default()
        };
        let value = serde_json::to_value(task_to_api_json(&trashed)).unwrap();
        assert_eq!(value["isTrashed"], true);
        assert_eq!(value["trashedAt"], "2026-09-01T10:00:00+00:00");
        assert_eq!(value["trashedBatchId"], "batch-1");

        let live = Task {
            id: "task-2".to_string(),
            title: "Live".to_string(),
            ..Default::default()
        };
        let value = serde_json::to_value(task_to_api_json(&live)).unwrap();
        assert_eq!(value["isTrashed"], false);
        assert!(value["trashedAt"].is_null());
        assert!(value["trashedBatchId"].is_null());
    }

    #[test]
    fn project_payload_carries_trash_fields() {
        let project = Project {
            id: "project-1".to_string(),
            name: "Binned".to_string(),
            is_trashed: true,
            trashed_batch_id: Some("batch-1".to_string()),
            ..Default::default()
        };
        let value = serde_json::to_value(project_to_api_json(&project)).unwrap();
        assert_eq!(value["isTrashed"], true);
        assert_eq!(value["trashedBatchId"], "batch-1");
        assert!(value["trashedAt"].is_null());
    }

    #[test]
    fn stale_project_completion_state_is_never_sent() {
        // Only a completion the CLI made is sent; the server leaves omitted
        // fields untouched, so a stale cache can never un-log a project the
        // web just logged.
        let project = Project {
            id: "project-1".to_string(),
            name: "Done".to_string(),
            is_completed: true,
            completed_at: Some("2026-09-20T10:00:00+00:00".to_string()),
            is_logged: true,
            ..Project::default()
        };
        let value = serde_json::to_value(project_to_api_json(&project)).unwrap();
        for key in ["isCompleted", "completedAt", "isLogged"] {
            assert!(value.get(key).is_none(), "{key} must not be sent");
        }
    }

    #[test]
    fn project_completion_made_by_the_cli_is_sent_together() {
        let reopened = Project {
            id: "project-1".to_string(),
            name: "Done".to_string(),
            edits: crate::models::ProjectEdits {
                completion: true,
                ..Default::default()
            },
            ..Project::default()
        };
        let value = serde_json::to_value(project_to_api_json(&reopened)).unwrap();
        assert_eq!(value["isCompleted"], false);
        assert_eq!(value["isLogged"], false);
        assert!(
            value
                .get("completedAt")
                .is_some_and(serde_json::Value::is_null)
        );
    }

    const EDITABLE_KEYS: [&str; 5] = [
        "notes",
        "isFlagged",
        "startDate",
        "dueDate",
        "isSomedayMaybe",
    ];

    fn filled_project(edits: crate::models::ProjectEdits) -> Project {
        Project {
            id: "project-1".to_string(),
            name: "Website".to_string(),
            notes: Some("Web-edited notes".to_string()),
            is_flagged: true,
            start_date: Some("2026-11-01T00:00:00+00:00".to_string()),
            due_date: Some("2026-11-07".to_string()),
            edits,
            ..Project::default()
        }
    }

    #[test]
    fn project_payload_omits_unedited_web_fields() {
        // Hazard 1: a reorder/review/trash push of a stale cached row must not
        // overwrite notes, flag or dates the web changed since.
        let value = serde_json::to_value(project_to_api_json(&filled_project(
            crate::models::ProjectEdits::default(),
        )))
        .unwrap();
        for key in EDITABLE_KEYS {
            assert!(value.get(key).is_none(), "{key} must not be sent unedited");
        }
    }

    #[test]
    fn stale_cached_someday_is_never_sent() {
        let mut project = filled_project(crate::models::ProjectEdits {
            notes: true,
            ..Default::default()
        });
        project.is_someday_maybe = true;
        let value = serde_json::to_value(project_to_api_json(&project)).unwrap();
        assert!(value.get("isSomedayMaybe").is_none());
    }

    #[test]
    fn someday_made_by_the_cli_is_sent_with_the_cleared_start() {
        let mut project = filled_project(crate::models::ProjectEdits {
            someday: true,
            start: true,
            ..Default::default()
        });
        project.is_someday_maybe = true;
        project.start_date = None;
        let value = serde_json::to_value(project_to_api_json(&project)).unwrap();
        assert_eq!(value["isSomedayMaybe"], true);
        assert!(value["startDate"].is_null());
        project.is_someday_maybe = false;
        let value = serde_json::to_value(project_to_api_json(&project)).unwrap();
        assert_eq!(value["isSomedayMaybe"], false, "taking it out is sent too");
    }

    #[test]
    fn project_payload_sends_only_the_edited_fields() {
        let edits = crate::models::ProjectEdits {
            flag: true,
            start: true,
            ..Default::default()
        };
        let value = serde_json::to_value(project_to_api_json(&filled_project(edits))).unwrap();
        assert_eq!(value["isFlagged"], true);
        assert_eq!(value["startDate"], "2026-11-01", "date part only");
        assert!(value.get("notes").is_none());
        assert!(value.get("dueDate").is_none());
    }

    #[test]
    fn project_payload_sends_null_for_a_cleared_edited_field() {
        let mut project = filled_project(crate::models::ProjectEdits {
            notes: true,
            due: true,
            ..Default::default()
        });
        project.notes = None;
        project.due_date = None;
        let value = serde_json::to_value(project_to_api_json(&project)).unwrap();
        assert!(value.get("notes").is_some_and(serde_json::Value::is_null));
        assert!(value.get("dueDate").is_some_and(serde_json::Value::is_null));
    }

    #[test]
    fn project_edits_are_stored_locally_but_absent_from_server_copies() {
        let project = filled_project(crate::models::ProjectEdits {
            notes: true,
            ..Default::default()
        });
        let stored = serde_json::to_value(&project).unwrap();
        assert_eq!(stored["_edits"]["notes"], true, "survives a restart");
        let server_copy: Project = serde_json::from_value(serde_json::json!({
            "id": "project-1", "name": "Website", "areaId": null, "notes": "x"
        }))
        .unwrap();
        assert!(server_copy.edits.is_empty(), "adopting the push clears it");
        let plain = serde_json::to_value(filled_project(Default::default())).unwrap();
        assert!(plain.get("_edits").is_none());
    }

    #[test]
    fn project_payload_uses_backend_field_names_and_omits_id() {
        let project = Project {
            id: "project-1".to_string(),
            name: "Ship sync".to_string(),
            description: Some("Keep body typed".to_string()),
            area_id: Some("area-1".to_string()),
            review_interval: Some(7),
            last_reviewed_at: Some("2026-05-20T08:00:00Z".to_string()),
            ..Default::default()
        };

        let value = serde_json::to_value(project_to_api_json(&project)).unwrap();

        assert_eq!(value["name"], "Ship sync");
        assert_eq!(value["areaId"], "area-1");
        assert_eq!(value["reviewInterval"], 7);
        assert_eq!(value["lastReviewedAt"], "2026-05-20T08:00:00Z");
        assert_omits_id(&value);
    }

    #[test]
    fn area_payload_omits_id() {
        let area = Area {
            id: "area-1".to_string(),
            name: "Work".to_string(),
            notes: Some("Active".to_string()),
            order: Some("m".to_string()),
            ..Default::default()
        };

        let value = serde_json::to_value(area_to_api_json(&area)).unwrap();

        assert_eq!(value["name"], "Work");
        assert_eq!(value["notes"], "Active");
        assert_eq!(value["order"], "m");
        assert_omits_id(&value);
    }

    #[test]
    fn area_payload_never_carries_cue_color() {
        // The server keeps the cue when the key is absent and clears it on an
        // explicit null; the CLI cannot set a cue, so it must never send one.
        for cue in [Some("#0F766E".to_string()), None] {
            let area = Area {
                id: "area-1".to_string(),
                name: "Work".to_string(),
                cue_color: cue,
                ..Default::default()
            };
            let value = serde_json::to_value(area_to_api_json(&area)).unwrap();
            assert!(value.get("cueColor").is_none(), "cueColor must not be sent");
        }
    }

    #[test]
    fn collection_payload_uses_backend_field_names_and_omits_id() {
        let collection = Collection {
            id: "col-1".to_string(),
            name: "Deep Work".to_string(),
            icon: Some("folder".to_string()),
            match_logic: Some("any".to_string()),
            sort_order: 3,
            filter_rules: Some(json!({"rules": [
                {"field": "flagged", "operator": "equals", "value": true}
            ]})),
            ..Default::default()
        };

        let value = serde_json::to_value(collection_to_api_json(&collection)).unwrap();

        assert_eq!(value["name"], "Deep Work");
        assert_eq!(value["icon"], "folder");
        assert_eq!(value["matchLogic"], "any");
        assert_eq!(value["sortOrder"], 3);
        assert_eq!(value["filterRules"]["rules"][0]["field"], "flagged");
        assert_omits_id(&value);
    }

    #[test]
    fn collection_payload_defaults_match_logic_and_rules() {
        let collection = Collection {
            id: "col-1".to_string(),
            name: "Bare".to_string(),
            ..Default::default()
        };

        let value = serde_json::to_value(collection_to_api_json(&collection)).unwrap();

        assert_eq!(value["matchLogic"], "all");
        assert_eq!(value["filterRules"], json!({"rules": []}));
    }

    #[test]
    fn tag_payload_uses_backend_field_names_and_omits_id() {
        let tag = Tag {
            id: "tag-1".to_string(),
            name: "Urgent".to_string(),
            custom_color: Some("#ff0000".to_string()),
            parent_id: Some("parent-1".to_string()),
            ..Default::default()
        };

        let value = serde_json::to_value(tag_to_api_json(&tag)).unwrap();

        assert_eq!(value["name"], "Urgent");
        assert_eq!(value["customColor"], "#ff0000");
        assert_eq!(value["parentId"], "parent-1");
        assert_omits_id(&value);
    }

    #[test]
    fn tag_payload_never_sends_the_legacy_colour_class() {
        let tag = Tag {
            id: "tag-1".to_string(),
            name: "Old".to_string(),
            color_style_class: Some("tag_colour_3".to_string()),
            ..Default::default()
        };
        let value = serde_json::to_value(tag_to_api_json(&tag)).unwrap();
        assert!(value.get("colorStyleClass").is_none());
        assert!(value.get("textColor").is_none());
    }
}
