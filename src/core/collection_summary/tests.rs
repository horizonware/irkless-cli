use super::*;
use serde_json::json;

struct StubNames;

impl NameResolver for StubNames {
    fn area_name(&self, id: &str) -> Option<&str> {
        (id == "a1").then_some("Household")
    }

    fn project_name(&self, id: &str) -> Option<&str> {
        (id == "p1").then_some("Renovation")
    }

    fn tag_name(&self, id: &str) -> Option<&str> {
        match id {
            "t1" => Some("home"),
            "t2" => Some("errand"),
            "t3" => Some("diy"),
            _ => None,
        }
    }
}

fn coll(rules: Value, logic: &str) -> Collection {
    serde_json::from_value(json!({
        "id": "c1",
        "name": "C",
        "filterRules": {"rules": rules},
        "matchLogic": logic,
    }))
    .unwrap()
}

fn summary(rules: Value, logic: &str) -> String {
    summarize_collection(&coll(rules, logic), &StubNames)
}

fn rule(field: &str, op: &str, value: Value) -> Value {
    json!({"field": field, "operator": op, "value": value})
}

/// Each case is one rule and the sentence `summary` should produce for it.
fn assert_sentences(cases: Vec<(Value, &str)>) {
    for (rule, expected) in cases {
        assert_eq!(summary(json!([rule]), "all"), expected, "rule: {rule}");
    }
}

#[test]
fn single_rule_sentences_flags_and_compact_families() {
    assert_sentences(vec![
        // Booleans / compact families
        (rule("flagged", "equals", json!(true)), "Flagged tasks"),
        (rule("flagged", "equals", json!(false)), "Unflagged tasks"),
        (
            rule("flagged", "not_equals", json!(true)),
            "Unflagged tasks",
        ),
        (rule("logged", "equals", json!(true)), "Logged tasks"),
        (
            rule("logged", "equals", json!(false)),
            "Tasks not yet logged",
        ),
        (rule("logged", "not_equals", json!(false)), "Logged tasks"),
        (
            rule("third_party", "equals", json!("delegated")),
            "Delegated tasks",
        ),
        (
            rule("third_party", "equals", json!("waiting_for")),
            "Tasks waiting on someone",
        ),
        (
            rule("third_party", "equals", json!("either")),
            "Tasks delegated or waiting on someone",
        ),
        (
            rule("third_party", "not_equals", json!("delegated")),
            "Tasks not delegated",
        ),
        (
            rule("third_party", "not_equals", json!("either")),
            "Tasks neither delegated nor waiting on someone",
        ),
        (
            rule("actionable", "equals", json!("actionable")),
            "Actionable tasks",
        ),
        (
            rule("actionable", "equals", json!("remaining")),
            "Remaining tasks",
        ),
        (
            rule("actionable", "equals", json!("not_actionable")),
            "Tasks not actionable",
        ),
        (
            rule("actionable", "equals", json!("someday_maybe")),
            "Someday/maybe tasks",
        ),
        (
            rule("actionable", "not_equals", json!("someday_maybe")),
            "Tasks not someday/maybe",
        ),
        (
            rule("has_content", "equals", json!("attachments")),
            "Tasks with attachments",
        ),
        (
            rule("has_content", "equals", json!("notes")),
            "Tasks with notes",
        ),
        (
            rule("has_content", "equals", json!("either")),
            "Tasks with attachments or notes",
        ),
        (
            rule("has_content", "not_equals", json!("either")),
            "Tasks without attachments or notes",
        ),
    ]);
}

#[test]
fn single_rule_sentences_completion_status() {
    assert_sentences(vec![
        // Completion
        (
            rule("completion_status", "equals", json!("incomplete")),
            "Incomplete tasks",
        ),
        (
            rule("completion_status", "not_equals", json!("incomplete")),
            "Complete tasks",
        ),
        (
            rule("completion_status", "greater_than", json!(50)),
            "Tasks more than 50% complete",
        ),
        (
            rule("completion_status", "less_than", json!(25.5)),
            "Tasks less than 25.5% complete",
        ),
    ]);
}

#[test]
fn single_rule_sentences_project_and_area_references() {
    assert_sentences(vec![
        // Project / area references
        (
            rule("project", "equals", json!("p1")),
            "Tasks in the Renovation project",
        ),
        (
            rule("project", "equals", json!("zz")),
            "Tasks in an unknown project",
        ),
        (
            rule("project", "equals", json!(null)),
            "Tasks with no project",
        ),
        (
            rule("project", "is_null", json!(null)),
            "Tasks with no project",
        ),
        (
            rule("project", "is_not_null", json!(null)),
            "Tasks assigned to a project",
        ),
        (
            rule("project", "not_equals", json!("p1")),
            "Tasks not in the Renovation project",
        ),
        (
            rule("area", "equals", json!("a1")),
            "Tasks in the Household area",
        ),
        (
            rule("area", "equals", json!("zz")),
            "Tasks in an unknown area",
        ),
        (rule("area", "is_null", json!(null)), "Tasks with no area"),
        (rule("area", "is_not_null", json!(null)), "Tasks in an area"),
    ]);
}

#[test]
fn single_rule_sentences_tags() {
    assert_sentences(vec![
        // Tags
        (
            rule("tags", "contains_any", json!(["t1", "t2"])),
            "Tasks tagged #home or #errand",
        ),
        (
            rule("tags", "contains_all", json!(["t1", "t2", "t3"])),
            "Tasks tagged #home, #errand, and #diy",
        ),
        (
            rule("tags", "not_contains", json!(["t1"])),
            "Tasks not tagged #home",
        ),
        (
            rule("tags", "contains_any", json!(["zz"])),
            "Tasks tagged an unknown tag",
        ),
        (
            rule("tags", "contains_any", json!([])),
            "Tasks with an empty tag filter",
        ),
    ]);
}

#[test]
fn single_rule_sentences_relative_dates() {
    assert_sentences(vec![
        // Dates — relative
        (
            rule(
                "created_at",
                "in_last",
                json!({"amount": 7, "unit": "days"}),
            ),
            "Tasks created in the last week",
        ),
        (
            rule(
                "created_at",
                "in_last",
                json!({"amount": 1, "unit": "months"}),
            ),
            "Tasks created in the last month",
        ),
        (
            rule(
                "created_at",
                "not_in_last",
                json!({"amount": 14, "unit": "days"}),
            ),
            "Tasks not created in the last 2 weeks",
        ),
        (
            rule(
                "updated_at",
                "in_last",
                json!({"amount": 3, "unit": "days"}),
            ),
            "Tasks updated in the last 3 days",
        ),
        (
            rule("due_date", "in_next", json!({"amount": 2, "unit": "weeks"})),
            "Tasks due in the next 2 weeks",
        ),
        (
            rule(
                "due_date",
                "not_in_next",
                json!({"amount": 1, "unit": "days"}),
            ),
            "Tasks not due in the next day",
        ),
        (
            rule(
                "start_date",
                "in_next",
                json!({"amount": 2, "unit": "years"}),
            ),
            "Tasks starting in the next 2 years",
        ),
        (
            rule(
                "completed_at",
                "in_last",
                json!({"amount": 1, "unit": "weeks"}),
            ),
            "Tasks completed in the last week",
        ),
    ]);
}

#[test]
fn single_rule_sentences_absolute_dates() {
    assert_sentences(vec![
        // Dates — absolute
        (
            rule("due_date", "before", json!("2026-08-01")),
            "Tasks due before 1 Aug 2026",
        ),
        (
            rule("start_date", "after", json!("2026-08-01")),
            "Tasks starting after 1 Aug 2026",
        ),
        (
            rule("due_date", "before", json!("not-a-date")),
            "Tasks due before not-a-date",
        ),
        (
            rule(
                "due_date",
                "between",
                json!({"from": "2026-01-01", "to": "2026-02-01"}),
            ),
            "Tasks due between 1 Jan and 1 Feb 2026",
        ),
        (
            rule(
                "due_date",
                "between",
                json!({"from": "2025-12-01", "to": "2026-02-01"}),
            ),
            "Tasks due between 1 Dec 2025 and 1 Feb 2026",
        ),
    ]);
}

#[test]
fn single_rule_sentences_null_date_ops() {
    assert_sentences(vec![
        // Dates — null ops
        (
            rule("completed_at", "is_null", json!(null)),
            "Tasks never completed",
        ),
        (
            rule("due_date", "is_null", json!(null)),
            "Tasks with no due date",
        ),
        (
            rule("due_date", "is_not_null", json!(null)),
            "Tasks with a due date",
        ),
        (
            rule("start_date", "is_null", json!(null)),
            "Tasks with no start date",
        ),
        (
            rule("start_date", "is_not_null", json!(null)),
            "Tasks with a start date",
        ),
    ]);
}

#[test]
fn all_logic_folds_adjectives_and_joins_fragments() {
    let rules = json!([
        rule("completion_status", "equals", json!("incomplete")),
        rule("flagged", "equals", json!(true)),
        rule("area", "equals", json!("a1")),
        rule(
            "created_at",
            "in_last",
            json!({"amount": 7, "unit": "days"})
        ),
    ]);
    assert_eq!(
        summary(rules, "all"),
        "Incomplete flagged tasks in the Household area, created in the last week"
    );
}

#[test]
fn three_or_more_fragments_get_a_final_and() {
    let rules = json!([
        rule("area", "equals", json!("a1")),
        rule(
            "created_at",
            "in_last",
            json!({"amount": 7, "unit": "days"})
        ),
        rule("has_content", "equals", json!("notes")),
    ]);
    assert_eq!(
        summary(rules, "all"),
        "Tasks in the Household area, created in the last week, and with notes"
    );
}

#[test]
fn adjective_overflow_demotes_to_that_are_fragment() {
    let rules = json!([
        rule("completion_status", "equals", json!("incomplete")),
        rule("flagged", "equals", json!(true)),
        rule("third_party", "equals", json!("delegated")),
    ]);
    assert_eq!(
        summary(rules, "all"),
        "Incomplete flagged tasks that are delegated"
    );

    let rules = json!([
        rule("completion_status", "equals", json!("incomplete")),
        rule("flagged", "equals", json!(true)),
        rule("third_party", "equals", json!("delegated")),
        rule("actionable", "equals", json!("actionable")),
    ]);
    assert_eq!(
        summary(rules, "all"),
        "Incomplete flagged tasks that are delegated and actionable"
    );

    let rules = json!([
        rule("completion_status", "equals", json!("incomplete")),
        rule("flagged", "equals", json!(true)),
        rule("area", "equals", json!("a1")),
        rule("third_party", "equals", json!("delegated")),
    ]);
    assert_eq!(
        summary(rules, "all"),
        "Incomplete flagged tasks that are delegated, in the Household area"
    );
}

#[test]
fn any_logic_lists_clauses_without_folding() {
    let rules = json!([
        rule("flagged", "equals", json!(true)),
        rule("area", "equals", json!("a1")),
        rule(
            "created_at",
            "in_last",
            json!({"amount": 7, "unit": "days"})
        ),
    ]);
    assert_eq!(
        summary(rules, "any"),
        "Tasks matching any of: flagged; in the Household area; created in the last week"
    );
}

#[test]
fn any_logic_with_single_rule_reads_like_all() {
    let rules = json!([rule("flagged", "equals", json!(true))]);
    assert_eq!(summary(rules, "any"), "Flagged tasks");
}

#[test]
fn empty_or_missing_rules_say_no_filters() {
    assert_eq!(summary(json!([]), "all"), "No filters — showing no tasks");
    let no_rules: Collection = serde_json::from_value(json!({"id": "c1", "name": "C"})).unwrap();
    assert_eq!(
        summarize_collection(&no_rules, &StubNames),
        "No filters — showing no tasks"
    );
}

#[test]
fn malformed_rule_degrades_to_unrecognised_clause() {
    let rules = json!([
        json!({"field": "bogus", "operator": "equals", "value": true}),
        rule("flagged", "equals", json!(true)),
    ]);
    assert_eq!(
        summary(rules, "all"),
        "Flagged tasks matching an unrecognised filter"
    );
}

#[test]
fn period_humanising_boundaries() {
    let period =
        |amount: i64, unit: &str| humanize_period(&json!({"amount": amount, "unit": unit}));
    assert_eq!(period(1, "days"), "day");
    assert_eq!(period(7, "days"), "week");
    assert_eq!(period(14, "days"), "2 weeks");
    assert_eq!(period(3, "days"), "3 days");
    assert_eq!(period(1, "weeks"), "week");
    assert_eq!(period(2, "weeks"), "2 weeks");
    assert_eq!(period(1, "months"), "month");
    assert_eq!(period(1, "years"), "year");
    assert_eq!(period(2, "years"), "2 years");
}
