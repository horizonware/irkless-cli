//! Someday projects (openspec `add-cli-project-someday`): the Someday view's
//! Projects group, the Available filter hiding their tasks, Enter opening a
//! project, and the sidebar dimming.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{App, DisplayItem, SidebarItem, TaskFilter};
use crate::models::{Project, Task};

fn project(id: &str, extra: serde_json::Value) -> Project {
    let mut v = serde_json::json!({"id": id, "name": id, "areaId": null});
    for (k, val) in extra.as_object().unwrap() {
        v[k] = val.clone();
    }
    serde_json::from_value(v).unwrap()
}

fn task(id: &str, extra: serde_json::Value) -> Task {
    let mut v = serde_json::json!({"id": id, "title": id});
    for (k, val) in extra.as_object().unwrap() {
        v[k] = val.clone();
    }
    serde_json::from_value(v).unwrap()
}

/// Someday project `welsh` (open task `grammar`), live `plain`, Someday task
/// `ulysses`; also a Someday project that is completed (not listed).
fn app() -> App {
    let someday = serde_json::json!({"isSomedayMaybe": true, "order": "0|h"});
    App::new(
        vec![],
        vec![
            project("welsh", someday),
            project("plain", serde_json::json!({"order": "0|i"})),
            project(
                "done",
                serde_json::json!({"isSomedayMaybe": true, "isCompleted": true}),
            ),
        ],
        vec![
            task(
                "grammar",
                serde_json::json!({"projectId": "welsh", "isAnytime": true}),
            ),
            task("ulysses", serde_json::json!({"isInSomedayMaybe": true})),
        ],
        vec![],
        None,
    )
}

fn select(app: &mut App, item: SidebarItem) {
    app.sidebar.items = vec![item];
    app.sidebar.index = 0;
}

fn shape(app: &App) -> Vec<String> {
    app.get_grouped_tasks()
        .iter()
        .map(|i| match i {
            DisplayItem::Task(t) => t.id.clone(),
            DisplayItem::SomedayProject(p) => format!("project:{}", p.id),
            DisplayItem::DateHeader(h) => format!("# {h}"),
            DisplayItem::Spacer => "-".to_string(),
            _ => "?".to_string(),
        })
        .collect()
}

#[test]
fn someday_view_lists_projects_above_tasks() {
    let mut app = app();
    select(&mut app, SidebarItem::SomedayMaybe);
    assert_eq!(
        shape(&app),
        ["# Projects", "project:welsh", "-", "ulysses"],
        "open Someday projects only"
    );
}

#[test]
fn someday_view_without_projects_has_no_group() {
    let mut app = app();
    app.data.projects[0].is_someday_maybe = false;
    select(&mut app, SidebarItem::SomedayMaybe);
    assert_eq!(shape(&app), ["ulysses"]);
}

#[test]
fn type_to_filter_narrows_the_projects_group() {
    let mut app = app();
    select(&mut app, SidebarItem::SomedayMaybe);
    app.filters.input = "zzz".to_string();
    assert!(shape(&app).is_empty());
}

#[test]
fn available_filter_hides_tasks_of_someday_projects_only() {
    let mut app = app();
    select(&mut app, SidebarItem::Anytime);
    app.filters.status = TaskFilter::All;
    assert!(shape(&app).contains(&"grammar".to_string()));
    app.filters.status = TaskFilter::Available;
    assert!(!shape(&app).contains(&"grammar".to_string()));
    // Their own GTD state is untouched.
    assert!(app.data.tasks[0].is_anytime && !app.data.tasks[0].is_in_someday_maybe);
}

#[test]
fn available_filter_keeps_tasks_of_plain_projects() {
    let mut app = app();
    app.data.tasks.push(task(
        "roof",
        serde_json::json!({"projectId": "plain", "isAnytime": true}),
    ));
    select(&mut app, SidebarItem::Anytime);
    app.filters.status = TaskFilter::Available;
    assert!(shape(&app).contains(&"roof".to_string()));
}

#[test]
fn enter_on_a_project_row_opens_that_project() {
    let mut app = app();
    app.sidebar.items = vec![
        SidebarItem::SomedayMaybe,
        SidebarItem::Project("plain".to_string()),
        SidebarItem::Project("welsh".to_string()),
    ];
    app.sidebar.index = 0;
    app.selected_column = 1;
    app.task_list.state.select(Some(1)); // "# Projects" is row 0
    assert!(matches!(
        app.get_grouped_tasks().get(1),
        Some(DisplayItem::SomedayProject(_))
    ));
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.sidebar.index, 2);
    assert!(matches!(
        &app.sidebar.items[app.sidebar.index],
        SidebarItem::Project(id) if id == "welsh"
    ));
}

#[test]
fn sidebar_marks_someday_project_rows() {
    let app = app();
    assert!(app.is_someday_project_row(&SidebarItem::Project("welsh".to_string())));
    assert!(!app.is_someday_project_row(&SidebarItem::Project("plain".to_string())));
    assert!(!app.is_someday_project_row(&SidebarItem::Inbox));
}
