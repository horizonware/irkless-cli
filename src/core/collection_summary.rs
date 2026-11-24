//! Natural-English summary of a Collection's filter rules.
//!
//! Renders `Collection.filterRules` as a readable sentence for the quote box
//! above the Collections task list — *"Incomplete tasks in the Household
//! area, created in the last week"* — never a mechanical field dump. Pure
//! and UI-independent so the web frontend can port the wording later; entity
//! names are supplied through [`NameResolver`]. Rules are parsed
//! rule-by-rule (like the evaluator in `query::collections`): one malformed
//! rule degrades to an "unrecognised filter" clause instead of killing the
//! sentence.

use serde_json::Value;

use crate::core::collection_rules::{FilterField, FilterRule};
use crate::models::Collection;

/// Supplies display names for entity ids referenced by rules. `App`
/// implements this over its synced state; tests use a stub.
pub(crate) trait NameResolver {
    fn area_name(&self, id: &str) -> Option<&str>;
    fn project_name(&self, id: &str) -> Option<&str>;
    fn tag_name(&self, id: &str) -> Option<&str>;
}

/// One rule rendered for the sentence. `adjective` is set when the clause
/// can fold into the subject ("Incomplete flagged tasks"); `fragment` is
/// the standalone form used for `any` lists and adjective overflow.
struct Clause {
    adjective: Option<String>,
    fragment: String,
}

impl Clause {
    fn adjective(word: &str) -> Self {
        Self {
            adjective: Some(word.to_string()),
            fragment: word.to_string(),
        }
    }

    fn fragment(text: impl Into<String>) -> Self {
        Self {
            adjective: None,
            fragment: text.into(),
        }
    }

    fn unrecognised() -> Self {
        Self::fragment("matching an unrecognised filter")
    }
}

/// Maximum adjectives folded into the subject; overflow demotes to a
/// trailing "that are …" fragment.
const MAX_ADJECTIVES: usize = 2;

/// Build the one-sentence summary of a collection's filter rules.
pub(crate) fn summarize_collection(collection: &Collection, names: &dyn NameResolver) -> String {
    let rules: Vec<&Value> = collection
        .filter_rules
        .as_ref()
        .and_then(|fr| fr.get("rules"))
        .and_then(Value::as_array)
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    if rules.is_empty() {
        // The evaluator returns an empty list for no rules, so "All tasks"
        // would mislead.
        return "No filters — showing no tasks".to_string();
    }

    let clauses: Vec<Clause> = rules
        .iter()
        .map(|r| match FilterRule::parse(r) {
            Ok(rule) => clause_for_rule(&rule, names),
            Err(_) => Clause::unrecognised(),
        })
        .collect();

    let any = collection.match_logic.as_deref() == Some("any");
    if any && clauses.len() > 1 {
        // Folding adjectives implies AND, so `any` keeps every clause as a
        // list item.
        let items: Vec<&str> = clauses.iter().map(|c| c.fragment.as_str()).collect();
        return format!("Tasks matching any of: {}", items.join("; "));
    }

    let mut adjectives: Vec<String> = Vec::new();
    let mut demoted: Vec<String> = Vec::new();
    let mut fragments: Vec<String> = Vec::new();
    for clause in clauses {
        match clause.adjective {
            Some(adj) if adjectives.len() < MAX_ADJECTIVES => adjectives.push(adj),
            Some(adj) => demoted.push(adj),
            None => fragments.push(clause.fragment),
        }
    }
    if !demoted.is_empty() {
        // Keep the restrictive clause next to the noun, ahead of the other
        // fragments.
        fragments.insert(0, format!("that are {}", join_with(&demoted, "and")));
    }

    let mut sentence = adjectives.join(" ");
    if sentence.is_empty() {
        sentence = "tasks".to_string();
    } else {
        sentence.push_str(" tasks");
    }
    for (i, fragment) in fragments.iter().enumerate() {
        if i == 0 {
            sentence.push(' ');
        } else if i + 1 == fragments.len() && fragments.len() > 2 {
            sentence.push_str(", and ");
        } else {
            sentence.push_str(", ");
        }
        sentence.push_str(fragment);
    }
    capitalize(&sentence)
}

fn clause_for_rule(rule: &FilterRule, names: &dyn NameResolver) -> Clause {
    let op = rule.operator.as_str();
    let value = &rule.value;
    match rule.field {
        FilterField::Tags => tags_clause(op, value, names),
        FilterField::Project => entity_clause(
            op,
            value,
            "project",
            |id| names.project_name(id).map(str::to_string),
            "with no project",
            "assigned to a project",
        ),
        FilterField::Area => entity_clause(
            op,
            value,
            "area",
            |id| names.area_name(id).map(str::to_string),
            "with no area",
            "in an area",
        ),
        f if f.is_date() => date_clause(f, op, value),
        FilterField::CompletionStatus => completion_clause(op, value),
        FilterField::Flagged => flag_clause(op, value, "flagged", "unflagged"),
        FilterField::Logged => logged_clause(op, value),
        FilterField::ThirdParty => third_party_clause(op, value),
        FilterField::Actionable => actionable_clause(op, value),
        FilterField::HasContent => has_content_clause(op, value),
        _ => Clause::unrecognised(),
    }
}

// ---------------------------------------------------------------------------
// Per-family clauses
// ---------------------------------------------------------------------------

fn tags_clause(op: &str, value: &Value, names: &dyn NameResolver) -> Clause {
    let ids: Vec<&str> = value
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if ids.is_empty() {
        // The evaluator's contains_any [] matches nothing; say so neutrally.
        return Clause::fragment("with an empty tag filter");
    }
    let labels: Vec<String> = ids
        .iter()
        .map(|id| {
            names
                .tag_name(id)
                .map_or_else(|| "an unknown tag".to_string(), |n| format!("#{n}"))
        })
        .collect();
    match op {
        "contains_any" => Clause::fragment(format!("tagged {}", join_with(&labels, "or"))),
        "contains_all" => Clause::fragment(format!("tagged {}", join_with(&labels, "and"))),
        "not_contains" => Clause::fragment(format!("not tagged {}", join_with(&labels, "or"))),
        _ => Clause::unrecognised(),
    }
}

fn entity_clause(
    op: &str,
    value: &Value,
    noun: &str,
    resolve: impl Fn(&str) -> Option<String>,
    none_text: &str,
    some_text: &str,
) -> Clause {
    let named = |id: &str| {
        resolve(id).map_or_else(
            || format!("an unknown {noun}"),
            |name| format!("the {name} {noun}"),
        )
    };
    match (op, value.as_str()) {
        // The web allows saving `equals null`; the evaluator treats it as
        // "field is empty".
        ("equals", None) | ("is_null", _) => Clause::fragment(none_text),
        ("equals", Some(id)) => Clause::fragment(format!("in {}", named(id))),
        ("not_equals", Some(id)) => Clause::fragment(format!("not in {}", named(id))),
        ("not_equals", None) | ("is_not_null", _) => Clause::fragment(some_text),
        _ => Clause::unrecognised(),
    }
}

fn date_clause(field: FilterField, op: &str, value: &Value) -> Clause {
    let verb = match field {
        FilterField::CreatedAt => "created",
        FilterField::UpdatedAt => "updated",
        FilterField::CompletedAt => "completed",
        FilterField::StartDate => "starting",
        FilterField::DueDate => "due",
        _ => return Clause::unrecognised(),
    };
    match op {
        "in_last" => Clause::fragment(format!("{verb} in the last {}", humanize_period(value))),
        "not_in_last" => {
            Clause::fragment(format!("not {verb} in the last {}", humanize_period(value)))
        }
        "in_next" => Clause::fragment(format!("{verb} in the next {}", humanize_period(value))),
        "not_in_next" => {
            Clause::fragment(format!("not {verb} in the next {}", humanize_period(value)))
        }
        "before" => Clause::fragment(format!("{verb} before {}", humanize_date_value(value))),
        "after" => Clause::fragment(format!("{verb} after {}", humanize_date_value(value))),
        "between" => Clause::fragment(format!("{verb} between {}", humanize_date_range(value))),
        "is_null" => match field {
            FilterField::CompletedAt => Clause::fragment("never completed"),
            FilterField::StartDate => Clause::fragment("with no start date"),
            FilterField::DueDate => Clause::fragment("with no due date"),
            _ => Clause::unrecognised(),
        },
        "is_not_null" => match field {
            FilterField::StartDate => Clause::fragment("with a start date"),
            FilterField::DueDate => Clause::fragment("with a due date"),
            _ => Clause::unrecognised(),
        },
        _ => Clause::unrecognised(),
    }
}

fn completion_clause(op: &str, value: &Value) -> Clause {
    if let Some(status) = value.as_str() {
        let complete = (status == "complete") != (op == "not_equals");
        return Clause::adjective(if complete { "complete" } else { "incomplete" });
    }
    let Some(n) = value.as_f64() else {
        return Clause::unrecognised();
    };
    match op {
        "greater_than" => Clause::fragment(format!("more than {}% complete", format_number(n))),
        "less_than" => Clause::fragment(format!("less than {}% complete", format_number(n))),
        _ => Clause::unrecognised(),
    }
}

fn flag_clause(op: &str, value: &Value, on: &str, off: &str) -> Clause {
    let Some(v) = value.as_bool() else {
        return Clause::unrecognised();
    };
    Clause::adjective(if v == (op == "not_equals") { off } else { on })
}

fn logged_clause(op: &str, value: &Value) -> Clause {
    let Some(v) = value.as_bool() else {
        return Clause::unrecognised();
    };
    if v == (op == "not_equals") {
        Clause::fragment("not yet logged")
    } else {
        Clause::adjective("logged")
    }
}

fn third_party_clause(op: &str, value: &Value) -> Clause {
    let negated = op == "not_equals";
    match (value.as_str(), negated) {
        (Some("delegated"), false) => Clause::adjective("delegated"),
        (Some("delegated"), true) => Clause::fragment("not delegated"),
        (Some("waiting_for"), false) => Clause::fragment("waiting on someone"),
        (Some("waiting_for"), true) => Clause::fragment("not waiting on someone"),
        (Some("either"), false) => Clause::fragment("delegated or waiting on someone"),
        (Some("either"), true) => Clause::fragment("neither delegated nor waiting on someone"),
        _ => Clause::unrecognised(),
    }
}

fn actionable_clause(op: &str, value: &Value) -> Clause {
    let negated = op == "not_equals";
    match (value.as_str(), negated) {
        (Some("actionable"), false) | (Some("not_actionable"), true) => {
            Clause::adjective("actionable")
        }
        (Some("actionable"), true) | (Some("not_actionable"), false) => {
            Clause::fragment("not actionable")
        }
        (Some("remaining"), false) => Clause::adjective("remaining"),
        (Some("remaining"), true) => Clause::fragment("not remaining"),
        (Some("someday_maybe"), false) => Clause::adjective("someday/maybe"),
        (Some("someday_maybe"), true) => Clause::fragment("not someday/maybe"),
        _ => Clause::unrecognised(),
    }
}

fn has_content_clause(op: &str, value: &Value) -> Clause {
    let what = match value.as_str() {
        Some("attachments") => "attachments",
        Some("notes") => "notes",
        Some("either") => "attachments or notes",
        _ => return Clause::unrecognised(),
    };
    if op == "not_equals" {
        Clause::fragment(format!("without {what}"))
    } else {
        Clause::fragment(format!("with {what}"))
    }
}

// ---------------------------------------------------------------------------
// Humanising helpers
// ---------------------------------------------------------------------------

/// `{amount, unit}` → "week", "2 weeks", "3 days", "month"…
fn humanize_period(value: &Value) -> String {
    let amount = value.get("amount").and_then(Value::as_i64).unwrap_or(0);
    let unit = value.get("unit").and_then(Value::as_str).unwrap_or("days");
    match (unit, amount) {
        ("days", 7) => "week".to_string(),
        ("days", 14) => "2 weeks".to_string(),
        (unit, 1) => unit.trim_end_matches('s').to_string(),
        (unit, n) => format!("{n} {unit}"),
    }
}

/// "2026-08-01" → "1 Aug 2026"; unparseable stays raw.
fn humanize_date_value(value: &Value) -> String {
    let raw = value.as_str().unwrap_or_default();
    parse_date(raw).map_or_else(|| raw.to_string(), |d| d.format("%-d %b %Y").to_string())
}

/// `{from, to}` → "1 Jan and 1 Feb 2026" (year elided on "from" when both
/// fall in the same year).
fn humanize_date_range(value: &Value) -> String {
    let raw = |key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default();
    let (raw_from, raw_to) = (raw("from"), raw("to"));
    match (parse_date(raw_from), parse_date(raw_to)) {
        (Some(from), Some(to)) if chrono::Datelike::year(&from) == chrono::Datelike::year(&to) => {
            format!("{} and {}", from.format("%-d %b"), to.format("%-d %b %Y"))
        }
        (from, to) => format!(
            "{} and {}",
            from.map_or_else(
                || raw_from.to_string(),
                |d| d.format("%-d %b %Y").to_string()
            ),
            to.map_or_else(|| raw_to.to_string(), |d| d.format("%-d %b %Y").to_string()),
        ),
    }
}

fn parse_date(raw: &str) -> Option<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        .ok()
        .or_else(|| {
            chrono::DateTime::parse_from_rfc3339(raw)
                .ok()
                .map(|d| d.date_naive())
        })
}

fn format_number(n: f64) -> String {
    if n.fract() == 0.0 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// "a" / "a or b" / "a, b, or c"
fn join_with(items: &[String], conjunction: &str) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} {conjunction} {b}"),
        [rest @ .., last] => format!("{}, {conjunction} {last}", rest.join(", ")),
    }
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests;
