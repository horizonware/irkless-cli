//! Local evaluation of Collection filter rules (smart lists).
//!
//! Mirrors the web frontend's `LocalCollectionService.filterTasksByRules`
//! (frontend/src/services/localStorage/LocalCollectionService.ts), which is
//! what users actually see — the web evaluates `filterRules` client-side
//! against its local cache, so the CLI does the same against the synced
//! store. Semantics are copied branch-for-branch: a malformed or unknown
//! rule evaluates to `false` (the TS switch falls through to `undefined`),
//! an empty/missing rule set yields an empty list (collections are explicit
//! about what they include), and `matchLogic` is `all` unless it is exactly
//! `"any"`.
//!
//! The full pipeline (`collection_tasks`) also mirrors the web baseline:
//! templates and headers are hidden, recurring series are collapsed to
//! their earliest incomplete instance, then rules are applied. Completed,
//! logged, and subtask rows are all eligible — collections deliberately do
//! NOT inherit the GTD views' exclusions.

use chrono::{DateTime, Duration, Months, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use serde::Deserialize;
use serde_json::Value;

use crate::models::{Collection, Task};

/// One raw filter rule as stored in `Collection.filterRules.rules[]`.
/// Kept loosely typed on purpose: the web matcher switches on string
/// field/operator names and treats anything unrecognised as a non-match,
/// which a strictly-typed enum would turn into a hard parse failure.
#[derive(Debug, Deserialize)]
struct RawRule {
    field: String,
    operator: String,
    #[serde(default)]
    value: Value,
}

/// Full web-parity pipeline: hide trashed rows, templates and headers,
/// collapse recurring series, then apply the collection's filter rules.
/// Collections are views over live work — there is deliberately no `trashed`
/// rule field.
pub(crate) fn collection_tasks(tasks: &[Task], collection: &Collection) -> Vec<Task> {
    let visible: Vec<Task> = tasks
        .iter()
        .filter(|t| super::trash::task_is_live(t) && !t.is_template && !t.is_header())
        .cloned()
        .collect();
    let collapsed = super::recurring::collapse_recurring(visible);
    // A subtask's container is its parent's (`cli-subtasks`): project/area
    // rules see a subtask through its parent, so a stale child container
    // never pulls it into another container's collection.
    let probes: Vec<Task> = collapsed
        .iter()
        .map(|t| with_parent_container(t, tasks))
        .collect();
    let kept: std::collections::HashSet<String> = filter_by_rules(probes, collection)
        .into_iter()
        .map(|t| t.id)
        .collect();
    collapsed
        .into_iter()
        .filter(|t| kept.contains(&t.id))
        .collect()
}

fn with_parent_container(task: &Task, tasks: &[Task]) -> Task {
    let mut probe = task.clone();
    if let Some(parent) = task
        .parent_id
        .as_deref()
        .and_then(|pid| tasks.iter().find(|p| p.id == pid))
    {
        probe.project_id.clone_from(&parent.project_id);
        probe.area_id.clone_from(&parent.area_id);
    }
    probe
}

/// Apply a collection's filter rules to a task list. No rules → empty.
pub(crate) fn filter_by_rules(tasks: Vec<Task>, collection: &Collection) -> Vec<Task> {
    let rules = parse_rules(collection);
    if rules.is_empty() {
        return Vec::new();
    }
    let any = collection.match_logic.as_deref() == Some("any");
    let now = Utc::now();
    tasks
        .into_iter()
        .filter(|task| {
            let mut results = rules
                .iter()
                .map(|r| r.as_ref().is_some_and(|rule| rule_matches(task, rule, now)));
            if any {
                results.any(|m| m)
            } else {
                results.all(|m| m)
            }
        })
        .collect()
}

/// Extract the rule list. Each entry parses independently; a malformed
/// entry becomes `None` and evaluates to `false`, like the TS matcher.
fn parse_rules(collection: &Collection) -> Vec<Option<RawRule>> {
    collection
        .filter_rules
        .as_ref()
        .and_then(|fr| fr.get("rules"))
        .and_then(Value::as_array)
        .map(|rules| {
            rules
                .iter()
                .map(|r| serde_json::from_value::<RawRule>(r.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

fn rule_matches(task: &Task, rule: &RawRule, now: DateTime<Utc>) -> bool {
    match rule.field.as_str() {
        "tags" => tags_rule(task, rule),
        "project" => reference_rule(task.project_id.as_deref(), rule),
        "area" => reference_rule(task.area_id.as_deref(), rule),
        "completion_status" => completion_rule(task, rule),
        "created_at" => date_rule(task.created_at.as_deref(), rule, now),
        "updated_at" => date_rule(task.updated_at.as_deref(), rule, now),
        "completed_at" => date_rule(task.completed_at.as_deref(), rule, now),
        "start_date" => date_rule(task.start_date.as_deref(), rule, now),
        "due_date" => date_rule(task.due_date.as_deref(), rule, now),
        "flagged" => boolean_rule(task.is_flagged, rule),
        "logged" => boolean_rule(task.is_logged, rule),
        "third_party" => third_party_rule(task, rule),
        "actionable" => actionable_rule(task, rule, now),
        "has_content" => has_content_rule(task, rule),
        _ => false,
    }
}

fn tags_rule(task: &Task, rule: &RawRule) -> bool {
    let Some(wanted) = rule.value.as_array() else {
        return false;
    };
    let wanted: Vec<&str> = wanted.iter().filter_map(Value::as_str).collect();
    let has = |id: &str| task.tags.iter().any(|t| t.id == id);
    match rule.operator.as_str() {
        "contains_any" => wanted.iter().any(|id| has(id)),
        "contains_all" => wanted.iter().all(|id| has(id)),
        "not_contains" => !wanted.iter().any(|id| has(id)),
        _ => false,
    }
}

fn reference_rule(field: Option<&str>, rule: &RawRule) -> bool {
    let value = rule.value.as_str();
    match rule.operator.as_str() {
        "equals" => field == value,
        "not_equals" => field != value,
        "is_null" => field.is_none(),
        "is_not_null" => field.is_some(),
        _ => false,
    }
}

fn completion_rule(task: &Task, rule: &RawRule) -> bool {
    // String values compare completed/incomplete; only `not_equals`
    // inverts (every other operator behaves as `equals`, as on the web).
    if let Some(v) = rule.value.as_str() {
        let matches = if v == "complete" {
            task.is_completed
        } else {
            !task.is_completed
        };
        return if rule.operator == "not_equals" {
            !matches
        } else {
            matches
        };
    }
    let Some(target) = rule.value.as_f64() else {
        return false;
    };
    let percent = f64::from(task.completion.unwrap_or(0.0)) * 100.0;
    match rule.operator.as_str() {
        "equals" => percent.round() == target.round(),
        "not_equals" => percent.round() != target.round(),
        "greater_than" => percent > target,
        "less_than" => percent < target,
        _ => false,
    }
}

fn date_rule(field: Option<&str>, rule: &RawRule, now: DateTime<Utc>) -> bool {
    let Some(raw) = field else {
        return rule.operator == "is_null";
    };
    let Some(date) = parse_datetime(raw) else {
        // JS `new Date(bad)` is NaN: every comparison is false, but the
        // field is still present, so only `is_not_null` matches.
        return rule.operator == "is_not_null";
    };
    match rule.operator.as_str() {
        "in_last" => {
            relative_bound(now, &rule.value, false).is_some_and(|past| date >= past && date <= now)
        }
        "not_in_last" => {
            relative_bound(now, &rule.value, false).is_some_and(|past| date < past || date > now)
        }
        "in_next" => relative_bound(now, &rule.value, true)
            .is_some_and(|future| date >= now && date <= future),
        "not_in_next" => {
            relative_bound(now, &rule.value, true).is_some_and(|future| date < now || date > future)
        }
        "before" => rule
            .value
            .as_str()
            .and_then(parse_datetime)
            .is_some_and(|v| date < v),
        "after" => rule
            .value
            .as_str()
            .and_then(parse_datetime)
            .is_some_and(|v| date > v),
        "between" => {
            let from = rule
                .value
                .get("from")
                .and_then(Value::as_str)
                .and_then(parse_datetime);
            let to = rule
                .value
                .get("to")
                .and_then(Value::as_str)
                .and_then(parse_datetime);
            match (from, to) {
                (Some(from), Some(to)) => date >= from && date <= to,
                _ => false,
            }
        }
        "is_null" => false,
        "is_not_null" => true,
        _ => false,
    }
}

/// `now` offset by a relative-date value (`{amount, unit}`), forward or
/// backward. Mirrors the web's `offsetDate`; months/years clamp to the end
/// of the shorter month (chrono) where JS overflows — an accepted, rare
/// divergence. `None` for an offset no date can hold.
fn relative_bound(now: DateTime<Utc>, value: &Value, forward: bool) -> Option<DateTime<Utc>> {
    let amount = value.get("amount").and_then(Value::as_i64)?;
    let unit = value.get("unit").and_then(Value::as_str)?;
    let amount = if forward {
        amount
    } else {
        amount.checked_neg()?
    };
    match unit {
        "days" => now.checked_add_signed(Duration::try_days(amount)?),
        "weeks" => now.checked_add_signed(Duration::try_weeks(amount)?),
        "months" => shift_months(now, amount),
        "years" => shift_months(now, amount.checked_mul(12)?),
        _ => None,
    }
}

fn shift_months(base: DateTime<Utc>, months: i64) -> Option<DateTime<Utc>> {
    let magnitude = Months::new(u32::try_from(months.unsigned_abs()).ok()?);
    if months >= 0 {
        base.checked_add_months(magnitude)
    } else {
        base.checked_sub_months(magnitude)
    }
}

fn boolean_rule(field: bool, rule: &RawRule) -> bool {
    let Some(value) = rule.value.as_bool() else {
        return false;
    };
    let matches = field == value;
    if rule.operator == "not_equals" {
        !matches
    } else {
        matches
    }
}

fn third_party_rule(task: &Task, rule: &RawRule) -> bool {
    let matches = match rule.value.as_str() {
        Some("delegated") => task.is_delegated,
        Some("waiting_for") => task.is_waiting_for,
        Some("either") => task.is_delegated || task.is_waiting_for,
        _ => false,
    };
    if rule.operator == "not_equals" {
        !matches
    } else {
        matches
    }
}

fn actionable_rule(task: &Task, rule: &RawRule, now: DateTime<Utc>) -> bool {
    let has_future_start = task
        .start_date
        .as_deref()
        .and_then(parse_datetime)
        .is_some_and(|d| d > now);
    let not_actionable = task.is_completed
        || task.is_in_someday_maybe
        || task.is_waiting_for
        || task.is_delegated
        || task.is_logged
        || has_future_start;
    let matches = match rule.value.as_str() {
        Some("actionable") => !not_actionable,
        Some("remaining") => !task.is_completed && !task.is_logged,
        Some("not_actionable") => not_actionable,
        Some("someday_maybe") => task.is_in_someday_maybe,
        _ => false,
    };
    if rule.operator == "not_equals" {
        !matches
    } else {
        matches
    }
}

fn has_content_rule(task: &Task, rule: &RawRule) -> bool {
    let has_attachments = !task.attachments.is_empty();
    let has_notes = task.notes.as_deref().is_some_and(|n| !n.trim().is_empty());
    let matches = match rule.value.as_str() {
        Some("attachments") => has_attachments,
        Some("notes") => has_notes,
        Some("either") => has_attachments || has_notes,
        _ => false,
    };
    if rule.operator == "not_equals" {
        !matches
    } else {
        matches
    }
}

/// Parse a task date the way JS `new Date()` does for our stored shapes:
/// RFC 3339 as-is, bare datetimes and bare dates as UTC.
fn parse_datetime(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw)
        .map(|d| d.with_timezone(&Utc))
        .ok()
        .or_else(|| {
            NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f")
                .ok()
                .map(|n| n.and_utc())
        })
        .or_else(|| {
            NaiveDate::parse_from_str(raw, "%Y-%m-%d")
                .ok()
                .map(|d| d.and_time(NaiveTime::MIN).and_utc())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn task(mut v: Value) -> Task {
        let obj = v.as_object_mut().expect("task json object");
        obj.entry("id").or_insert(json!("t1"));
        obj.entry("title").or_insert(json!("Task"));
        serde_json::from_value(v).unwrap()
    }

    fn collection(rules: Value, logic: &str) -> Collection {
        serde_json::from_value(json!({
            "id": "c1",
            "name": "C",
            "filterRules": {"rules": rules},
            "matchLogic": logic,
        }))
        .unwrap()
    }

    #[test]
    fn project_rules_read_a_subtasks_container_from_its_parent() {
        let tasks = vec![
            task(json!({"id": "parent", "projectId": "pa"})),
            // Stale child container: B. Its parent is in A.
            task(json!({"id": "kid", "parentId": "parent", "projectId": "pb"})),
        ];
        let rule = |p: &str| json!([{"field": "project", "operator": "equals", "value": p}]);
        let ids = |c: &Collection| -> Vec<String> {
            collection_tasks(&tasks, c)
                .into_iter()
                .map(|t| t.id)
                .collect()
        };
        assert!(ids(&collection(rule("pb"), "all")).is_empty());
        assert_eq!(ids(&collection(rule("pa"), "all")), ["parent", "kid"]);
    }

    /// Does a single-rule all-logic collection match this task?
    fn matches(task_v: Value, rule: Value) -> bool {
        let c = collection(json!([rule]), "all");
        !filter_by_rules(vec![task(task_v)], &c).is_empty()
    }

    fn iso(offset_days: i64) -> String {
        (Utc::now() + Duration::days(offset_days)).to_rfc3339()
    }

    #[test]
    fn collection_tasks_excludes_trashed_rows_before_rules_run() {
        let c = collection(
            json!([{"field": "flagged", "operator": "equals", "value": true}]),
            "all",
        );
        let out = collection_tasks(
            &[
                task(json!({"id": "live", "isFlagged": true})),
                task(json!({"id": "binned", "isFlagged": true, "isTrashed": true})),
            ],
            &c,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "live");
    }

    #[test]
    fn a_relative_date_past_the_calendar_matches_nothing() {
        for unit in ["days", "weeks", "months", "years"] {
            for amount in [i64::MAX, i64::MIN, 9_999_999_999] {
                for operator in ["in_last", "not_in_last", "in_next", "not_in_next"] {
                    let rule = json!({"field": "due_date", "operator": operator,
                        "value": {"amount": amount, "unit": unit}});
                    let due = json!({"dueDate": iso(1)});
                    assert!(!matches(due, rule), "{operator} {amount} {unit}");
                }
            }
        }
    }

    // ── tags ─────────────────────────────────────────────────────────────

    #[test]
    fn tags_contains_any() {
        let t = json!({"tags": [{"id": "a", "name": "A"}]});
        let rule = |ids: Value| json!({"field": "tags", "operator": "contains_any", "value": ids});
        assert!(matches(t.clone(), rule(json!(["a", "z"]))));
        assert!(!matches(t, rule(json!(["z"]))));
        assert!(!matches(json!({}), rule(json!(["a"]))));
    }

    #[test]
    fn tags_contains_all() {
        let t = json!({"tags": [{"id": "a", "name": "A"}, {"id": "b", "name": "B"}]});
        let rule = |ids: Value| json!({"field": "tags", "operator": "contains_all", "value": ids});
        assert!(matches(t.clone(), rule(json!(["a", "b"]))));
        assert!(!matches(t, rule(json!(["a", "z"]))));
    }

    #[test]
    fn tags_not_contains() {
        let t = json!({"tags": [{"id": "a", "name": "A"}]});
        let rule = |ids: Value| json!({"field": "tags", "operator": "not_contains", "value": ids});
        assert!(!matches(t.clone(), rule(json!(["a", "z"]))));
        assert!(matches(t, rule(json!(["z"]))));
    }

    // ── project / area references ────────────────────────────────────────

    #[test]
    fn project_reference_operators() {
        let in_p = json!({"projectId": "p1"});
        let no_p = json!({});
        let rule = |op: &str, v: Value| json!({"field": "project", "operator": op, "value": v});
        assert!(matches(in_p.clone(), rule("equals", json!("p1"))));
        assert!(!matches(in_p.clone(), rule("equals", json!("p2"))));
        assert!(matches(no_p.clone(), rule("equals", json!(null))));
        assert!(matches(in_p.clone(), rule("not_equals", json!("p2"))));
        assert!(matches(no_p.clone(), rule("is_null", json!(null))));
        assert!(!matches(in_p.clone(), rule("is_null", json!(null))));
        assert!(matches(in_p, rule("is_not_null", json!(null))));
        assert!(!matches(no_p, rule("is_not_null", json!(null))));
    }

    #[test]
    fn area_reference_equals() {
        let t = json!({"areaId": "a1"});
        assert!(matches(
            t,
            json!({"field": "area", "operator": "equals", "value": "a1"})
        ));
    }

    // ── completion status ────────────────────────────────────────────────

    #[test]
    fn completion_string_values() {
        let done = json!({"isCompleted": true});
        let open = json!({});
        let rule =
            |op: &str, v: &str| json!({"field": "completion_status", "operator": op, "value": v});
        assert!(matches(done.clone(), rule("equals", "complete")));
        assert!(!matches(open.clone(), rule("equals", "complete")));
        assert!(matches(open.clone(), rule("equals", "incomplete")));
        assert!(matches(open, rule("not_equals", "complete")));
        assert!(!matches(done, rule("not_equals", "complete")));
    }

    #[test]
    fn completion_percentage_values() {
        let half = json!({"completion": 0.5});
        let rule =
            |op: &str, v: f64| json!({"field": "completion_status", "operator": op, "value": v});
        assert!(matches(half.clone(), rule("equals", 50.0)));
        assert!(matches(half.clone(), rule("greater_than", 40.0)));
        assert!(!matches(half.clone(), rule("greater_than", 50.0)));
        assert!(matches(half.clone(), rule("less_than", 60.0)));
        assert!(matches(half, rule("not_equals", 60.0)));
        // Missing completion counts as 0%.
        assert!(matches(json!({}), rule("less_than", 1.0)));
    }

    // ── dates ────────────────────────────────────────────────────────────

    #[test]
    fn date_in_last_and_in_next() {
        let recent = json!({"dueDate": iso(-2)});
        let soon = json!({"dueDate": iso(2)});
        let rel = json!({"amount": 7, "unit": "days"});
        let rule = |op: &str| json!({"field": "due_date", "operator": op, "value": rel});
        assert!(matches(recent.clone(), rule("in_last")));
        assert!(!matches(soon.clone(), rule("in_last")));
        assert!(!matches(recent.clone(), rule("in_next")));
        assert!(matches(soon.clone(), rule("in_next")));
        assert!(matches(soon, rule("not_in_last")));
        assert!(matches(recent, rule("not_in_next")));
    }

    #[test]
    fn date_in_last_weeks_unit() {
        let t = json!({"createdAt": iso(-10)});
        assert!(matches(
            t,
            json!({"field": "created_at", "operator": "in_last",
                   "value": {"amount": 2, "unit": "weeks"}})
        ));
    }

    #[test]
    fn date_before_after_between() {
        let t = json!({"startDate": "2026-06-15T12:00:00Z"});
        let rule = |op: &str, v: Value| json!({"field": "start_date", "operator": op, "value": v});
        assert!(matches(t.clone(), rule("before", json!("2026-07-01"))));
        assert!(matches(t.clone(), rule("after", json!("2026-06-01"))));
        assert!(matches(
            t.clone(),
            rule("between", json!({"from": "2026-06-01", "to": "2026-07-01"}))
        ));
        assert!(!matches(
            t,
            rule("between", json!({"from": "2026-07-01", "to": "2026-08-01"}))
        ));
    }

    #[test]
    fn date_null_handling() {
        let absent = json!({});
        let present = json!({"completedAt": iso(0)});
        let rule = |op: &str| json!({"field": "completed_at", "operator": op, "value": null});
        assert!(matches(absent.clone(), rule("is_null")));
        assert!(!matches(present.clone(), rule("is_null")));
        assert!(matches(present, rule("is_not_null")));
        assert!(!matches(absent, rule("is_not_null")));
    }

    #[test]
    fn date_only_strings_parse_as_utc_midnight() {
        let t = json!({"dueDate": "2026-06-15"});
        assert!(matches(
            t,
            json!({"field": "due_date", "operator": "after", "value": "2026-06-14"})
        ));
    }

    // ── booleans ─────────────────────────────────────────────────────────

    #[test]
    fn flagged_and_logged_rules() {
        let t = json!({"isFlagged": true});
        assert!(matches(
            t.clone(),
            json!({"field": "flagged", "operator": "equals", "value": true})
        ));
        assert!(matches(
            t,
            json!({"field": "logged", "operator": "not_equals", "value": true})
        ));
        assert!(matches(
            json!({"isLogged": true}),
            json!({"field": "logged", "operator": "equals", "value": true})
        ));
    }

    // ── third party ──────────────────────────────────────────────────────

    #[test]
    fn third_party_rules() {
        let delegated = json!({"isDelegated": true});
        let waiting = json!({"isWaitingFor": true});
        let rule = |op: &str, v: &str| json!({"field": "third_party", "operator": op, "value": v});
        assert!(matches(delegated.clone(), rule("equals", "delegated")));
        assert!(!matches(delegated.clone(), rule("equals", "waiting_for")));
        assert!(matches(waiting.clone(), rule("equals", "waiting_for")));
        assert!(matches(delegated, rule("equals", "either")));
        assert!(matches(waiting.clone(), rule("equals", "either")));
        assert!(!matches(json!({}), rule("equals", "either")));
        assert!(matches(json!({}), rule("not_equals", "either")));
        assert!(!matches(waiting, rule("not_equals", "either")));
    }

    // ── actionable ───────────────────────────────────────────────────────

    #[test]
    fn actionable_rules() {
        let rule = |op: &str, v: &str| json!({"field": "actionable", "operator": op, "value": v});
        assert!(matches(json!({}), rule("equals", "actionable")));
        assert!(!matches(
            json!({"isInSomedayMaybe": true}),
            rule("equals", "actionable")
        ));
        assert!(!matches(
            json!({"startDate": iso(5)}),
            rule("equals", "actionable")
        ));
        assert!(matches(
            json!({"startDate": iso(-5)}),
            rule("equals", "actionable")
        ));
        assert!(matches(
            json!({"isWaitingFor": true}),
            rule("equals", "not_actionable")
        ));
        assert!(matches(
            json!({"isInSomedayMaybe": true}),
            rule("equals", "someday_maybe")
        ));
        assert!(matches(json!({}), rule("equals", "remaining")));
        assert!(!matches(
            json!({"isCompleted": true}),
            rule("equals", "remaining")
        ));
        assert!(!matches(
            json!({"isLogged": true}),
            rule("equals", "remaining")
        ));
    }

    // ── has content ──────────────────────────────────────────────────────

    #[test]
    fn has_content_rules() {
        let with_notes = json!({"notes": "hello"});
        let blank_notes = json!({"notes": "   "});
        let with_attachment = json!({"attachments": [{"id": "att1"}]});
        let rule = |op: &str, v: &str| json!({"field": "has_content", "operator": op, "value": v});
        assert!(matches(with_notes.clone(), rule("equals", "notes")));
        assert!(!matches(blank_notes, rule("equals", "notes")));
        assert!(matches(
            with_attachment.clone(),
            rule("equals", "attachments")
        ));
        assert!(matches(with_notes, rule("equals", "either")));
        assert!(matches(with_attachment, rule("equals", "either")));
        assert!(!matches(json!({}), rule("equals", "either")));
        assert!(matches(json!({}), rule("not_equals", "either")));
    }

    // ── match logic + rule-set edge cases ────────────────────────────────

    #[test]
    fn match_logic_all_vs_any() {
        let rules = json!([
            {"field": "flagged", "operator": "equals", "value": true},
            {"field": "logged", "operator": "equals", "value": true},
        ]);
        let flagged_only = || vec![task(json!({"isFlagged": true}))];
        assert!(filter_by_rules(flagged_only(), &collection(rules.clone(), "all")).is_empty());
        assert_eq!(
            filter_by_rules(flagged_only(), &collection(rules, "any")).len(),
            1
        );
    }

    #[test]
    fn empty_or_missing_rules_yield_no_tasks() {
        let t = || vec![task(json!({"isFlagged": true}))];
        assert!(filter_by_rules(t(), &collection(json!([]), "all")).is_empty());
        let no_rules: Collection =
            serde_json::from_value(json!({"id": "c1", "name": "C"})).unwrap();
        assert!(filter_by_rules(t(), &no_rules).is_empty());
    }

    #[test]
    fn malformed_and_unknown_rules_never_match() {
        let t = || vec![task(json!({"isFlagged": true}))];
        // Unknown field: parses but matches nothing.
        let unknown = collection(
            json!([{"field": "bogus", "operator": "equals", "value": true}]),
            "all",
        );
        assert!(filter_by_rules(t(), &unknown).is_empty());
        // Malformed entry (no field at all): evaluates to false.
        let malformed = collection(json!([{"value": 1}]), "all");
        assert!(filter_by_rules(t(), &malformed).is_empty());
        // Unknown operator on a strict-switch field (tags): false. (The
        // boolean-family matchers instead treat any non-`not_equals`
        // operator as `equals`, faithfully mirroring the web.)
        let bad_op = collection(
            json!([{"field": "tags", "operator": "wibble", "value": ["a"]}]),
            "all",
        );
        assert!(filter_by_rules(t(), &bad_op).is_empty());
    }

    // ── full pipeline ────────────────────────────────────────────────────

    #[test]
    fn pipeline_hides_templates_and_headers_and_collapses_recurring() {
        let flagged = json!({"field": "flagged", "operator": "equals", "value": true});
        let c = collection(json!([flagged]), "all");
        let tasks = vec![
            task(json!({"id": "tpl", "isFlagged": true, "isTemplate": true})),
            task(json!({"id": "hdr", "isFlagged": true, "type": "header"})),
            task(json!({"id": "i1", "isFlagged": true, "templateId": "tpl", "instanceNumber": 1})),
            task(json!({"id": "i2", "isFlagged": true, "templateId": "tpl", "instanceNumber": 2})),
            task(json!({"id": "plain", "isFlagged": true})),
        ];
        let out = collection_tasks(&tasks, &c);
        let ids: Vec<&str> = out.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["i1", "plain"],
            "template + header hidden, series collapsed"
        );
    }
}
