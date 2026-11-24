use super::*;

/// Spec "Renamed parent": the breadcrumb is the logged-time title.
#[test]
fn logbook_breadcrumb_reads_the_logged_parent_title_only() {
    let logged = Task {
        parent_id: Some("p".to_string()),
        logged_parent_title: Some("Old title".to_string()),
        ..Task::default()
    };
    assert_eq!(
        logbook_breadcrumb(&logged).as_deref(),
        Some("  \u{21B3} Old title")
    );
    let absent = Task {
        parent_id: Some("p".to_string()),
        ..Task::default()
    };
    assert_eq!(logbook_breadcrumb(&absent), None, "never resolved live");
    let root = Task {
        logged_parent_title: Some("stale".to_string()),
        ..Task::default()
    };
    assert_eq!(logbook_breadcrumb(&root), None);
}

// available 60, prefix 4, right 10 => budget 46
const AVAIL: usize = 60;
const PREFIX: usize = 4;
const RIGHT: usize = 10;

#[test]
fn no_reason_gives_the_whole_budget_to_the_title() {
    assert_eq!(split_row_widths(AVAIL, PREFIX, RIGHT, 0), (46, 0));
}

#[test]
fn reason_is_booked_out_of_the_title_budget() {
    assert_eq!(split_row_widths(AVAIL, PREFIX, RIGHT, 14), (32, 14));
}

#[test]
fn reason_kept_whole_right_down_to_the_title_floor() {
    // budget 46, reason 38 -> title exactly at the floor
    assert_eq!(split_row_widths(AVAIL, PREFIX, RIGHT, 38), (8, 38));
}

#[test]
fn reason_shrinks_once_the_title_would_dip_below_the_floor() {
    // budget 46, reason 42 would leave 4 cells of title
    assert_eq!(split_row_widths(AVAIL, PREFIX, RIGHT, 42), (8, 38));
}

#[test]
fn reason_dropped_when_it_can_no_longer_carry_text() {
    // budget 12 -> reason would get 4 cells, under MIN_REASON_WIDTH
    assert_eq!(split_row_widths(26, PREFIX, RIGHT, 20), (12, 0));
}

#[test]
fn overlong_prefix_and_right_side_saturate_to_zero() {
    assert_eq!(split_row_widths(8, PREFIX, RIGHT, 12), (0, 0));
}

#[test]
fn truncate_leaves_short_strings_alone() {
    assert_eq!(truncate_to_width("  · completed", 20), "  · completed");
    assert_eq!(truncate_to_width("  · completed", 13), "  · completed");
}

#[test]
fn truncate_clips_and_marks_elision() {
    let out = truncate_to_width("  · filed to Website Rebuild", 12);
    assert_eq!(UnicodeWidthStr::width(out.as_str()), 12);
    assert!(out.starts_with("  · filed"));
    assert!(out.ends_with('…'));
}

#[test]
fn truncate_never_exceeds_the_budget_on_wide_glyphs() {
    // Double-width CJK: the budget must not be overshot by half a cell.
    let out = truncate_to_width("  · 完了しました", 9);
    assert!(UnicodeWidthStr::width(out.as_str()) <= 9);
    assert!(out.ends_with('…'));
}

#[test]
fn truncate_to_zero_is_empty() {
    assert_eq!(truncate_to_width("  · completed", 0), "");
}

#[test]
fn title_under_budget_is_untouched() {
    assert_eq!(truncate_title("Buy milk", 20), "Buy milk");
    assert_eq!(truncate_title("Buy milk", 8), "Buy milk");
}

#[test]
fn title_over_budget_gains_an_ellipsis() {
    // Budget is a *byte* length here, deliberately — see the module doc.
    assert_eq!(truncate_title("Buy milk today", 8), "Buy mil…");
}

#[test]
fn title_trailing_space_keeps_the_space_after_the_ellipsis() {
    // take(4) lands on "Buy " — the space moves to after the ellipsis so
    // the following span still gets its separator.
    assert_eq!(truncate_title("Buy milk", 5), "Buy… ");
}

#[test]
fn title_budget_of_one_or_zero_is_left_alone() {
    // max_width <= 1 has never truncated — an ellipsis alone reads as noise.
    assert_eq!(truncate_title("Buy milk", 1), "Buy milk");
    assert_eq!(truncate_title("Buy milk", 0), "Buy milk");
}

/// Spec "Grouped tag view has no project headings": the row names A › P.
#[test]
fn area_project_context_names_both_or_either() {
    let area: crate::models::Area =
        serde_json::from_value(serde_json::json!({"id": "a1", "name": "Home"})).unwrap();
    let project: crate::models::Project =
        serde_json::from_value(serde_json::json!({"id": "p1", "name": "Roof", "areaId": "a1"}))
            .unwrap();
    let app = App::new(vec![area], vec![project], vec![], vec![], None);
    let t = |p: Option<&str>, a: Option<&str>| Task {
        project_id: p.map(str::to_string),
        area_id: a.map(str::to_string),
        ..Task::default()
    };
    assert_eq!(
        app.area_project_context(&t(Some("p1"), None)).as_deref(),
        Some("  · Home › Roof")
    );
    assert_eq!(
        app.area_project_context(&t(None, Some("a1"))).as_deref(),
        Some("  · Home")
    );
    assert_eq!(app.area_project_context(&t(None, None)), None);
}
