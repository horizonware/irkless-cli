//! Recurring-series collapse for CLI list views.
//!
//! Mirrors the frontend's `collapseRecurring` display-layer grouping: a
//! recurring series (all instances sharing one `templateId`) is collapsed to a
//! single row — its earliest incomplete instance — and that row's title is
//! suffixed with `(↻ ×N)` where N is the count of suppressed upcoming siblings
//! (only when N >= 1). Non-recurring tasks and completed tasks pass through
//! untouched, and the collapsed row keeps the list position of the series'
//! first-seen member so upstream ordering is preserved.
//!
//! This is a pure, display-only transform: it does not mutate the store and is
//! applied ON for flat list views (Tasks / Anytime / Upcoming), OFF for the
//! Logbook (parity with the frontend, which leaves Forecast/Logbook expanded).

use crate::models::Task;

/// Collapse recurring series in a task list to their earliest incomplete
/// instance, suffixing the surviving row's title with `(↻ ×N)`.
///
/// Grouping key is `template_id`. Only incomplete instances that carry a
/// `template_id` participate; every other task (no template, or completed) is
/// emitted verbatim in its original position. Input order is otherwise
/// preserved: a collapsed series appears where its first member appeared.
pub(crate) fn collapse_recurring(tasks: Vec<Task>) -> Vec<Task> {
    // First pass: for each series, find the earliest incomplete instance and
    // count how many incomplete siblings it suppresses.
    let mut out: Vec<Task> = Vec::with_capacity(tasks.len());

    // Track, per series, the index into `out` where the surviving row lives and
    // how many suppressed siblings we have seen so far.
    let mut series_slot: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let mut suppressed: std::collections::HashMap<String, usize> = std::collections::HashMap::new();

    for task in tasks {
        // Pass through anything that isn't a collapsible recurring instance:
        // no template id, or already completed (completed instances stay
        // visible individually, matching the frontend).
        let is_collapsible = task.template_id.is_some() && !task.is_completed;
        let Some(key) = task.template_id.clone().filter(|_| is_collapsible) else {
            out.push(task);
            continue;
        };

        if let Some(&slot) = series_slot.get(&key) {
            // A surviving row already exists for this series. Decide whether the
            // incoming instance is earlier; if so it replaces the survivor,
            // otherwise it is suppressed. Either way one more sibling exists.
            *suppressed.entry(key.clone()).or_insert(0) += 1;
            if is_earlier(&task, &out[slot]) {
                out[slot] = task;
            }
        } else {
            // First member of this series seen — claim its slot.
            let slot = out.len();
            series_slot.insert(key.clone(), slot);
            suppressed.insert(key.clone(), 0);
            out.push(task);
        }
    }

    // Second pass: apply the `(↻ ×N)` suffix to each surviving series row.
    for (key, &slot) in &series_slot {
        let n = suppressed.get(key).copied().unwrap_or(0);
        if n >= 1 {
            out[slot].title = format!("{} (\u{21bb} \u{d7}{n})", out[slot].title);
        }
    }

    out
}

/// Ordering used to pick the "earliest" instance of a series. Prefers a lower
/// `instance_number`; falls back to the rank VALUE of `order`, then
/// `due_date`, then `id` for total determinism.
fn is_earlier(candidate: &Task, current: &Task) -> bool {
    match (candidate.instance_number, current.instance_number) {
        (Some(a), Some(b)) if a != b => return a < b,
        (Some(_), None) => return true,
        (None, Some(_)) => return false,
        _ => {}
    }
    match crate::core::rank::sets::compare_rank_values(
        candidate.order.as_deref(),
        current.order.as_deref(),
    ) {
        std::cmp::Ordering::Equal => {}
        ord => return ord.is_lt(),
    }
    match cmp_opt(candidate.due_date.as_deref(), current.due_date.as_deref()) {
        std::cmp::Ordering::Equal => {}
        ord => return ord.is_lt(),
    }
    candidate.id < current.id
}

/// Compare two optional strings, treating `Some` as ordering before `None`
/// (a present sort key is "earlier" than a missing one).
fn cmp_opt(a: Option<&str>, b: Option<&str>) -> std::cmp::Ordering {
    match (a, b) {
        (Some(a), Some(b)) => a.cmp(b),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn task(id: &str) -> Task {
        serde_json::from_value(json!({ "id": id, "title": id })).unwrap()
    }

    /// Recurring instance: id, title, template id, instance number.
    fn inst(id: &str, template: &str, num: i32) -> Task {
        serde_json::from_value(json!({
            "id": id,
            "title": id,
            "templateId": template,
            "instanceNumber": num,
        }))
        .unwrap()
    }

    #[test]
    fn deserialises_template_and_instance_fields() {
        let t = inst("a", "tmpl-1", 3);
        assert_eq!(t.template_id.as_deref(), Some("tmpl-1"));
        assert_eq!(t.instance_number, Some(3));
    }

    #[test]
    fn non_recurring_tasks_pass_through_untouched() {
        let input = vec![task("a"), task("b"), task("c")];
        let out = collapse_recurring(input);
        assert_eq!(out.len(), 3);
        assert_eq!(
            out.iter().map(|t| t.title.clone()).collect::<Vec<_>>(),
            vec!["a", "b", "c"]
        );
    }

    #[test]
    fn collapses_series_to_earliest_incomplete_with_suffix() {
        let input = vec![
            inst("i2", "tmpl", 2),
            inst("i1", "tmpl", 1),
            inst("i3", "tmpl", 3),
        ];
        let out = collapse_recurring(input);
        assert_eq!(out.len(), 1);
        // Earliest by instance_number is i1; two siblings suppressed.
        assert_eq!(out[0].id, "i1");
        assert_eq!(out[0].title, "i1 (\u{21bb} \u{d7}2)");
    }

    #[test]
    fn collapsed_row_keeps_first_seen_position() {
        // Series 'tmpl' first appears at index 1; it should collapse in place.
        let input = vec![
            task("plain-a"),
            inst("i2", "tmpl", 2),
            task("plain-b"),
            inst("i1", "tmpl", 1),
        ];
        let out = collapse_recurring(input);
        assert_eq!(
            out.iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
            vec!["plain-a", "i1", "plain-b"]
        );
        assert_eq!(out[1].title, "i1 (\u{21bb} \u{d7}1)");
    }

    #[test]
    fn single_instance_series_gets_no_suffix() {
        // On-completion-mode series surface one instance at a time — N == 0.
        let input = vec![inst("only", "tmpl", 1)];
        let out = collapse_recurring(input);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "only");
        assert_eq!(out[0].title, "only"); // no suffix when N < 1
    }

    #[test]
    fn completed_instances_stay_visible_individually() {
        let mut done = inst("done", "tmpl", 1);
        done.is_completed = true;
        let input = vec![done, inst("next", "tmpl", 2), inst("later", "tmpl", 3)];
        let out = collapse_recurring(input);
        // Completed 'done' passes through; incomplete 2 & 3 collapse to 'next'.
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].id, "done");
        assert_eq!(out[0].title, "done");
        assert_eq!(out[1].id, "next");
        assert_eq!(out[1].title, "next (\u{21bb} \u{d7}1)");
    }

    #[test]
    fn multiple_series_are_grouped_independently() {
        let input = vec![
            inst("a1", "A", 1),
            inst("b1", "B", 1),
            inst("a2", "A", 2),
            inst("b2", "B", 2),
            task("plain"),
        ];
        let out = collapse_recurring(input);
        assert_eq!(
            out.iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
            vec!["a1", "b1", "plain"]
        );
        assert_eq!(out[0].title, "a1 (\u{21bb} \u{d7}1)");
        assert_eq!(out[1].title, "b1 (\u{21bb} \u{d7}1)");
    }

    #[test]
    fn falls_back_to_order_when_instance_number_absent() {
        let mut early = task("early");
        early.template_id = Some("tmpl".into());
        early.order = Some("aaa".into());
        let mut late = task("late");
        late.template_id = Some("tmpl".into());
        late.order = Some("zzz".into());
        let out = collapse_recurring(vec![late, early]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "early");
        assert_eq!(out[0].title, "early (\u{21bb} \u{d7}1)");
    }

    #[test]
    fn count_is_correct_for_large_series() {
        let input: Vec<Task> = (1..=5).map(|n| inst(&format!("i{n}"), "tmpl", n)).collect();
        let out = collapse_recurring(input);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "i1");
        assert_eq!(out[0].title, "i1 (\u{21bb} \u{d7}4)");
    }
}
