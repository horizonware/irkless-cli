use super::*;

fn plan(id: &str, sort: i64, active: bool) -> Plan {
    Plan {
        id: id.to_string(),
        name: id.to_string(),
        sort_order: sort,
        is_active: active,
        ..Plan::default()
    }
}

fn task(id: &str, rank: &str) -> Task {
    Task {
        id: id.to_string(),
        title: id.to_string(),
        order: Some(rank.to_string()),
        ..Task::default()
    }
}

fn in_area(mut t: Task, area: &str) -> Task {
    t.area_id = Some(area.to_string());
    t
}

fn in_project(mut t: Task, project: &str) -> Task {
    t.project_id = Some(project.to_string());
    t
}

fn project(id: &str, rank: &str, area: Option<&str>) -> Project {
    Project {
        id: id.to_string(),
        name: id.to_string(),
        order: Some(rank.to_string()),
        area_id: area.map(str::to_string),
        ..Project::default()
    }
}

fn area(id: &str, rank: &str) -> Area {
    Area {
        id: id.to_string(),
        name: id.to_string(),
        order: Some(rank.to_string()),
        ..Area::default()
    }
}

fn refs(tasks: &[Task]) -> Vec<&Task> {
    tasks.iter().collect()
}

const TODAY: &str = "2026-09-22";

#[test]
fn glyphs_map_web_names_and_fall_back_to_sun() {
    assert_eq!(glyph_for(Some("coffee")), "♨");
    assert_eq!(glyph_for(Some("Plane")), "✈");
    assert_eq!(glyph_for(Some("rocket")), "☀");
    assert_eq!(glyph_for(None), "☀");
    assert_eq!(cycle_glyph("sun", 1), "moon");
    assert_eq!(cycle_glyph("sun", -1), "book");
    assert_eq!(cycle_glyph("book", 1), "sun");
    assert_eq!(cycle_glyph("rocket", 1), "moon");
}

#[test]
fn every_glyph_is_one_terminal_cell() {
    use unicode_width::UnicodeWidthStr;
    for (name, glyph) in PLAN_GLYPHS {
        assert_eq!(glyph.chars().count(), 1, "{name}");
        assert_eq!(glyph.width(), 1, "{name} renders double-width");
    }
}

#[test]
fn active_plan_is_the_flagged_one() {
    let plans = vec![plan("a", 0, false), plan("b", 1, true)];
    assert_eq!(active_plan(&plans).map(|p| p.id.as_str()), Some("b"));
    assert!(active_plan(&[plan("a", 0, false)]).is_none());
    let mut dead = plan("c", 0, true);
    dead.deleted_at = Some("2026-09-20T00:00:00Z".into());
    assert!(active_plan(&[dead]).is_none());
}

#[test]
fn selecting_a_plan_flags_it_and_clears_the_previous_one() {
    let plans = vec![plan("a", 0, true), plan("b", 1, false)];
    let changes = select(&plans, Some("b"));
    let flags: Vec<(&str, bool)> = changes
        .updated_plans
        .iter()
        .map(|p| (p.id.as_str(), p.is_active))
        .collect();
    assert_eq!(flags, vec![("a", false), ("b", true)]);
    assert!(changes.added_plans.is_empty());
}

#[test]
fn selecting_today_clears_the_active_plan() {
    let plans = vec![plan("a", 0, true), plan("b", 1, false)];
    let changes = select(&plans, None);
    assert_eq!(changes.updated_plans.len(), 1);
    assert!(!changes.updated_plans[0].is_active);
}

#[test]
fn selecting_the_current_entry_or_an_unknown_plan_writes_nothing() {
    let plans = vec![plan("a", 0, true)];
    assert!(select(&plans, Some("a")).is_empty());
    assert!(select(&plans, Some("zzz")).is_empty());
    assert!(select(&[plan("a", 0, false)], None).is_empty());
}

#[test]
fn create_is_active_sorted_last_and_clears_the_previous_active() {
    let plans = vec![plan("a", 0, true), plan("b", 4, false)];
    let changes = create(&plans, "n".into(), "  Weekend ", "coffee", true, "now");
    let new = &changes.added_plans[0];
    assert_eq!(new.name, "Weekend");
    assert_eq!(new.sort_order, 5);
    assert!(new.is_active);
    assert_eq!(new.glyph.as_deref(), Some("coffee"));
    assert!(include_due(new));
    assert!(new.task_ids.is_empty() && new.project_ids.is_empty());
    assert_eq!(changes.updated_plans.len(), 1);
    assert_eq!(changes.updated_plans[0].id, "a");
    assert!(!changes.updated_plans[0].is_active);
    assert_eq!(
        create(&[], "n".into(), "X", "sun", false, "now").added_plans[0].sort_order,
        0
    );
}

#[test]
fn membership_edits_are_idempotent() {
    let p = plan("a", 0, true);
    let added = add_task(&p, "t1").unwrap();
    assert_eq!(added.task_ids, vec!["t1"]);
    assert!(add_task(&added, "t1").is_none());
    assert!(remove_task(&added, "t1").unwrap().task_ids.is_empty());
    assert!(remove_task(&p, "t1").is_none());
    let with_project = add_project(&p, "pr").unwrap();
    assert_eq!(with_project.project_ids, vec!["pr"]);
    assert!(add_project(&with_project, "pr").is_none());
}

#[test]
fn unknown_options_survive_membership_edits() {
    let mut p = plan("a", 0, true);
    p.options = Some(serde_json::json!({"includeDue": true, "later": "x"}));
    let next = add_task(&p, "t1").unwrap();
    assert_eq!(next.options, p.options);
}

#[test]
fn row_source_prefers_stored_membership() {
    let mut p = plan("a", 0, true);
    p.task_ids = vec!["m".into()];
    p.project_ids = vec!["pr".into()];
    assert_eq!(
        row_source(&p, &in_project(task("m", "0|a"), "pr")),
        PlanRowSource::Member
    );
    assert_eq!(
        row_source(&p, &in_project(task("x", "0|a"), "pr")),
        PlanRowSource::MemberProject("pr".into())
    );
    assert_eq!(row_source(&p, &task("d", "0|a")), PlanRowSource::Due);
}

#[test]
fn due_soon_window_is_overdue_today_and_tomorrow() {
    let due = |d: &str| Task {
        due_date: Some(d.to_string()),
        ..task("t", "0|a")
    };
    assert!(is_due_soon(&due("2026-09-01"), TODAY));
    assert!(is_due_soon(&due("2026-09-22"), TODAY));
    assert!(is_due_soon(&due("2026-09-23T00:00:00+00:00"), TODAY));
    assert!(!is_due_soon(&due("2026-09-24"), TODAY));
    let mut done = due("2026-09-01");
    done.is_completed = true;
    assert!(!is_due_soon(&done, TODAY));
    assert!(!is_due_soon(&task("t", "0|a"), TODAY));
}

/// The spec's "Grouped by area" scenario, plus a member project and a
/// member task of a non-member project.
#[test]
fn layout_groups_by_area_like_the_web() {
    let areas = vec![area("work", "0|m"), area("home", "0|c")];
    let projects = vec![
        project("roof", "0|b", Some("home")),
        project("deck", "0|a", Some("work")),
        project("loose", "0|c", None),
    ];
    let tasks = vec![
        task("free", "0|a"),
        in_area(task("w1", "0|b"), "work"),
        in_area(task("h1", "0|c"), "home"),
        in_project(task("r1", "0|e"), "roof"),
        in_project(task("r2", "0|d"), "roof"),
        in_project(task("d1", "0|f"), "deck"),
        in_project(task("d2", "0|g"), "deck"),
        in_project(task("l1", "0|h"), "loose"),
    ];
    let mut p = plan("p", 0, true);
    p.task_ids = ["w1", "h1", "free", "r1", "d1", "l1"]
        .map(String::from)
        .to_vec();
    p.project_ids = vec!["roof".into()];

    let l = layout(&p, &refs(&tasks), &projects, &areas, TODAY);

    assert_eq!(l.arealess.members, vec!["free"]);
    assert_eq!(l.arealess.task_projects.len(), 1);
    assert_eq!(l.arealess.task_projects[0].project_id, "loose");
    let area_ids: Vec<&str> = l.areas.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(area_ids, vec!["home", "work"]);
    let home = &l.areas[0].1;
    assert_eq!(home.members, vec!["h1"]);
    // Member project: every open root task, rank order; r1 once, here.
    assert_eq!(home.projects[0].task_ids, vec!["r2", "r1"]);
    assert!(home.projects[0].is_member);
    let work = &l.areas[1].1;
    assert_eq!(work.members, vec!["w1"]);
    // Non-member project: only its member rows.
    assert_eq!(work.task_projects[0].task_ids, vec!["d1"]);
    assert!(!work.task_projects[0].is_member);
    assert!(l.due.is_empty());
    assert_eq!(
        l.row_ids(),
        vec!["free", "l1", "h1", "r2", "r1", "w1", "d1"]
    );
}

#[test]
fn layout_due_group_holds_only_non_members_when_include_due_is_on() {
    let overdue = |id: &str| Task {
        due_date: Some("2026-09-01".into()),
        ..task(id, "0|b")
    };
    let projects = vec![project("roof", "0|a", None)];
    let tasks = vec![
        overdue("od"),
        overdue("mem"),
        in_project(overdue("inroof"), "roof"),
        task("plain", "0|c"),
    ];
    let mut p = plan("p", 0, true);
    p.task_ids = vec!["mem".into()];
    p.project_ids = vec!["roof".into()];
    assert!(
        layout(&p, &refs(&tasks), &projects, &[], TODAY)
            .due
            .is_empty()
    );

    p.options = Some(serde_json::json!({"includeDue": true}));
    let l = layout(&p, &refs(&tasks), &projects, &[], TODAY);
    assert_eq!(l.due, vec!["od"]);
    assert_eq!(l.arealess.members, vec!["mem"]);
    assert_eq!(l.arealess.projects[0].task_ids, vec!["inroof"]);
}

#[test]
fn layout_hides_trashed_and_logged_members_and_keeps_completed_ones() {
    let mut trashed = task("tr", "0|a");
    trashed.is_trashed = true;
    let mut logged = task("lg", "0|b");
    logged.is_logged = true;
    let mut done = task("dn", "0|c");
    done.is_completed = true;
    let mut p = plan("p", 0, true);
    p.task_ids = ["tr", "lg", "dn"].map(String::from).to_vec();
    let l = layout(&p, &refs(&[trashed, logged, done]), &[], &[], TODAY);
    assert_eq!(l.arealess.members, vec!["dn"]);
    // Still stored members.
    assert_eq!(p.task_ids.len(), 3);
}

#[test]
fn member_project_group_skips_subtasks_and_non_member_completed_rows() {
    let projects = vec![project("roof", "0|a", None)];
    let mut sub = in_project(task("sub", "0|b"), "roof");
    sub.parent_id = Some("r1".into());
    let mut done = in_project(task("done", "0|c"), "roof");
    done.is_completed = true;
    let mut done_member = in_project(task("dm", "0|d"), "roof");
    done_member.is_completed = true;
    let tasks = vec![
        in_project(task("r1", "0|a"), "roof"),
        sub,
        done,
        done_member,
    ];
    let mut p = plan("p", 0, true);
    p.project_ids = vec!["roof".into(), "gone".into()];
    p.task_ids = vec!["dm".into()];
    let l = layout(&p, &refs(&tasks), &projects, &[], TODAY);
    assert_eq!(
        l.arealess.projects.len(),
        1,
        "unknown member project dropped"
    );
    assert_eq!(l.arealess.projects[0].task_ids, vec!["r1", "dm"]);
}

#[test]
fn becoming_due_is_today_or_tomorrow_but_never_overdue() {
    let due = |d: &str| Task {
        due_date: Some(d.into()),
        ..task("t", "0|a")
    };
    // TODAY is the fixture's current date (see due_soon_window_*).
    assert!(is_becoming_due(&due("2026-09-22"), TODAY), "due today");
    assert!(
        is_becoming_due(&due("2026-09-23T00:00:00+00:00"), TODAY),
        "tomorrow"
    );
    assert!(
        !is_becoming_due(&due("2026-09-24"), TODAY),
        "past the window"
    );
    assert!(
        !is_becoming_due(&due("2026-09-21"), TODAY),
        "overdue is red, not amber"
    );
    let done = Task {
        is_completed: true,
        ..due("2026-09-22")
    };
    assert!(!is_becoming_due(&done, TODAY));
    assert!(!is_becoming_due(&task("t", "0|a"), TODAY), "no due date");
}
