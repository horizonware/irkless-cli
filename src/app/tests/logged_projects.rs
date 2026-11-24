//! Logged projects appear only in the Logbook (web parity): every live
//! surface drops them, their tasks leave every live view and count, and the
//! Logbook lists them as selectable rows amongst the tasks they finished with.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{App, DisplayItem, LogbookDateFilter, MoveTarget, SidebarItem, SidebarView};
use crate::models::{Area, Project, Task};

const DONE: &str = "2026-09-20T10:00:00+00:00";

fn area(id: &str) -> Area {
    serde_json::from_value(serde_json::json!({"id": id, "name": id})).unwrap()
}

/// `live`, `finished` (completed, awaiting the sweep) and `logged`, all in
/// area `a1`, plus area-less `loose-logged`.
fn projects() -> Vec<Project> {
    let p = |id: &str, area: Option<&str>, extra: serde_json::Value| -> Project {
        let mut v = serde_json::json!({"id": id, "name": id, "areaId": area});
        for (k, val) in extra.as_object().unwrap() {
            v[k] = val.clone();
        }
        serde_json::from_value(v).unwrap()
    };
    let logged = serde_json::json!({"isCompleted": true, "isLogged": true, "completedAt": DONE});
    vec![
        p("live", Some("a1"), serde_json::json!({})),
        p(
            "finished",
            Some("a1"),
            serde_json::json!({"isCompleted": true, "completedAt": DONE}),
        ),
        p("logged", Some("a1"), logged.clone()),
        p("loose-logged", None, logged),
    ]
}

fn task(id: &str, extra: serde_json::Value) -> Task {
    let mut v = serde_json::json!({"id": id, "title": id});
    for (k, val) in extra.as_object().unwrap() {
        v[k] = val.clone();
    }
    serde_json::from_value(v).unwrap()
}

fn app(tasks: Vec<Task>) -> App {
    App::new(vec![area("a1")], projects(), tasks, vec![], None)
}

fn sidebar_projects(items: &[SidebarItem]) -> Vec<String> {
    items
        .iter()
        .filter_map(|i| match i {
            SidebarItem::Project(id) | SidebarItem::ReviewProject(id) => Some(id.clone()),
            _ => None,
        })
        .collect()
}

/// Row ids of the selected view; logged projects as `project:<id>`.
fn shown(app: &App) -> Vec<String> {
    app.get_grouped_tasks()
        .iter()
        .filter_map(|i| match i {
            DisplayItem::Task(t) => Some(t.id.clone()),
            DisplayItem::LoggedProject(p) => Some(format!("project:{}", p.id)),
            _ => None,
        })
        .collect()
}

fn select(app: &mut App, item: SidebarItem) {
    app.sidebar.items = vec![item];
    app.sidebar.index = 0;
}

#[test]
fn lists_sidebar_drops_logged_projects_but_keeps_finished_ones() {
    let app = App::new(vec![area("a1")], projects(), vec![], vec![], None);
    let mut listed = sidebar_projects(&App::build_lists_sidebar(
        &app.data.areas,
        &app.data.projects,
        false,
        &std::collections::HashSet::new(),
        None,
        None,
    ));
    listed.sort();
    assert_eq!(listed, ["finished", "live"]);
}

#[test]
fn review_sidebar_drops_logged_projects() {
    let mut all = projects();
    for p in &mut all {
        p.is_overdue_for_review = true;
    }
    let listed = sidebar_projects(&App::build_review_sidebar(&all, None));
    assert!(listed.contains(&"live".to_string()));
    assert!(!listed.iter().any(|id| id.contains("logged")), "{listed:?}");
}

#[test]
fn move_picker_offers_no_logged_project() {
    let mut app = app(vec![]);
    app.build_location_items();
    let offered: Vec<&str> = app
        .move_modal
        .items
        .iter()
        .filter_map(|t| match t {
            MoveTarget::Project(id, _, _) => Some(id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(offered, ["live", "finished"]);
}

#[test]
fn search_finds_no_logged_project() {
    let mut app = app(vec![]);
    app.search.query = "logged".to_string();
    app.update_search_results();
    assert!(
        !app.search
            .results
            .iter()
            .any(|r| matches!(r, crate::app::SearchResult::Project(_))),
        "a logged project is Logbook-only"
    );
}

#[test]
fn tasks_under_a_logged_project_leave_live_views_and_counts() {
    // An unfinished row and a header left behind in a logged project.
    let mut app = app(vec![
        task(
            "kept",
            serde_json::json!({"projectId": "live", "isAnytime": true}),
        ),
        task(
            "stray",
            serde_json::json!({"projectId": "logged", "areaId": "a1", "isAnytime": true}),
        ),
        task(
            "stray-header",
            serde_json::json!({"projectId": "logged", "areaId": "a1", "type": "header"}),
        ),
    ]);
    select(&mut app, SidebarItem::Anytime);
    assert_eq!(shown(&app), ["kept"]);
    select(&mut app, SidebarItem::Area("a1".into()));
    assert_eq!(shown(&app), ["kept"]);
    assert_eq!(app.gtd_box_counts(|t| t.is_anytime).0, 1);
    assert_eq!(app.project_counts("logged").0, 0);
}

fn logbook_app() -> App {
    let mut app = app(vec![
        task(
            "older-task",
            serde_json::json!({"isCompleted": true, "isLogged": true,
                "completedAt": "2026-09-19T09:00:00+00:00"}),
        ),
        task(
            "newer-task",
            serde_json::json!({"isCompleted": true, "isLogged": true,
                "completedAt": "2026-09-20T11:00:00+00:00"}),
        ),
        task(
            "early-today",
            serde_json::json!({"isCompleted": true, "isLogged": true,
                "completedAt": "2026-09-20T08:00:00+00:00"}),
        ),
        task(
            "roof-row",
            serde_json::json!({"projectId": "logged", "isCompleted": true, "isLogged": true,
                "completedAt": "2026-09-18T09:00:00+00:00"}),
        ),
    ]);
    app.sidebar.view = SidebarView::Logbook;
    select(
        &mut app,
        SidebarItem::LogbookFilter(LogbookDateFilter::All, "All".to_string(), 0),
    );
    app
}

#[test]
fn logbook_lists_logged_projects_amongst_tasks_newest_first() {
    let app = logbook_app();
    assert_eq!(
        shown(&app),
        [
            "newer-task",
            "project:logged",
            "project:loose-logged",
            "early-today",
            "older-task",
            "roof-row"
        ]
    );
    assert!(
        !app.get_grouped_tasks()
            .iter()
            .any(|i| matches!(i, DisplayItem::LoggedProject(p) if p.id == "finished")),
        "completed but not yet logged stays in its live list"
    );
}

#[test]
fn logbook_sidebar_counts_logged_projects() {
    let app = logbook_app();
    let items =
        App::build_logbook_sidebar(&app.data.tasks, &app.data.projects, &LogbookDateFilter::All);
    let all = items
        .iter()
        .find_map(|i| match i {
            SidebarItem::LogbookFilter(LogbookDateFilter::All, _, n) => Some(*n),
            _ => None,
        })
        .unwrap();
    assert_eq!(all, 6, "4 logged tasks + 2 logged projects");
}

#[test]
fn enter_on_a_logged_project_toggles_its_task_list() {
    let mut app = logbook_app();
    app.selected_column = 1;
    let idx = app
        .get_grouped_tasks()
        .iter()
        .position(|i| matches!(i, DisplayItem::LoggedProject(p) if p.id == "logged"))
        .unwrap();
    assert!(app.get_grouped_tasks()[idx].is_selectable(false));
    app.task_list.state.select(Some(idx));
    let listed = |app: &App| {
        app.get_grouped_tasks()
            .iter()
            .filter(|i| matches!(i, DisplayItem::Hint(h) if h.contains("roof-row")))
            .count()
    };
    assert_eq!(listed(&app), 0, "closed by default");
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.handle_key(enter);
    assert_eq!(listed(&app), 1);
    app.handle_key(enter);
    assert_eq!(listed(&app), 0);
}

/// `gg` / `G` land on project rows too — every selectable row, not only tasks.
#[test]
fn gg_and_g_reach_logged_project_rows() {
    let mut app = logbook_app();
    app.selected_column = 1;
    app.filters.input = "logged".to_string(); // project rows only
    let key = |c: char| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
    let at = |app: &App| {
        let i = app.task_list.state.selected().unwrap();
        match &app.get_grouped_tasks()[i] {
            DisplayItem::LoggedProject(p) => p.id.clone(),
            other => format!("{:?}", std::mem::discriminant(other)),
        }
    };
    app.handle_key(key('G'));
    assert_eq!(at(&app), "loose-logged");
    app.handle_key(key('g'));
    app.handle_key(key('g'));
    assert_eq!(at(&app), "logged");
}

#[test]
fn space_on_a_logged_project_reopens_it() {
    let mut app = logbook_app();
    app.selected_column = 1;
    let idx = app
        .get_grouped_tasks()
        .iter()
        .position(|i| matches!(i, DisplayItem::LoggedProject(p) if p.id == "logged"))
        .unwrap();
    app.task_list.state.select(Some(idx));
    app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
    assert!(matches!(
        app.take_next_mutation(),
        Some(crate::app::PendingMutation::ReopenProject(id)) if id == "logged"
    ));
}
