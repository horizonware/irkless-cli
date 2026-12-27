use chrono::NaiveDate;
use serde_json::{Value, json};

use super::*;

/// A Monday.
const TODAY: &str = "2027-01-04";

fn d(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

fn template(id: &str, rule: Value) -> Task {
    let mut recurrence = json!({
        "repeatMode": "schedule",
        "rruleString": "FREQ=DAILY",
        "dateAnchor": "due_date",
        "dtstart": TODAY,
        "exdates": [],
    });
    if let (Some(base), Some(over)) = (recurrence.as_object_mut(), rule.as_object()) {
        for (k, v) in over {
            base.insert(k.clone(), v.clone());
        }
    }
    serde_json::from_value(json!({
        "id": id, "title": format!("Series {id}"), "isTemplate": true,
        "isRecurring": true, "recurrence": recurrence,
    }))
    .unwrap()
}

fn row(id: &str, template_id: &str, extra: Value) -> Task {
    let mut base =
        json!({"id": id, "title": "Real", "isRecurring": true, "templateId": template_id});
    if let (Some(b), Some(e)) = (base.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            b.insert(k.clone(), v.clone());
        }
    }
    serde_json::from_value(base).unwrap()
}

fn window(from: &str, to: &str) -> GhostWindow {
    GhostWindow {
        from: d(from),
        to: d(to),
        today: d(TODAY),
    }
}

fn dues(tasks: &[Task], w: &GhostWindow) -> Vec<String> {
    project_forecast(tasks, w, |_| true)
        .into_iter()
        .map(|(g, _)| format_iso(g.due.unwrap()))
        .collect()
}

#[test]
fn a_daily_series_projects_from_tomorrow_inside_the_window() {
    let tasks = [template("t", json!({}))];
    assert_eq!(
        dues(&tasks, &window("2027-01-01", "2027-01-07")),
        ["2027-01-05", "2027-01-06", "2027-01-07"],
        "today is (about to be) real; window ends inclusive"
    );
}

#[test]
fn exdates_and_filled_slots_are_not_projected() {
    let tasks = [
        template("t", json!({"exdates": ["2027-01-07"]})),
        // A real row on its own slot, and one moved off slot 8 to the 20th.
        row(
            "r6",
            "t",
            json!({"occurrenceDate": "2027-01-06", "dueDate": "2027-01-06"}),
        ),
        row(
            "r8",
            "t",
            json!({"occurrenceDate": "2027-01-08", "dueDate": "2027-01-20"}),
        ),
    ];
    assert_eq!(
        dues(&tasks, &window("2027-01-05", "2027-01-10")),
        ["2027-01-09", "2027-01-10"],
        "after the latest slot (8) only; 7 skipped, 6 and 8 real"
    );
}

#[test]
fn completed_logged_and_trashed_rows_still_consume_their_slot() {
    let tasks = [
        template("t", json!({})),
        row(
            "done",
            "t",
            json!({"occurrenceDate": "2027-01-06", "isCompleted": true, "isLogged": true}),
        ),
        row(
            "binned",
            "t",
            json!({"occurrenceDate": "2027-01-08", "isTrashed": true}),
        ),
    ];
    assert_eq!(
        dues(&tasks, &window("2027-01-05", "2027-01-10")),
        ["2027-01-09", "2027-01-10"]
    );
}

#[test]
fn a_row_without_a_slot_counts_by_its_anchor_date() {
    let tasks = [
        template("t", json!({})),
        row(
            "legacy",
            "t",
            json!({"dueDate": "2027-01-06T00:00:00+00:00"}),
        ),
    ];
    assert_eq!(
        dues(&tasks, &window("2027-01-05", "2027-01-08")),
        ["2027-01-07", "2027-01-08"]
    );
}

#[test]
fn an_ended_series_projects_nothing_past_its_end() {
    let count = [template("t", json!({"count": 3}))];
    assert_eq!(
        dues(&count, &window("2027-01-01", "2027-01-31")),
        ["2027-01-05", "2027-01-06"],
        "COUNT=3 from the 4th: the 4th, 5th, 6th"
    );
    let embedded = [template("t", json!({"rruleString": "FREQ=DAILY;COUNT=2"}))];
    assert_eq!(
        dues(&embedded, &window("2027-01-01", "2027-01-31")),
        ["2027-01-05"]
    );
    let until = [template("t", json!({"until": "2027-01-06"}))];
    assert_eq!(
        dues(&until, &window("2027-01-01", "2027-01-31")),
        ["2027-01-05", "2027-01-06"]
    );
    let used_up = [
        template("t", json!({"count": 2})),
        row("r", "t", json!({"occurrenceDate": "2027-01-05"})),
    ];
    assert!(dues(&used_up, &window("2027-01-01", "2027-01-31")).is_empty());
}

#[test]
fn stopped_trashed_after_completion_and_stale_series_project_nothing() {
    let w = window("2027-01-01", "2027-01-31");
    let stopped = [template(
        "t",
        json!({"stoppedAt": "2027-01-02T10:00:00+00:00"}),
    )];
    assert!(dues(&stopped, &w).is_empty(), "stopped");
    let mut binned = template("t", json!({}));
    binned.is_trashed = true;
    assert!(dues(&[binned], &w).is_empty(), "trashed");
    let after = [template(
        "t",
        json!({"repeatMode": "on_completion", "completionIntervalDays": 3}),
    )];
    assert!(dues(&after, &w).is_empty(), "after completion");
    let mut stale = template("t", json!({}));
    if let Some(r) = stale.recurrence.as_mut() {
        r.exdates = None;
    }
    assert!(dues(&[stale], &w).is_empty(), "rule cached without exdates");
    let mut checklist = template("c", json!({}));
    checklist.parent_id = Some("t".into());
    assert!(
        dues(&[checklist], &w).is_empty(),
        "a checklist row is no series"
    );
}

#[test]
fn a_series_stops_at_thirty_per_window() {
    let tasks = [template("t", json!({}))];
    let out = dues(&tasks, &window("2027-01-01", "2027-12-31"));
    assert_eq!(out.len(), 30);
    assert_eq!(out.last().map(String::as_str), Some("2027-02-03"));
}

#[test]
fn a_lead_offset_shows_a_ghost_only_once_its_start_is_after_today() {
    // Due-anchored, shown 2 days early: slot 6 starts on the 4th (today),
    // so it is (about to be) real; slot 7 starts on the 5th.
    let tasks = [template("t", json!({"dateOffsetDays": 2}))];
    let out = project_forecast(&tasks, &window("2027-01-01", "2027-01-08"), |_| true);
    let first = &out[0].0;
    assert_eq!(
        (first.slot, first.start, first.due),
        (
            d("2027-01-07"),
            Some(d("2027-01-05")),
            Some(d("2027-01-07"))
        )
    );
    assert_eq!(out.len(), 2);
}

#[test]
fn placement_is_by_due_date() {
    // Start-anchored with a 3-day deadline: slot 10 is due the 13th.
    let tasks = [template(
        "t",
        json!({"dateAnchor": "start_date", "dateOffsetDays": 3}),
    )];
    let out = project_forecast(&tasks, &window("2027-01-13", "2027-01-13"), |_| true);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].0.slot, d("2027-01-10"));
    // Start-anchored without a deadline: no due date, no place.
    let undated = [template("t", json!({"dateAnchor": "start_date"}))];
    assert!(dues(&undated, &window("2027-01-01", "2027-01-31")).is_empty());
}

#[test]
fn the_occurrence_carries_the_template_fields_and_passes_through_the_filter() {
    let mut flagged = template("f", json!({}));
    flagged.is_flagged = true;
    flagged.project_id = Some("p".into());
    let plain = template("p", json!({}));
    let w = window("2027-01-05", "2027-01-05");
    let out = project_forecast(&[flagged, plain], &w, |t| t.is_flagged);
    assert_eq!(out.len(), 1);
    let task = &out[0].1;
    assert_eq!(task.template_id.as_deref(), Some("f"));
    assert_eq!(task.project_id.as_deref(), Some("p"));
    assert_eq!(task.due_date.as_deref(), Some("2027-01-05"));
    assert_eq!(task.occurrence_date.as_deref(), Some("2027-01-05"));
    assert!(!task.is_template && !task.is_completed && task.recurrence.is_none());
}

#[test]
fn ghosts_sort_by_due_then_slot_then_series() {
    let tasks = [
        template("b", json!({})),
        template("a", json!({"rruleString": "FREQ=WEEKLY"})),
    ];
    let out = project_forecast(&tasks, &window("2027-01-11", "2027-01-12"), |_| true);
    let keys: Vec<(String, String)> = out
        .iter()
        .map(|(g, _)| (format_iso(g.due.unwrap()), g.template_id.clone()))
        .collect();
    assert_eq!(
        keys,
        [
            ("2027-01-11".to_string(), "a".to_string()),
            ("2027-01-11".to_string(), "b".to_string()),
            ("2027-01-12".to_string(), "b".to_string()),
        ]
    );
}

#[test]
fn the_horizon_is_two_years_ahead() {
    assert_eq!(horizon(d("2027-01-04")), d("2029-01-04"));
    assert_eq!(horizon(d("2028-02-29")), d("2030-02-28"));
}

#[test]
fn only_skips_inside_the_window_matter_and_order_does_not() {
    let mut skips: Vec<String> = (0..5_000)
        .map(|back| format_iso(d("2026-12-31") - Days::new(back)))
        .collect();
    skips.extend(
        [
            "2027-01-08T00:00:00Z",
            "2027-01-0",
            "2027-01-99",
            "2027-01-05",
        ]
        .map(String::from),
    );
    let series = template("t", json!({ "exdates": skips }));
    let w = window("2027-01-05", "2027-01-09");
    assert_eq!(
        dues(&[series], &w),
        ["2027-01-06", "2027-01-07", "2027-01-09"]
    );
}

#[test]
fn a_ghost_carries_the_series_fields_but_not_its_rule() {
    let series = template("t", json!({"exdates": ["2027-01-06"]}));
    let out = project_forecast(&[series], &window("2027-01-05", "2027-01-05"), |_| true);
    let [(_, ghost)] = out.as_slice() else {
        panic!("one ghost, got {}", out.len());
    };
    assert_eq!(ghost.id, "ghost:t:2027-01-05");
    assert_eq!(ghost.title, "Series t");
    assert_eq!(ghost.template_id.as_deref(), Some("t"));
    assert_eq!(ghost.occurrence_date.as_deref(), Some("2027-01-05"));
    assert!(ghost.recurrence.is_none() && ghost.is_recurring && !ghost.is_template);
}
