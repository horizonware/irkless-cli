//! Typed model of Collection filter rules — the web-UI parity contract.
//!
//! Mirrors `frontend/src/types/api.ts` (`FilterRule` unions) and
//! `FilterRuleEditor.tsx` (`OPERATOR_OPTIONS`, `COMPACT_OPTIONS`,
//! `getDefaultValueForRule`). Storage and sync keep rules as raw
//! `serde_json::Value`; this module is the single place that knows which
//! fields exist, which operators each allows, what value shape each
//! field/operator pair takes, and the defaults applied when a field or
//! operator changes. The local evaluator (`query::collections`) consumes the
//! same JSON shapes.

use anyhow::{Result, bail};
use serde_json::{Value, json};

// ---------------------------------------------------------------------------
// Fields
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FilterField {
    Tags,
    Project,
    Area,
    CreatedAt,
    UpdatedAt,
    CompletedAt,
    StartDate,
    DueDate,
    CompletionStatus,
    Flagged,
    Logged,
    ThirdParty,
    Actionable,
    HasContent,
}

impl FilterField {
    pub(crate) const ALL: [Self; 14] = [
        Self::Tags,
        Self::Project,
        Self::Area,
        Self::CreatedAt,
        Self::UpdatedAt,
        Self::CompletedAt,
        Self::StartDate,
        Self::DueDate,
        Self::CompletionStatus,
        Self::Flagged,
        Self::Logged,
        Self::ThirdParty,
        Self::Actionable,
        Self::HasContent,
    ];

    /// Wire name — must match the web `FilterField` union exactly.
    pub(crate) const fn api_name(self) -> &'static str {
        match self {
            Self::Tags => "tags",
            Self::Project => "project",
            Self::Area => "area",
            Self::CreatedAt => "created_at",
            Self::UpdatedAt => "updated_at",
            Self::CompletedAt => "completed_at",
            Self::StartDate => "start_date",
            Self::DueDate => "due_date",
            Self::CompletionStatus => "completion_status",
            Self::Flagged => "flagged",
            Self::Logged => "logged",
            Self::ThirdParty => "third_party",
            Self::Actionable => "actionable",
            Self::HasContent => "has_content",
        }
    }

    pub(crate) fn from_api_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.api_name() == name)
    }

    /// Human label for the TUI pickers.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Tags => "Tags",
            Self::Project => "Project",
            Self::Area => "Area",
            Self::CreatedAt => "Created at",
            Self::UpdatedAt => "Updated at",
            Self::CompletedAt => "Completed at",
            Self::StartDate => "Start date",
            Self::DueDate => "Due date",
            Self::CompletionStatus => "Completion",
            Self::Flagged => "Flagged",
            Self::Logged => "Logged",
            Self::ThirdParty => "Delegated / Waiting",
            Self::Actionable => "Actionable",
            Self::HasContent => "Content",
        }
    }

    /// Allowed operators, first entry is the default on field change
    /// (matches web `OPERATOR_OPTIONS` ordering).
    pub(crate) const fn operators(self) -> &'static [&'static str] {
        match self {
            Self::Tags => &["contains_any", "contains_all", "not_contains"],
            Self::Project | Self::Area => &["equals", "not_equals", "is_null", "is_not_null"],
            Self::CreatedAt | Self::UpdatedAt => {
                &["in_last", "not_in_last", "before", "after", "between"]
            }
            Self::CompletedAt => &[
                "in_last",
                "not_in_last",
                "before",
                "after",
                "between",
                "is_null",
            ],
            Self::StartDate | Self::DueDate => &[
                "in_last",
                "not_in_last",
                "in_next",
                "not_in_next",
                "before",
                "after",
                "between",
                "is_null",
                "is_not_null",
            ],
            Self::CompletionStatus => &["equals", "not_equals", "greater_than", "less_than"],
            Self::Flagged
            | Self::Logged
            | Self::ThirdParty
            | Self::Actionable
            | Self::HasContent => &["equals", "not_equals"],
        }
    }

    /// Compact fields present one picker whose options encode
    /// operator+value pairs (web `COMPACT_OPTIONS`).
    pub(crate) const fn is_compact(self) -> bool {
        matches!(
            self,
            Self::Flagged | Self::Logged | Self::ThirdParty | Self::Actionable | Self::HasContent
        )
    }

    pub(crate) const fn is_date(self) -> bool {
        matches!(
            self,
            Self::CreatedAt | Self::UpdatedAt | Self::CompletedAt | Self::StartDate | Self::DueDate
        )
    }
}

/// Display label for an operator (web select labels).
pub(crate) fn operator_label(op: &str) -> &'static str {
    match op {
        "equals" => "is",
        "not_equals" => "is not",
        "is_null" => "is empty",
        "is_not_null" => "is not empty",
        "contains_any" => "contains any",
        "contains_all" => "contains all",
        "not_contains" => "does not contain",
        "in_last" => "in the last",
        "not_in_last" => "not in the last",
        "in_next" => "in the next",
        "not_in_next" => "not in the next",
        "before" => "before",
        "after" => "after",
        "between" => "between",
        "greater_than" => "greater than",
        "less_than" => "less than",
        _ => "?",
    }
}

// ---------------------------------------------------------------------------
// Compact options (operator+value encoded as one choice)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub(crate) enum CompactValue {
    Bool(bool),
    Str(&'static str),
}

impl CompactValue {
    pub(crate) fn to_json(self) -> Value {
        match self {
            Self::Bool(b) => Value::Bool(b),
            Self::Str(s) => Value::String(s.to_string()),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct CompactOption {
    pub operator: &'static str,
    pub value: CompactValue,
    pub label: &'static str,
}

const fn copt(operator: &'static str, value: CompactValue, label: &'static str) -> CompactOption {
    CompactOption {
        operator,
        value,
        label,
    }
}

const FLAGGED_OPTIONS: &[CompactOption] = &[
    copt("equals", CompactValue::Bool(true), "is flagged"),
    copt("equals", CompactValue::Bool(false), "is not flagged"),
];

const LOGGED_OPTIONS: &[CompactOption] = &[
    copt("equals", CompactValue::Bool(true), "is logged"),
    copt("equals", CompactValue::Bool(false), "is not logged"),
];

const THIRD_PARTY_OPTIONS: &[CompactOption] = &[
    copt("equals", CompactValue::Str("delegated"), "is delegated"),
    copt("equals", CompactValue::Str("waiting_for"), "is waiting for"),
    copt(
        "equals",
        CompactValue::Str("either"),
        "is delegated or waiting",
    ),
    copt(
        "not_equals",
        CompactValue::Str("delegated"),
        "is not delegated",
    ),
    copt(
        "not_equals",
        CompactValue::Str("waiting_for"),
        "is not waiting for",
    ),
];

const ACTIONABLE_OPTIONS: &[CompactOption] = &[
    copt("equals", CompactValue::Str("actionable"), "is actionable"),
    copt("equals", CompactValue::Str("remaining"), "is remaining"),
    copt(
        "equals",
        CompactValue::Str("not_actionable"),
        "is not actionable",
    ),
    copt(
        "equals",
        CompactValue::Str("someday_maybe"),
        "is someday/maybe",
    ),
];

const HAS_CONTENT_OPTIONS: &[CompactOption] = &[
    copt(
        "equals",
        CompactValue::Str("attachments"),
        "has attachments",
    ),
    copt("equals", CompactValue::Str("notes"), "has notes"),
    copt(
        "equals",
        CompactValue::Str("either"),
        "has attachments or notes",
    ),
    copt(
        "not_equals",
        CompactValue::Str("attachments"),
        "no attachments",
    ),
    copt("not_equals", CompactValue::Str("notes"), "no notes"),
];

/// Web `COMPACT_OPTIONS` — one picker entry per operator+value pair.
/// Empty slice for non-compact fields.
pub(crate) const fn compact_options(field: FilterField) -> &'static [CompactOption] {
    match field {
        FilterField::Flagged => FLAGGED_OPTIONS,
        FilterField::Logged => LOGGED_OPTIONS,
        FilterField::ThirdParty => THIRD_PARTY_OPTIONS,
        FilterField::Actionable => ACTIONABLE_OPTIONS,
        FilterField::HasContent => HAS_CONTENT_OPTIONS,
        _ => &[],
    }
}

// ---------------------------------------------------------------------------
// Defaults
// ---------------------------------------------------------------------------

/// Default value when a field or operator changes — web `getDefaultValueForRule`.
pub(crate) fn default_value(field: FilterField, operator: &str) -> Value {
    if operator == "is_null" || operator == "is_not_null" {
        return Value::Null;
    }
    match field {
        FilterField::Tags => json!([]),
        FilterField::Project | FilterField::Area => Value::Null,
        f if f.is_date() => match operator {
            "before" | "after" => json!(""),
            "between" => json!({"from": "", "to": ""}),
            _ => json!({"amount": 7, "unit": "days"}),
        },
        FilterField::CompletionStatus => match operator {
            "greater_than" | "less_than" => json!(0),
            _ => json!("incomplete"),
        },
        FilterField::Flagged | FilterField::Logged => json!(true),
        FilterField::ThirdParty => json!("delegated"),
        FilterField::Actionable => json!("actionable"),
        FilterField::HasContent => json!("attachments"),
        _ => Value::Null,
    }
}

pub(crate) const DATE_UNITS: [&str; 4] = ["days", "weeks", "months", "years"];

// ---------------------------------------------------------------------------
// Rules
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(crate) struct FilterRule {
    pub field: FilterField,
    pub operator: String,
    pub value: Value,
}

impl FilterRule {
    /// The web's new blank rule (`handleAddRule`).
    pub(crate) fn new_default() -> Self {
        Self {
            field: FilterField::Tags,
            operator: "contains_any".to_string(),
            value: json!([]),
        }
    }

    pub(crate) fn to_json(&self) -> Value {
        json!({
            "field": self.field.api_name(),
            "operator": self.operator,
            "value": self.value,
        })
    }

    /// Parse and validate one rule object. Rejects unknown fields, operators
    /// not allowed for the field, and value shapes the web UI cannot produce.
    pub(crate) fn parse(value: &Value) -> Result<Self> {
        let field_name = value
            .get("field")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("rule is missing a string 'field'"))?;
        let field = FilterField::from_api_name(field_name)
            .ok_or_else(|| anyhow::anyhow!("unknown rule field: {field_name}"))?;
        let operator = value
            .get("operator")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("rule is missing a string 'operator'"))?;
        if !field.operators().contains(&operator) {
            bail!("operator {operator} is not valid for field {field_name}");
        }
        let rule_value = value.get("value").cloned().unwrap_or(Value::Null);
        validate_value_shape(field, operator, &rule_value)?;
        Ok(Self {
            field,
            operator: operator.to_string(),
            value: rule_value,
        })
    }
}

fn validate_value_shape(field: FilterField, operator: &str, value: &Value) -> Result<()> {
    let field_name = field.api_name();
    if operator == "is_null" || operator == "is_not_null" {
        // Web writes null; tolerate anything but require nothing.
        return Ok(());
    }
    let ok = match field {
        FilterField::Tags => {
            value.is_array()
                && value
                    .as_array()
                    .is_some_and(|a| a.iter().all(Value::is_string))
        }
        // Web allows saving an entity rule before an entity is picked (null).
        FilterField::Project | FilterField::Area => value.is_string() || value.is_null(),
        f if f.is_date() => match operator {
            "before" | "after" => value.is_string(),
            "between" => {
                value.get("from").is_some_and(Value::is_string)
                    && value.get("to").is_some_and(Value::is_string)
            }
            _ => {
                value.get("amount").is_some_and(Value::is_i64)
                    && value
                        .get("unit")
                        .and_then(Value::as_str)
                        .is_some_and(|u| DATE_UNITS.contains(&u))
            }
        },
        FilterField::CompletionStatus => match operator {
            "greater_than" | "less_than" => value.is_number(),
            // A status, or a percent (web's "Percentage" option).
            _ => value.is_number() || matches!(value.as_str(), Some("complete" | "incomplete")),
        },
        FilterField::Flagged | FilterField::Logged => value.is_boolean(),
        FilterField::ThirdParty => {
            matches!(value.as_str(), Some("delegated" | "waiting_for" | "either"))
        }
        FilterField::Actionable => matches!(
            value.as_str(),
            Some("actionable" | "remaining" | "not_actionable" | "someday_maybe")
        ),
        FilterField::HasContent => {
            matches!(value.as_str(), Some("attachments" | "notes" | "either"))
        }
        _ => false,
    };
    if !ok {
        bail!("invalid value for {field_name} {operator}: {value}");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// filterRules envelope
// ---------------------------------------------------------------------------

/// Build the stored/API `filterRules` object: `{"rules": [...]}`.
pub(crate) fn rules_to_filter_rules_json(rules: &[FilterRule]) -> Value {
    json!({ "rules": rules.iter().map(FilterRule::to_json).collect::<Vec<_>>() })
}

/// Parse a stored `filterRules` value into typed rules. `None`/`null` and a
/// missing `rules` key mean "no rules". Any malformed rule fails the whole
/// parse — callers refuse the edit rather than silently dropping rules.
pub(crate) fn parse_filter_rules(filter_rules: Option<&Value>) -> Result<Vec<FilterRule>> {
    let Some(filter_rules) = filter_rules else {
        return Ok(Vec::new());
    };
    if filter_rules.is_null() {
        return Ok(Vec::new());
    }
    if !filter_rules.is_object() {
        bail!("filterRules must be an object, got: {filter_rules}");
    }
    let Some(rules) = filter_rules.get("rules") else {
        return Ok(Vec::new());
    };
    let Some(rules) = rules.as_array() else {
        bail!("filterRules.rules must be an array");
    };
    rules.iter().map(FilterRule::parse).collect()
}

/// Structural validation for sync push — the whole envelope must parse.
pub(crate) fn validate_filter_rules_json(filter_rules: Option<&Value>) -> Result<()> {
    parse_filter_rules(filter_rules).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_field_round_trips_by_api_name() {
        for field in FilterField::ALL {
            assert_eq!(FilterField::from_api_name(field.api_name()), Some(field));
        }
    }

    #[test]
    fn compact_fields_have_options_and_others_do_not() {
        for field in FilterField::ALL {
            assert_eq!(field.is_compact(), !compact_options(field).is_empty());
        }
    }

    #[test]
    fn defaults_match_web_get_default_value_for_rule() {
        assert_eq!(default_value(FilterField::Tags, "contains_any"), json!([]));
        assert_eq!(default_value(FilterField::Project, "equals"), Value::Null);
        assert_eq!(default_value(FilterField::Project, "is_null"), Value::Null);
        assert_eq!(
            default_value(FilterField::DueDate, "in_next"),
            json!({"amount": 7, "unit": "days"})
        );
        assert_eq!(default_value(FilterField::DueDate, "before"), json!(""));
        assert_eq!(
            default_value(FilterField::CreatedAt, "between"),
            json!({"from": "", "to": ""})
        );
        assert_eq!(
            default_value(FilterField::CompletionStatus, "equals"),
            json!("incomplete")
        );
        assert_eq!(
            default_value(FilterField::CompletionStatus, "greater_than"),
            json!(0)
        );
        assert_eq!(default_value(FilterField::Flagged, "equals"), json!(true));
        assert_eq!(
            default_value(FilterField::ThirdParty, "equals"),
            json!("delegated")
        );
        assert_eq!(
            default_value(FilterField::Actionable, "equals"),
            json!("actionable")
        );
        assert_eq!(
            default_value(FilterField::HasContent, "equals"),
            json!("attachments")
        );
    }

    #[test]
    fn new_default_rule_matches_web_handle_add_rule() {
        let rule = FilterRule::new_default();
        assert_eq!(
            rule.to_json(),
            json!({"field": "tags", "operator": "contains_any", "value": []})
        );
    }

    #[test]
    fn parse_accepts_valid_rules_per_family() {
        let valid = [
            json!({"field": "tags", "operator": "contains_all", "value": ["t1", "t2"]}),
            json!({"field": "project", "operator": "equals", "value": "p1"}),
            json!({"field": "project", "operator": "equals", "value": null}),
            json!({"field": "area", "operator": "is_null", "value": null}),
            json!({"field": "created_at", "operator": "in_last", "value": {"amount": 2, "unit": "weeks"}}),
            json!({"field": "due_date", "operator": "in_next", "value": {"amount": 7, "unit": "days"}}),
            json!({"field": "due_date", "operator": "before", "value": "2026-08-01"}),
            json!({"field": "completed_at", "operator": "between", "value": {"from": "2026-01-01", "to": "2026-02-01"}}),
            json!({"field": "completion_status", "operator": "equals", "value": "complete"}),
            json!({"field": "completion_status", "operator": "less_than", "value": 50}),
            json!({"field": "completion_status", "operator": "equals", "value": 50}),
            json!({"field": "completion_status", "operator": "not_equals", "value": 12.5}),
            json!({"field": "flagged", "operator": "equals", "value": true}),
            json!({"field": "third_party", "operator": "not_equals", "value": "waiting_for"}),
            json!({"field": "actionable", "operator": "equals", "value": "someday_maybe"}),
            json!({"field": "has_content", "operator": "equals", "value": "either"}),
        ];
        for rule in valid {
            let parsed = FilterRule::parse(&rule).expect("rule should parse");
            assert_eq!(parsed.to_json(), rule, "round trip must be lossless");
        }
    }

    #[test]
    fn parse_rejects_bad_rules() {
        let invalid = [
            json!({"field": "bogus", "operator": "equals", "value": true}),
            json!({"field": "tags", "operator": "equals", "value": []}),
            json!({"field": "tags", "operator": "contains_any", "value": "not-an-array"}),
            json!({"field": "created_at", "operator": "in_next", "value": {"amount": 7, "unit": "days"}}),
            json!({"field": "due_date", "operator": "in_last", "value": {"amount": 7, "unit": "fortnights"}}),
            json!({"field": "completion_status", "operator": "equals", "value": "done"}),
            json!({"field": "completion_status", "operator": "equals", "value": true}),
            json!({"field": "completion_status", "operator": "less_than", "value": "complete"}),
            json!({"field": "flagged", "operator": "equals", "value": "yes"}),
            json!({"field": "third_party", "operator": "equals", "value": "nobody"}),
            json!({"operator": "equals", "value": true}),
        ];
        for rule in invalid {
            assert!(FilterRule::parse(&rule).is_err(), "should reject: {rule}");
        }
    }

    #[test]
    fn filter_rules_envelope_parses_and_validates() {
        let good = json!({"rules": [
            {"field": "flagged", "operator": "equals", "value": true},
        ]});
        assert_eq!(parse_filter_rules(Some(&good)).unwrap().len(), 1);
        assert!(validate_filter_rules_json(Some(&good)).is_ok());

        assert!(parse_filter_rules(None).unwrap().is_empty());
        assert!(parse_filter_rules(Some(&Value::Null)).unwrap().is_empty());
        assert!(parse_filter_rules(Some(&json!({}))).unwrap().is_empty());

        let bad = json!({"rules": [{"field": "nope", "operator": "equals", "value": 1}]});
        assert!(parse_filter_rules(Some(&bad)).is_err());
        assert!(validate_filter_rules_json(Some(&bad)).is_err());
        assert!(parse_filter_rules(Some(&json!("rules"))).is_err());
    }

    #[test]
    fn compact_option_values_are_accepted_by_parse() {
        for field in FilterField::ALL.into_iter().filter(|f| f.is_compact()) {
            for opt in compact_options(field) {
                let rule = json!({
                    "field": field.api_name(),
                    "operator": opt.operator,
                    "value": opt.value.to_json(),
                });
                assert!(
                    FilterRule::parse(&rule).is_ok(),
                    "compact option must parse: {rule}"
                );
            }
        }
    }
}
