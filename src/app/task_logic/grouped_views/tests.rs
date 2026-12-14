use super::super::test_support::*;
use crate::app::{App, DisplayItem, SidebarItem, TaskFilter};

// ── view behaviour: logged/completed visibility ──────────────────────

#[test]
fn area_view_hides_logged_completed_but_keeps_unlogged_completed() {
    let area = test_area("a1", "Admin");
    let mut app = App::new(
        vec![area],
        vec![],
        vec![
            test_task("active", serde_json::json!({"areaId": "a1"})),
            test_task(
                "completed",
                serde_json::json!({"areaId": "a1", "isCompleted": true}),
            ),
            test_task(
                "logged",
                serde_json::json!({"areaId": "a1", "isCompleted": true, "isLogged": true}),
            ),
        ],
        vec![],
        None,
    );
    app.sidebar.items = vec![SidebarItem::Area("a1".into())];
    app.sidebar.index = 0;

    let ids = displayed_task_ids(&app.get_grouped_tasks());
    assert_eq!(ids, vec!["active", "completed"]);
}

#[test]
fn gtd_box_view_hides_logged_completed_but_keeps_unlogged_completed() {
    let mut app = app_with_tasks(vec![
        test_task("active", serde_json::json!({"isWaitingFor": true})),
        test_task(
            "completed",
            serde_json::json!({"isWaitingFor": true, "isCompleted": true}),
        ),
        test_task(
            "logged",
            serde_json::json!({"isWaitingFor": true, "isCompleted": true, "isLogged": true}),
        ),
    ]);
    app.sidebar.items = vec![SidebarItem::WaitingFor];
    app.sidebar.index = 0;

    let ids = displayed_task_ids(&app.get_grouped_tasks());
    assert_eq!(ids, vec!["active", "completed"]);
}

#[test]
fn project_view_only_shows_logged_tasks_when_history_is_enabled() {
    let project = test_project("p1", "Project", None);
    let mut app = App::new(
        vec![],
        vec![project],
        vec![
            test_task("active", serde_json::json!({"projectId": "p1"})),
            test_task(
                "logged",
                serde_json::json!({"projectId": "p1", "isCompleted": true, "isLogged": true}),
            ),
        ],
        vec![],
        None,
    );
    app.sidebar.items = vec![SidebarItem::Project("p1".into())];
    app.sidebar.index = 0;

    assert_eq!(displayed_task_ids(&app.get_grouped_tasks()), vec!["active"]);

    app.filters.show_logged_in_project = true;
    assert_eq!(
        displayed_task_ids(&app.get_grouped_tasks()),
        vec!["active", "logged"]
    );
}

// ── subtask-context: faded context parents (tag view) ────────────────

#[test]
fn tag_view_injects_faded_context_parent_for_matched_subtask() {
    // A subtask matching the tag whose parent doesn't match was invisible
    // before subtask-context: now the parent joins as a faded context row.
    let app = app_in_tag_view(vec![
        test_task("parent", serde_json::json!({"order": "0|aa"})),
        test_task(
            "child",
            serde_json::json!({"parentId": "parent", "tags": tg(), "order": "0|bb"}),
        ),
    ]);
    assert_eq!(
        displayed_context_flags(&app.get_grouped_tasks()),
        vec![("parent".to_string(), true), ("child".to_string(), false)]
    );
}

#[test]
fn tag_view_context_parent_brings_only_matching_children() {
    let app = app_in_tag_view(vec![
        test_task("parent", serde_json::json!({"order": "0|aa"})),
        test_task(
            "child-hit",
            serde_json::json!({"parentId": "parent", "tags": tg(), "order": "0|bb"}),
        ),
        test_task(
            "child-miss",
            serde_json::json!({"parentId": "parent", "order": "0|cc"}),
        ),
    ]);
    assert_eq!(
        displayed_task_ids(&app.get_grouped_tasks()),
        vec!["parent", "child-hit"]
    );
}

#[test]
fn tag_view_matched_parent_still_brings_all_children() {
    // Unchanged D3 behaviour: a parent matching the view on its own
    // merits carries its full child set and is not a context row.
    let app = app_in_tag_view(vec![
        test_task("parent", serde_json::json!({"tags": tg(), "order": "0|aa"})),
        test_task(
            "child-tagged",
            serde_json::json!({"parentId": "parent", "tags": tg(), "order": "0|bb"}),
        ),
        test_task(
            "child-plain",
            serde_json::json!({"parentId": "parent", "order": "0|cc"}),
        ),
    ]);
    assert_eq!(
        displayed_context_flags(&app.get_grouped_tasks()),
        vec![
            ("parent".to_string(), false),
            ("child-tagged".to_string(), false),
            ("child-plain".to_string(), false),
        ]
    );
}

#[test]
fn tag_view_context_parent_respects_status_filter_on_child() {
    let mut app = app_in_tag_view(vec![
        test_task("parent", serde_json::json!({"order": "0|aa"})),
        test_task(
            "child",
            serde_json::json!({
                "parentId": "parent", "tags": tg(),
                "isCompleted": true, "order": "0|bb"
            }),
        ),
    ]);
    app.filters.status = TaskFilter::Available;
    assert!(displayed_task_ids(&app.get_grouped_tasks()).is_empty());
}

#[test]
fn tag_view_dangling_parent_leaves_a_standalone_row() {
    // `cli-subtasks` *Unresolvable parent*: shown, not hidden.
    let app = app_in_tag_view(vec![test_task(
        "child",
        serde_json::json!({"parentId": "ghost", "tags": tg(), "order": "0|aa"}),
    )]);
    assert_eq!(
        displayed_context_flags(&app.get_grouped_tasks()),
        vec![("child".to_string(), false)]
    );
}

#[test]
fn tag_view_context_parent_positioned_by_parents_own_project() {
    let mut app = App::new(
        vec![],
        vec![test_project("p1", "Work", None)],
        vec![
            test_task(
                "parent",
                serde_json::json!({"projectId": "p1", "order": "0|aa"}),
            ),
            test_task(
                "child",
                serde_json::json!({"parentId": "parent", "tags": tg(), "order": "0|bb"}),
            ),
        ],
        vec![],
        None,
    );
    app.sidebar.items = vec![SidebarItem::Tag("tg".to_string())];
    app.sidebar.index = 0;
    let items = app.get_grouped_tasks();
    let header_idx = items
        .iter()
        .position(|i| matches!(i, DisplayItem::ProjectHeader(n) if n == "Work"))
        .expect("context parent should sit under its own project header");
    let parent_idx = items
        .iter()
        .position(|i| matches!(i, DisplayItem::Task(t) if t.id == "parent"))
        .expect("parent row present");
    assert!(header_idx < parent_idx);
}

// ── subtask-context: stage B (GTD/area/project views, type-to-filter) ─

#[test]
fn anytime_view_injects_context_parent_for_matched_subtask() {
    let mut app = app_with_tasks(vec![
        test_task("parent", serde_json::json!({"order": "0|aa"})),
        test_task(
            "child",
            serde_json::json!({"parentId": "parent", "isAnytime": true, "order": "0|bb"}),
        ),
    ]);
    app.sidebar.items = vec![SidebarItem::Anytime];
    app.sidebar.index = 0;
    assert_eq!(
        displayed_context_flags(&app.get_grouped_tasks()),
        vec![("parent".to_string(), true), ("child".to_string(), false)]
    );
}

#[test]
fn inbox_view_injects_context_parent_for_matched_subtask() {
    let mut app = app_with_tasks(vec![
        test_task(
            "parent",
            serde_json::json!({"isAnytime": true, "order": "0|aa"}),
        ),
        test_task(
            "child",
            serde_json::json!({"parentId": "parent", "isInInbox": true, "order": "0|bb"}),
        ),
    ]);
    app.sidebar.items = vec![SidebarItem::Inbox];
    app.sidebar.index = 0;
    assert_eq!(
        displayed_context_flags(&app.get_grouped_tasks()),
        vec![("parent".to_string(), true), ("child".to_string(), false)]
    );
}

#[test]
fn project_view_type_to_filter_injects_context_parent() {
    // Parent fails the title filter; its subtask matches — the parent
    // stays visible as a faded context row instead of both vanishing.
    let mut app = App::new(
        vec![],
        vec![test_project("p1", "Work", None)],
        vec![
            test_task(
                "parent",
                serde_json::json!({"title": "Quarterly report", "projectId": "p1", "order": "0|aa"}),
            ),
            test_task(
                "child",
                serde_json::json!({
                    "title": "Email finance team", "parentId": "parent",
                    "projectId": "p1", "order": "0|bb"
                }),
            ),
        ],
        vec![],
        None,
    );
    app.sidebar.items = vec![SidebarItem::Project("p1".to_string())];
    app.sidebar.index = 0;
    app.filters.input = "email".to_string();
    assert_eq!(
        displayed_context_flags(&app.get_grouped_tasks()),
        vec![("parent".to_string(), true), ("child".to_string(), false)]
    );
}

#[test]
fn area_view_reads_a_subtasks_container_from_its_parent() {
    // A stale child area never pulls the child into that area's view
    // (`cli-subtasks` *Container Views Never Admit A Subtask On Status
    // Alone*): containers are the parent's.
    let mut app = App::new(
        vec![test_area("a1", "Home")],
        vec![],
        vec![
            test_task("parent", serde_json::json!({"order": "0|aa"})),
            test_task(
                "child",
                serde_json::json!({"parentId": "parent", "areaId": "a1", "order": "0|bb"}),
            ),
        ],
        vec![],
        None,
    );
    app.sidebar.items = vec![SidebarItem::Area("a1".to_string())];
    app.sidebar.index = 0;
    assert!(displayed_task_ids(&app.get_grouped_tasks()).is_empty());
}

#[test]
fn area_view_frames_a_filter_matched_child_with_its_parent() {
    let mut app = App::new(
        vec![test_area("a1", "Home")],
        vec![],
        vec![
            test_task(
                "parent",
                serde_json::json!({"areaId": "a1", "order": "0|aa"}),
            ),
            test_task(
                "child",
                serde_json::json!({"parentId": "parent", "areaId": "a1", "title": "email bob", "order": "0|bb"}),
            ),
        ],
        vec![],
        None,
    );
    app.sidebar.items = vec![SidebarItem::Area("a1".to_string())];
    app.sidebar.index = 0;
    app.filters.input = "email".to_string();
    assert_eq!(
        displayed_context_flags(&app.get_grouped_tasks()),
        vec![("parent".to_string(), true), ("child".to_string(), false)]
    );
}

#[test]
fn gtd_view_matched_parent_not_duplicated_by_context_pass() {
    // Parent and child both match the view — normal path only.
    let mut app = app_with_tasks(vec![
        test_task(
            "parent",
            serde_json::json!({"isAnytime": true, "order": "0|aa"}),
        ),
        test_task(
            "child",
            serde_json::json!({"parentId": "parent", "isAnytime": true, "order": "0|bb"}),
        ),
    ]);
    app.sidebar.items = vec![SidebarItem::Anytime];
    app.sidebar.index = 0;
    assert_eq!(
        displayed_context_flags(&app.get_grouped_tasks()),
        vec![("parent".to_string(), false), ("child".to_string(), false)]
    );
}

// ── Inbox: the "Left Inbox" departure section ────────────────────────

/// Inbox view holding `stays` plus `left`, where `left` has already been
/// observed leaving the Inbox.
fn app_after_inbox_departure(stays: serde_json::Value, left: serde_json::Value) -> App {
    let mut app = App::new(
        vec![],
        vec![test_project("p1", "Home renovation", None)],
        vec![
            test_task(
                "stays",
                serde_json::json!({"isInInbox": true, "order": "0|aa"}),
            ),
            test_task(
                "left",
                serde_json::json!({"isInInbox": true, "order": "0|bb"}),
            ),
        ],
        vec![],
        None,
    );
    app.sidebar.items = vec![SidebarItem::Inbox];
    app.sidebar.index = 0;
    app.seed_inbox_watch();
    app.replace_tasks(vec![test_task("stays", stays), test_task("left", left)]);
    app
}

fn filed_to_project() -> App {
    app_after_inbox_departure(
        serde_json::json!({"isInInbox": true, "order": "0|aa"}),
        serde_json::json!({"projectId": "p1", "order": "0|bb"}),
    )
}

#[test]
fn inbox_lists_departed_tasks_below_the_live_rows() {
    let app = filed_to_project();
    let items = app.get_grouped_tasks();
    assert_eq!(displayed_task_ids(&items), vec!["stays", "left"]);
    assert!(
        items
            .iter()
            .any(|i| matches!(i, DisplayItem::DateHeader(h) if h == "Left Inbox (1)")),
        "expected a Left Inbox header, got {items:?}",
        items = items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::DateHeader(h) => Some(h.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    );
}

#[test]
fn hiding_the_section_replaces_it_with_a_hint() {
    let mut app = filed_to_project();
    app.inbox_watch.show = false;
    let items = app.get_grouped_tasks();
    assert_eq!(displayed_task_ids(&items), vec!["stays"]);
    assert!(items.iter().any(|i| {
        matches!(i, DisplayItem::Hint(h) if h == "1 task left the Inbox (S to view, X to clear)")
    }));
}

#[test]
fn an_empty_record_adds_no_section() {
    let mut app = app_with_tasks(vec![test_task(
        "stays",
        serde_json::json!({"isInInbox": true}),
    )]);
    app.sidebar.items = vec![SidebarItem::Inbox];
    app.sidebar.index = 0;
    let items = app.get_grouped_tasks();
    assert_eq!(displayed_task_ids(&items), vec!["stays"]);
    assert!(!items.iter().any(|i| matches!(i, DisplayItem::Spacer)));
}

#[test]
fn a_completed_task_is_listed_live_and_not_as_left_until_swept() {
    // IR-22: kept until swept, even once a pull clears the derived
    // isInInbox; Left Inbox waits for the sweep.
    let mut app = app_after_inbox_departure(
        serde_json::json!({"isInInbox": true, "order": "0|aa"}),
        serde_json::json!({"isInInbox": false, "isCompleted": true, "order": "0|bb"}),
    );
    app.filters.status = TaskFilter::All;
    let items = app.get_grouped_tasks();
    assert_eq!(displayed_task_ids(&items), vec!["stays", "left"]);
    assert!(items.iter().all(|i| match i {
        DisplayItem::Task(t) => !t.is_inbox_departure,
        _ => true,
    }));
    assert!(section_lines(&items).is_empty());
}

#[test]
fn a_moved_task_still_in_the_live_list_is_not_listed_twice() {
    // TaskFilter::All keeps a deferred inbox task in the main list.
    let mut app = app_after_inbox_departure(
        serde_json::json!({"isInInbox": true, "order": "0|aa"}),
        serde_json::json!({"isInInbox": true, "startDate": "2099-01-01", "order": "0|bb"}),
    );
    app.filters.status = TaskFilter::All;
    let items = app.get_grouped_tasks();
    assert_eq!(displayed_task_ids(&items), vec!["stays", "left"]);
    assert!(
        !items
            .iter()
            .any(|i| matches!(i, DisplayItem::DateHeader(_)))
    );
}

fn section_lines(items: &[DisplayItem]) -> Vec<String> {
    items
        .iter()
        .filter_map(|i| match i {
            DisplayItem::DateHeader(h) | DisplayItem::Hint(h) => Some(h.clone()),
            DisplayItem::Task(t) if t.is_inbox_departure => Some(t.id.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn departures_are_grouped_completed_moved_deleted() {
    let inbox = |id: &str, order: &str| {
        test_task(id, serde_json::json!({"isInInbox": true, "order": order}))
    };
    let mut app = App::new(
        vec![],
        vec![],
        vec![
            inbox("c1", "0|a"),
            inbox("c2", "0|b"),
            inbox("m", "0|c"),
            inbox("d", "0|d"),
        ],
        vec![],
        None,
    );
    app.sidebar.items = vec![SidebarItem::Inbox];
    app.sidebar.index = 0;
    app.filters.status = TaskFilter::Available;
    app.seed_inbox_watch();
    let done = |id: &str, order: &str| {
        test_task(id, serde_json::json!({"isCompleted": true, "order": order}))
    };
    // Completed rows are listed once swept (IR-22).
    let swept = |id: &str, order: &str| {
        test_task(
            id,
            serde_json::json!({"isCompleted": true, "isLogged": true, "order": order}),
        )
    };
    // c1 first, then c2: newest first within the group.
    app.replace_tasks(vec![
        done("c1", "0|a"),
        inbox("c2", "0|b"),
        inbox("m", "0|c"),
        inbox("d", "0|d"),
    ]);
    app.replace_tasks(vec![
        swept("c1", "0|a"),
        swept("c2", "0|b"),
        test_task("m", serde_json::json!({"isInToday": true, "order": "0|c"})),
        test_task(
            "d",
            serde_json::json!({"isInInbox": true, "isTrashed": true, "order": "0|d"}),
        ),
    ]);
    assert_eq!(
        section_lines(&app.get_grouped_tasks()),
        vec![
            "Left Inbox (4)",
            "Completed (2)",
            "c2",
            "c1",
            "Moved (1)",
            "m",
            "Deleted (1)",
            "d",
        ]
    );
    assert_eq!(app.inbox_watch.reason_for("d"), Some("moved to Trash"));
}

#[test]
fn undoing_the_sweep_hides_the_entry_again_but_keeps_it() {
    let mut app = app_after_inbox_departure(
        serde_json::json!({"isInInbox": true, "order": "0|aa"}),
        serde_json::json!({"isCompleted": true, "isLogged": true, "order": "0|bb"}),
    );
    assert!(section_lines(&app.get_grouped_tasks()).contains(&"left".to_string()));

    // Undoing the sweep un-logs it: back in the Inbox, not yet left.
    app.replace_tasks(vec![
        test_task(
            "stays",
            serde_json::json!({"isInInbox": true, "order": "0|aa"}),
        ),
        test_task(
            "left",
            serde_json::json!({"isCompleted": true, "order": "0|bb"}),
        ),
    ]);
    assert!(section_lines(&app.get_grouped_tasks()).is_empty());
    assert_eq!(app.inbox_watch.departed.len(), 1, "kept for the next sweep");
}

#[test]
fn the_section_is_inbox_only() {
    let mut app = filed_to_project();
    app.sidebar.items = vec![SidebarItem::Project("p1".to_string())];
    app.sidebar.index = 0;
    let items = app.get_grouped_tasks();
    assert_eq!(displayed_task_ids(&items), vec!["left"]);
    assert!(
        !items
            .iter()
            .any(|i| matches!(i, DisplayItem::DateHeader(_)))
    );
}

// ── IR-22: a completed Inbox task stays until swept ─────────────────

/// `left` completed and pulled back: the server derives `isInInbox = false`
/// for a completed task.
fn completed_after_pull(extra: serde_json::Value) -> App {
    let mut left = serde_json::json!({"isCompleted": true, "order": "0|bb"});
    for (k, v) in extra.as_object().unwrap() {
        left[k] = v.clone();
    }
    app_after_inbox_departure(
        serde_json::json!({"isInInbox": true, "order": "0|aa"}),
        left,
    )
}

fn has_left_inbox_section(items: &[DisplayItem]) -> bool {
    items
        .iter()
        .any(|i| matches!(i, DisplayItem::DateHeader(h) if h.starts_with("Left Inbox")))
}

#[test]
fn a_completed_task_stays_in_the_inbox_after_the_pull_clears_its_flag() {
    let mut app = completed_after_pull(serde_json::json!({}));
    app.filters.status = TaskFilter::All;
    let items = app.get_grouped_tasks();
    assert_eq!(displayed_task_ids(&items), vec!["stays", "left"]);
    assert!(!has_left_inbox_section(&items), "not left until swept");
}

#[test]
fn an_unswept_completed_task_is_not_listed_as_left() {
    // Available hides completed rows in every view; it has still not left.
    let mut app = completed_after_pull(serde_json::json!({}));
    app.filters.status = TaskFilter::Available;
    let items = app.get_grouped_tasks();
    assert_eq!(displayed_task_ids(&items), vec!["stays"]);
    assert!(!has_left_inbox_section(&items));
    assert!(
        app.inbox_watch.reason_for("left").is_some(),
        "the departure is kept for when it is swept"
    );
}

#[test]
fn a_swept_task_is_listed_as_left() {
    let mut app = completed_after_pull(serde_json::json!({}));
    let mut tasks = app.data.tasks.clone();
    for t in &mut tasks {
        if t.id == "left" {
            t.is_logged = true;
        }
    }
    app.replace_tasks(tasks);
    for filter in [TaskFilter::Available, TaskFilter::All] {
        let name = format!("{filter:?}");
        app.filters.status = filter;
        let items = app.get_grouped_tasks();
        assert_eq!(displayed_task_ids(&items), vec!["stays", "left"], "{name}");
        assert!(has_left_inbox_section(&items), "{name}");
    }
    assert_eq!(
        app.inbox_watch.reason_for("left"),
        Some("Completed & Logged")
    );
}

#[test]
fn a_completed_task_filed_elsewhere_is_listed_as_left_at_once() {
    let mut app = completed_after_pull(serde_json::json!({"projectId": "p1"}));
    app.filters.status = TaskFilter::Available;
    let items = app.get_grouped_tasks();
    assert_eq!(displayed_task_ids(&items), vec!["stays", "left"]);
    assert!(has_left_inbox_section(&items));
}

#[test]
fn the_inbox_count_takes_unplaced_open_tasks_only() {
    let app = completed_after_pull(serde_json::json!({}));
    let (open, _) = app.inbox_counts();
    assert_eq!(open, 1);
}

// ── Today: completed rows stay until swept (IR-33) ───────────────────

#[test]
fn today_keeps_completed_rows_until_swept_and_counts_open_only() {
    let today = chrono::Local::now().date_naive();
    let today_s = today.format("%Y-%m-%d").to_string();
    let now = chrono::Local::now().to_rfc3339();
    let mut app = app_with_tasks(vec![
        test_task("open-arrival", serde_json::json!({"startDate": today_s})),
        test_task(
            "done-flag",
            serde_json::json!({"isInToday": true, "isCompleted": true, "completedAt": now}),
        ),
        test_task(
            "done-arrival",
            serde_json::json!({"startDate": today_s, "isCompleted": true, "completedAt": now}),
        ),
        test_task(
            "done-due",
            serde_json::json!({"dueDate": today_s, "isCompleted": true, "completedAt": now}),
        ),
        test_task(
            "swept",
            serde_json::json!({
                "isInToday": true, "isCompleted": true, "isLogged": true, "completedAt": now
            }),
        ),
    ]);
    app.sidebar.items = vec![SidebarItem::Today];
    app.sidebar.index = 0;
    app.filters.status = TaskFilter::All;

    let mut ids = displayed_task_ids(&app.get_grouped_tasks());
    ids.sort();
    assert_eq!(
        ids,
        vec!["done-arrival", "done-due", "done-flag", "open-arrival"]
    );
    // The badge counts the view's open rows: the arrival, never the
    // completed ones awaiting the sweep.
    assert_eq!(app.today_counts(), (1, 0));
}

// ── Today's Arrived section (`update-today-arrivals` D5) ─────────────

/// Today with a 2001 cutoff: 2001 start dates have always arrived.
fn today_app(since: Option<&str>) -> App {
    let mut app = app_with_tasks(vec![
        test_task(
            "flag",
            serde_json::json!({"isInToday": true, "order": "0|a"}),
        ),
        test_task(
            "late",
            serde_json::json!({"startDate": "2001-03-01", "isAnytime": true, "order": "0|c"}),
        ),
        // Arrived AND overdue: Arrived wins.
        test_task(
            "early",
            serde_json::json!({
                "startDate": "2001-02-01", "dueDate": "2001-02-02",
                "isInSomedayMaybe": true, "order": "0|b",
            }),
        ),
        // Arrived but Today status: the main area.
        test_task(
            "kept",
            serde_json::json!({"startDate": "2001-03-01", "isInToday": true, "order": "0|d"}),
        ),
        // Completed after arriving: listed until swept, not counted.
        test_task(
            "done",
            serde_json::json!({
                "startDate": "2001-03-01", "isCompleted": true,
                "completedAt": "2001-03-02T12:00:00Z", "order": "0|e",
            }),
        ),
        // Before the cutoff: never arrived.
        test_task(
            "before",
            serde_json::json!({"startDate": "2000-12-01", "isAnytime": true, "order": "0|f"}),
        ),
    ]);
    app.sync.arrivals_since = crate::core::gtd::parse_arrivals_since(since);
    app.sidebar.items = vec![SidebarItem::Today];
    app.sidebar.index = 0;
    app
}

fn today_lines(app: &App) -> Vec<String> {
    app.get_grouped_tasks()
        .iter()
        .map(|item| match item {
            DisplayItem::DateHeader(h) => h.clone(),
            DisplayItem::Task(t) => t.id.clone(),
            DisplayItem::Spacer => String::new(),
            other => format!("{other:?}"),
        })
        .collect()
}

#[test]
fn today_lists_arrived_tasks_first_under_a_counted_header() {
    let app = today_app(Some("2001-01-01"));
    let header = format!("{} Arrived (2)", crate::app::display::glyphs::GLYPH_ARRIVED);
    assert_eq!(
        today_lines(&app),
        vec![&header, "early", "late", "done", "", "flag", "kept"]
    );
}

#[test]
fn today_without_a_cutoff_has_no_arrived_section() {
    // Unknown cutoff: the exact-day rule — no 2001 start date arrives; the
    // overdue one is still a due-soon row.
    let app = today_app(None);
    assert_eq!(today_lines(&app), vec!["flag", "early", "kept"]);
}

#[test]
fn today_count_includes_open_arrivals_only() {
    assert_eq!(today_app(Some("2001-01-01")).today_counts().0, 4);
    assert_eq!(today_app(None).today_counts().0, 3);
}

#[test]
fn an_arrived_task_is_still_listed_in_its_own_list() {
    let mut app = today_app(Some("2001-01-01"));
    app.sidebar.items = vec![SidebarItem::Anytime];
    assert_eq!(
        displayed_task_ids(&app.get_grouped_tasks()),
        vec!["late", "before"]
    );
}

#[test]
fn a_focus_area_without_arrivals_shows_no_arrived_header() {
    let mut app = today_app(Some("2001-01-01"));
    app.data.areas = vec![test_area("a1", "Home")];
    let mut tasks = app.data.tasks.clone();
    tasks.push(test_task(
        "home",
        serde_json::json!({"areaId": "a1", "isInToday": true, "order": "0|g"}),
    ));
    app.replace_tasks(tasks);
    app.focus.area_id = Some("a1".into());
    let lines = today_lines(&app);
    assert!(lines.iter().all(|l| !l.contains("Arrived")), "{lines:?}");
    assert!(lines.contains(&"home".to_string()), "{lines:?}");
}
