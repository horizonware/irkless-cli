use super::*;
use chrono::Duration;
use serde_json::json;

fn data() -> QueryData {
    QueryData {
        tasks: vec![],
        projects: vec![],
        areas: vec![],
        tags: vec![],
    }
}

fn task(id: &str, json_extra: serde_json::Value) -> Task {
    let mut v = json!({"id": id, "title": id});
    if let Some(obj) = json_extra.as_object() {
        for (k, val) in obj {
            v[k] = val.clone();
        }
    }
    serde_json::from_value(v).unwrap()
}

fn area(id: &str, name: &str) -> Area {
    serde_json::from_value(json!({"id": id, "name": name})).unwrap()
}

fn project(id: &str, name: &str, area_id: Option<&str>) -> Project {
    serde_json::from_value(json!({
        "id": id, "name": name, "areaId": area_id,
    }))
    .unwrap()
}

fn empty_filter() -> FilterArgs {
    FilterArgs {
        filter: None,
        flagged: false,
        overdue: false,
        area: None,
        project: None,
        tag: None,
        before: None,
        after: None,
    }
}

fn empty_sort() -> SortArgs {
    SortArgs {
        sort: None,
        reverse: false,
    }
}

// ── apply_task_filters ───────────────────────────────────────────────

#[test]
fn entity_query_excludes_completed_tasks() {
    let mut d = data();
    d.tasks = vec![
        task("a", json!({"isCompleted": true})),
        task("b", json!({})),
    ];
    let out = apply_task_filters(&d, &empty_filter());
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].id, "b");
}

#[test]
fn text_filter_matches_title_case_insensitive() {
    let d = data();
    let tasks = vec![
        task("a", json!({"title": "Buy Milk"})),
        task("b", json!({"title": "Walk dog"})),
    ];
    let mut f = empty_filter();
    f.filter = Some("MILK".into());
    let out = apply_task_filters_to(tasks, &d, &f);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].title, "Buy Milk");
}

#[test]
fn text_filter_matches_notes() {
    let d = data();
    let tasks = vec![
        task("a", json!({"title": "X", "notes": "Important reminder"})),
        task("b", json!({"title": "Y"})),
    ];
    let mut f = empty_filter();
    f.filter = Some("important".into());
    let out = apply_task_filters_to(tasks, &d, &f);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].id, "a");
}

#[test]
fn flagged_filter_excludes_unflagged() {
    let d = data();
    let tasks = vec![task("a", json!({"isFlagged": true})), task("b", json!({}))];
    let mut f = empty_filter();
    f.flagged = true;
    let out = apply_task_filters_to(tasks, &d, &f);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].id, "a");
}

#[test]
fn overdue_filter_excludes_non_overdue() {
    let d = data();
    let tasks = vec![task("a", json!({"isOverdue": true})), task("b", json!({}))];
    let mut f = empty_filter();
    f.overdue = true;
    let out = apply_task_filters_to(tasks, &d, &f);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].id, "a");
}

#[test]
fn area_filter_matches_uuid() {
    let mut d = data();
    d.areas = vec![area("area-1", "Work")];
    let tasks = vec![
        task("a", json!({"areaId": "area-1"})),
        task("b", json!({"areaId": "area-2"})),
    ];
    let mut f = empty_filter();
    f.area = Some("area-1".into());
    let out = apply_task_filters_to(tasks, &d, &f);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].id, "a");
}

#[test]
fn area_filter_matches_name_substring_case_insensitive() {
    let mut d = data();
    d.areas = vec![area("area-1", "Work Stuff"), area("area-2", "Personal")];
    let tasks = vec![
        task("a", json!({"areaId": "area-1"})),
        task("b", json!({"areaId": "area-2"})),
    ];
    let mut f = empty_filter();
    f.area = Some("WORK".into());
    let out = apply_task_filters_to(tasks, &d, &f);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].id, "a");
}

#[test]
fn area_filter_excludes_orphaned_tasks() {
    let mut d = data();
    d.areas = vec![area("area-1", "Work")];
    let tasks = vec![task("a", json!({"areaId": null}))];
    let mut f = empty_filter();
    f.area = Some("Work".into());
    let out = apply_task_filters_to(tasks, &d, &f);
    assert!(out.is_empty());
}

#[test]
fn project_filter_matches_name_substring() {
    let mut d = data();
    d.projects = vec![project("p-1", "Renovation", None)];
    let tasks = vec![
        task("a", json!({"projectId": "p-1"})),
        task("b", json!({"projectId": "p-2"})),
    ];
    let mut f = empty_filter();
    f.project = Some("renov".into());
    let out = apply_task_filters_to(tasks, &d, &f);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].id, "a");
}

#[test]
fn tag_filter_matches_any_tag_name_substring() {
    let d = data();
    let tasks = vec![
        task("a", json!({"tags": [{"id": "t1", "name": "Urgent"}]})),
        task("b", json!({"tags": [{"id": "t2", "name": "Later"}]})),
    ];
    let mut f = empty_filter();
    f.tag = Some("URG".into());
    let out = apply_task_filters_to(tasks, &d, &f);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].id, "a");
}

#[test]
fn before_filter_uses_either_due_or_start_date() {
    let d = data();
    let tasks = vec![
        task("a", json!({"dueDate": "2025-01-15T00:00:00Z"})),
        task("b", json!({"startDate": "2025-01-01"})),
        task("c", json!({"dueDate": "2025-12-31"})),
    ];
    let mut f = empty_filter();
    f.before = Some("2025-06-01".into());
    let out = apply_task_filters_to(tasks, &d, &f);
    let ids: Vec<_> = out.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec!["a", "b"]);
}

#[test]
fn after_filter_uses_either_due_or_start_date() {
    let d = data();
    let tasks = vec![
        task("a", json!({"dueDate": "2025-01-15"})),
        task("b", json!({"startDate": "2025-12-01"})),
    ];
    let mut f = empty_filter();
    f.after = Some("2025-06-01".into());
    let out = apply_task_filters_to(tasks, &d, &f);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].id, "b");
}

#[test]
fn date_filter_excludes_tasks_with_no_dates() {
    let d = data();
    let tasks = vec![task("a", json!({}))];
    let mut f = empty_filter();
    f.before = Some("2025-12-31".into());
    assert!(apply_task_filters_to(tasks.clone(), &d, &f).is_empty());
    f.before = None;
    f.after = Some("2000-01-01".into());
    assert!(apply_task_filters_to(tasks, &d, &f).is_empty());
}

#[test]
fn combined_filters_are_anded() {
    let d = data();
    let tasks = vec![
        task("a", json!({"title": "Buy milk", "isFlagged": true})),
        task("b", json!({"title": "Buy bread", "isFlagged": false})),
        task("c", json!({"title": "Walk dog", "isFlagged": true})),
    ];
    let mut f = empty_filter();
    f.filter = Some("Buy".into());
    f.flagged = true;
    let out = apply_task_filters_to(tasks, &d, &f);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].id, "a");
}

// ── apply_project_filters ────────────────────────────────────────────

#[test]
fn project_filters_text_and_area() {
    let mut d = data();
    d.areas = vec![area("a1", "Work")];
    d.projects = vec![
        project("p1", "Backend Refactor", Some("a1")),
        project("p2", "Backend Old", None),
        project("p3", "Frontend", Some("a1")),
    ];
    let mut f = empty_filter();
    f.filter = Some("backend".into());
    f.area = Some("Work".into());
    let out = apply_project_filters(&d, &f);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].id, "p1");
}

// ── sort_tasks ───────────────────────────────────────────────────────

#[test]
fn sort_tasks_by_title_ignores_case() {
    let tasks = vec![
        task("a", json!({"title": "banana"})),
        task("b", json!({"title": "Apple"})),
    ];
    let mut s = empty_sort();
    s.sort = Some(SortField::Title);
    let out = sort_tasks(tasks, &s);
    assert_eq!(out[0].title, "Apple");
    assert_eq!(out[1].title, "banana");
}

#[test]
fn sort_tasks_reverse() {
    let tasks = vec![
        task("a", json!({"title": "Apple"})),
        task("b", json!({"title": "Banana"})),
    ];
    let mut s = empty_sort();
    s.sort = Some(SortField::Title);
    s.reverse = true;
    let out = sort_tasks(tasks, &s);
    assert_eq!(out[0].title, "Banana");
}

#[test]
fn sort_tasks_by_order_puts_none_last() {
    let tasks = vec![
        task("a", json!({"order": null})),
        task("b", json!({"order": "0|hzzzzz"})),
        task("c", json!({"order": "0|aaaaaa"})),
    ];
    let s = empty_sort(); // default = Order
    let out = sort_tasks(tasks, &s);
    assert_eq!(out[0].id, "c");
    assert_eq!(out[1].id, "b");
    assert_eq!(out[2].id, "a");
}

#[test]
fn sort_by_order_compares_rank_values_then_created_at_then_id() {
    let tasks = vec![
        // `0|i` is 0.i — greater than `0|hz` (no legacy left-padding).
        task(
            "z-late",
            json!({"order": "0|i", "createdAt": "2026-01-02T00:00:00Z"}),
        ),
        task(
            "y-early",
            json!({"order": "0|i0", "createdAt": "2026-01-01T00:00:00Z"}),
        ),
        task("x", json!({"order": "0|hz"})),
        task(
            "w-same",
            json!({"order": "0|i", "createdAt": "2026-01-02T00:00:00Z"}),
        ),
    ];
    let out = sort_tasks(tasks, &empty_sort());
    let ids: Vec<&str> = out.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec!["x", "y-early", "w-same", "z-late"]);
}

#[test]
fn projects_and_areas_sort_by_rank_then_created_at() {
    let projects: Vec<Project> = vec![
        serde_json::from_value(
            json!({"id": "p2", "name": "B", "order": "0|m", "createdAt": "2026-01-02T00:00:00Z"}),
        )
        .unwrap(),
        serde_json::from_value(
            json!({"id": "p1", "name": "A", "order": "0|m0", "createdAt": "2026-01-01T00:00:00Z"}),
        )
        .unwrap(),
    ];
    let out = sort_projects(projects, &empty_sort());
    assert_eq!(
        out[0].id, "p1",
        "equal rank values: earlier createdAt first"
    );
    let areas: Vec<Area> = vec![
        serde_json::from_value(json!({"id": "a2", "name": "B", "order": "0|m"})).unwrap(),
        serde_json::from_value(json!({"id": "a1", "name": "A", "order": "0|m"})).unwrap(),
    ];
    let out = sort_areas(areas, &empty_sort());
    assert_eq!(out[0].id, "a1", "equal rank, no createdAt: id decides");
}

#[test]
fn sort_tasks_by_due_date() {
    let tasks = vec![
        task("a", json!({"dueDate": "2025-12-01"})),
        task("b", json!({"dueDate": "2025-01-01"})),
    ];
    let mut s = empty_sort();
    s.sort = Some(SortField::DueDate);
    let out = sort_tasks(tasks, &s);
    assert_eq!(out[0].id, "b");
}

#[test]
fn sort_projects_by_title_lowercases() {
    let projects = vec![project("a", "Zebra", None), project("b", "apple", None)];
    let mut s = empty_sort();
    s.sort = Some(SortField::Title);
    let out = sort_projects(projects, &s);
    assert_eq!(out[0].name, "apple");
}

#[test]
fn sort_areas_default_is_order() {
    let areas: Vec<Area> = vec![
        serde_json::from_value(json!({"id": "a", "name": "Z", "order": "0|z"})).unwrap(),
        serde_json::from_value(json!({"id": "b", "name": "A", "order": "0|a"})).unwrap(),
    ];
    let s = empty_sort();
    let out = sort_areas(areas, &s);
    assert_eq!(out[0].id, "b");
}

#[test]
fn sort_tags_default_is_title() {
    let tags: Vec<Tag> = vec![
        serde_json::from_value(json!({"id": "1", "name": "Urgent"})).unwrap(),
        serde_json::from_value(json!({"id": "2", "name": "Later"})).unwrap(),
    ];
    let s = empty_sort();
    let out = sort_tags(tags, &s);
    assert_eq!(out[0].name, "Later");
}

// ── apply_forecast ───────────────────────────────────────────────────

fn ymd(offset_days: i64) -> String {
    (Utc::now().date_naive() + Duration::days(offset_days)).to_string()
}

fn proj(id: &str, json_extra: serde_json::Value) -> Project {
    let mut v = json!({"id": id, "name": id});
    if let Some(obj) = json_extra.as_object() {
        for (k, val) in obj {
            v[k] = val.clone();
        }
    }
    serde_json::from_value(v).unwrap()
}

#[test]
fn forecast_includes_due_within_window_and_overdue() {
    let tasks = vec![
        task("overdue", json!({"dueDate": ymd(-3)})),
        task("soon", json!({"dueDate": ymd(2)})),
        task("far", json!({"dueDate": ymd(30)})),
        task("none", json!({})),
    ];
    let out = apply_forecast(tasks, 7, &DateBasis::Due);
    let ids: Vec<_> = out.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec!["overdue", "soon"]);
}

#[test]
fn a_forecast_past_the_calendar_covers_every_date_that_way() {
    let due = || vec![task("t", json!({"dueDate": "2026-10-01T00:00:00Z"}))];
    for days in [i64::MAX, 9_999_999_999_999, 4_000_000] {
        assert_eq!(apply_forecast(due(), days, &DateBasis::Due).len(), 1);
        assert!(apply_forecast(due(), -days, &DateBasis::Due).is_empty());
    }
    assert!(apply_forecast(due(), i64::MIN, &DateBasis::Due).is_empty());
}

#[test]
fn forecast_by_due_ignores_defer_date() {
    let tasks = vec![task("a", json!({"startDate": ymd(1)}))];
    // Defer date is within window but basis is Due → excluded.
    assert!(apply_forecast(tasks, 7, &DateBasis::Due).is_empty());
}

#[test]
fn forecast_by_defer_uses_start_date() {
    let tasks = vec![task("a", json!({"startDate": ymd(1)}))];
    let out = apply_forecast(tasks, 7, &DateBasis::Defer);
    assert_eq!(out.len(), 1);
}

#[test]
fn forecast_either_matches_due_or_defer() {
    let tasks = vec![
        task("a", json!({"dueDate": ymd(2)})),
        task("b", json!({"startDate": ymd(3)})),
        task("c", json!({"dueDate": ymd(40)})),
    ];
    let out = apply_forecast(tasks, 7, &DateBasis::Either);
    let ids: Vec<_> = out.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec!["a", "b"]);
}

#[test]
fn forecast_then_collapse_shows_one_row_per_recurring_series() {
    let tasks = vec![
        task(
            "i1",
            json!({"dueDate": ymd(1), "templateId": "tmpl", "instanceNumber": 1}),
        ),
        task(
            "i2",
            json!({"dueDate": ymd(2), "templateId": "tmpl", "instanceNumber": 2}),
        ),
        task("plain", json!({"dueDate": ymd(3)})),
    ];
    let out =
        crate::query::recurring::collapse_recurring(apply_forecast(tasks, 7, &DateBasis::Due));
    let ids: Vec<_> = out.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec!["i1", "plain"]);
}

#[test]
fn forecast_excludes_completed() {
    let tasks = vec![task("a", json!({"dueDate": ymd(1), "isCompleted": true}))];
    assert!(apply_forecast(tasks, 7, &DateBasis::Due).is_empty());
}

// ── review_due ───────────────────────────────────────────────────────

#[test]
fn review_due_includes_never_reviewed_with_interval() {
    let projects = vec![proj("a", json!({"reviewInterval": 7}))];
    let out = review_due(&projects, None);
    assert_eq!(out.len(), 1);
}

#[test]
fn review_due_excludes_never_reviewed_without_interval() {
    let projects = vec![proj("a", json!({}))];
    assert!(review_due(&projects, None).is_empty());
}

/// Logged projects live in the Logbook only: neither the projects query
/// nor the review query lists one.
#[test]
fn project_queries_skip_logged_projects() {
    let mut logged = project("p2", "Done", None);
    logged.is_completed = true;
    logged.is_logged = true;
    let mut d = data();
    d.projects = vec![project("p1", "Live", None), logged];
    for p in &mut d.projects {
        p.is_overdue_for_review = true;
    }
    let ids = |ps: Vec<Project>| ps.into_iter().map(|p| p.id).collect::<Vec<_>>();
    assert_eq!(ids(apply_project_filters(&d, &empty_filter())), ["p1"]);
    assert_eq!(ids(review_due(&d.projects, None)), ["p1"]);
}

#[test]
fn review_due_includes_overdue_and_due_soon_flags() {
    let projects = vec![
        proj(
            "a",
            json!({"reviewInterval": 7, "lastReviewedAt": ymd(-30), "isOverdueForReview": true}),
        ),
        proj(
            "b",
            json!({"reviewInterval": 7, "lastReviewedAt": ymd(-5), "isDueSoonForReview": true}),
        ),
    ];
    assert_eq!(review_due(&projects, None).len(), 2);
}

#[test]
fn review_within_widens_to_upcoming() {
    let next = (Utc::now() + Duration::days(5)).to_rfc3339();
    let projects = vec![proj(
        "a",
        json!({"reviewInterval": 7, "lastReviewedAt": ymd(-2), "nextReviewDate": next}),
    )];
    // Not due now…
    assert!(review_due(&projects, None).is_empty());
    // …but within a 10-day window.
    assert_eq!(review_due(&projects, Some(10)).len(), 1);
}

// ── apply_project_filters_to ─────────────────────────────────────────

#[test]
fn project_filters_to_narrows_a_prefiltered_list() {
    let mut d = data();
    d.areas = vec![area("a1", "Work")];
    let projects = vec![
        project("p1", "Backend", Some("a1")),
        project("p2", "Frontend", Some("a1")),
    ];
    let mut f = empty_filter();
    f.filter = Some("back".into());
    let out = apply_project_filters_to(projects, &d, &f);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].id, "p1");
}
