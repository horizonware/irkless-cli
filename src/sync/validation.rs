//! Validation for locally-edited records before they are pushed to the API.

use anyhow::{Result, bail};
use chrono::{DateTime, NaiveDate};
use uuid::Uuid;

use crate::core::collection_rules::validate_filter_rules_json;
use crate::models::{Area, Collection, Plan, Project, Tag, Task};

const NAME_MAX_CHARS: usize = 255;
const COLOR_MAX_CHARS: usize = 50;

pub(super) fn validate_entity_id(kind: &str, id: &str) -> Result<()> {
    if Uuid::parse_str(id).is_err() {
        bail!("{kind} id must be a UUID: {id}");
    }
    Ok(())
}

pub(super) fn validate_task(task: &Task) -> Result<()> {
    validate_entity_id("task", &task.id)?;
    validate_required_name("task title", &task.title)?;
    validate_optional_uuid("task areaId", task.area_id.as_deref())?;
    validate_optional_uuid("task projectId", task.project_id.as_deref())?;
    validate_optional_uuid("task parentId", task.parent_id.as_deref())?;
    if task.parent_id.as_deref() == Some(task.id.as_str()) {
        bail!("task parentId must not reference itself: {}", task.id);
    }
    for tag in &task.tags {
        validate_entity_id("task tagId", &tag.id)?;
    }
    validate_optional_date("task startDate", task.start_date.as_deref())?;
    validate_optional_date("task dueDate", task.due_date.as_deref())?;
    validate_optional_date("task completedAt", task.completed_at.as_deref())?;
    if let Some(completion) = task.completion
        && (!completion.is_finite() || !(0.0..=1.0).contains(&completion))
    {
        bail!("task completion must be between 0 and 1: {completion}");
    }
    Ok(())
}

pub(super) fn validate_area(area: &Area) -> Result<()> {
    validate_entity_id("area", &area.id)?;
    validate_required_name("area name", &area.name)
}

pub(super) fn validate_project(project: &Project) -> Result<()> {
    validate_entity_id("project", &project.id)?;
    validate_required_name("project name", &project.name)?;
    validate_optional_uuid("project areaId", project.area_id.as_deref())?;
    if let Some(interval) = project.review_interval
        && interval <= 0
    {
        bail!("project reviewInterval must be positive: {interval}");
    }
    validate_optional_date(
        "project lastReviewedAt",
        project.last_reviewed_at.as_deref(),
    )?;
    Ok(())
}

pub(super) fn validate_tag(tag: &Tag) -> Result<()> {
    validate_entity_id("tag", &tag.id)?;
    validate_required_name("tag name", &tag.name)?;
    validate_optional_uuid("tag parentId", tag.parent_id.as_deref())?;
    if tag.parent_id.as_deref() == Some(tag.id.as_str()) {
        bail!("tag parentId must not reference itself: {}", tag.id);
    }
    if let Some(color) = &tag.custom_color {
        if color.chars().count() > COLOR_MAX_CHARS {
            bail!("tag customColor is too long");
        }
        if !is_hex_color(color) {
            bail!("tag customColor must be a #RRGGBB hex color: {color}");
        }
    }
    Ok(())
}

pub(super) fn validate_collection(collection: &Collection) -> Result<()> {
    validate_entity_id("collection", &collection.id)?;
    validate_required_name("collection name", &collection.name)?;
    if let Some(match_logic) = collection.match_logic.as_deref()
        && !matches!(match_logic, "all" | "any")
    {
        bail!("collection matchLogic must be 'all' or 'any': {match_logic}");
    }
    validate_filter_rules_json(collection.filter_rules.as_ref())
}

/// Server caps (`PlanDTO`): glyph ≤ 50 chars, ≤ 500 members per list.
const PLAN_GLYPH_MAX_CHARS: usize = 50;
const PLAN_MAX_MEMBERS: usize = 500;

pub(super) fn validate_plan(plan: &Plan) -> Result<()> {
    validate_entity_id("plan", &plan.id)?;
    validate_required_name("plan name", &plan.name)?;
    if plan
        .glyph
        .as_deref()
        .is_some_and(|g| g.chars().count() > PLAN_GLYPH_MAX_CHARS)
    {
        bail!("plan glyph must be at most {PLAN_GLYPH_MAX_CHARS} characters");
    }
    if plan.sort_order < 0 {
        bail!("plan sortOrder must be zero or positive");
    }
    for (field, ids) in [
        ("taskIds", &plan.task_ids),
        ("projectIds", &plan.project_ids),
    ] {
        if ids.len() > PLAN_MAX_MEMBERS {
            bail!("plan {field} must hold at most {PLAN_MAX_MEMBERS} ids");
        }
        for id in ids {
            validate_entity_id(field, id)?;
        }
    }
    if plan.options.as_ref().is_some_and(|o| !o.is_object()) {
        bail!("plan options must be an object");
    }
    Ok(())
}

fn validate_required_name(field: &str, value: &str) -> Result<()> {
    if value.trim().is_empty() {
        bail!("{field} is required");
    }
    if value.chars().count() > NAME_MAX_CHARS {
        bail!("{field} must be at most {NAME_MAX_CHARS} characters");
    }
    Ok(())
}

fn validate_optional_uuid(field: &str, value: Option<&str>) -> Result<()> {
    if let Some(value) = value {
        if value.is_empty() {
            bail!("{field} must be omitted or a UUID, not an empty string");
        }
        validate_entity_id(field, value)?;
    }
    Ok(())
}

fn validate_optional_date(field: &str, value: Option<&str>) -> Result<()> {
    let Some(value) = value else {
        return Ok(());
    };
    let date_part = value.split('T').next().unwrap_or(value);
    if DateTime::parse_from_rfc3339(value).is_ok()
        || NaiveDate::parse_from_str(date_part, "%Y-%m-%d").is_ok()
    {
        return Ok(());
    }
    bail!("{field} must be RFC3339 or YYYY-MM-DD: {value}");
}

fn is_hex_color(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value[1..].chars().all(|ch| ch.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID_1: &str = "11111111-1111-4111-8111-111111111111";
    const UUID_2: &str = "22222222-2222-4222-8222-222222222222";

    #[test]
    fn task_validation_rejects_bad_ids_and_values() {
        let mut task = Task {
            id: UUID_1.to_string(),
            title: "Valid".to_string(),
            area_id: Some(UUID_2.to_string()),
            completion: Some(1.0),
            due_date: Some("2026-05-25".to_string()),
            ..Default::default()
        };
        assert!(validate_task(&task).is_ok());

        task.parent_id = Some(UUID_1.to_string());
        assert!(validate_task(&task).is_err());
        task.parent_id = None;
        task.completion = Some(1.1);
        assert!(validate_task(&task).is_err());
        task.completion = Some(0.5);
        task.area_id = Some("not-a-uuid".to_string());
        assert!(validate_task(&task).is_err());
    }

    #[test]
    fn collection_validation_checks_match_logic_and_rules() {
        let mut collection = Collection {
            id: UUID_1.to_string(),
            name: "Deep Work".to_string(),
            match_logic: Some("all".to_string()),
            filter_rules: Some(serde_json::json!({"rules": [
                {"field": "flagged", "operator": "equals", "value": true}
            ]})),
            ..Default::default()
        };
        assert!(validate_collection(&collection).is_ok());

        collection.match_logic = Some("some".to_string());
        assert!(validate_collection(&collection).is_err());
        collection.match_logic = None;
        assert!(validate_collection(&collection).is_ok());

        collection.filter_rules = Some(serde_json::json!({"rules": [
            {"field": "bogus", "operator": "equals", "value": true}
        ]}));
        assert!(validate_collection(&collection).is_err());

        collection.filter_rules = None;
        collection.name = "  ".to_string();
        assert!(validate_collection(&collection).is_err());
    }

    #[test]
    fn tag_validation_checks_color_and_parent() {
        let tag = Tag {
            id: UUID_1.to_string(),
            name: "Urgent".to_string(),
            custom_color: Some("#A0b1C2".to_string()),
            parent_id: Some(UUID_2.to_string()),
            ..Default::default()
        };
        assert!(validate_tag(&tag).is_ok());

        let bad_color = Tag {
            custom_color: Some("red".to_string()),
            ..tag.clone()
        };
        assert!(validate_tag(&bad_color).is_err());

        let self_parent = Tag {
            parent_id: Some(UUID_1.to_string()),
            ..tag
        };
        assert!(validate_tag(&self_parent).is_err());
    }
}
