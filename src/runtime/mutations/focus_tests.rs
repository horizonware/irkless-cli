//! Area focus (`cli-area-focus`): new tasks created in a scoped view take
//! the focus area; Inbox captures and explicit targets do not.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{quick_add_task, task_from_form};
use crate::app::{App, PendingMutation, SidebarItem};
use crate::models::{Area, Project};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn focused_app() -> App {
    let area = |id: &str| -> Area {
        serde_json::from_value(serde_json::json!({"id": id, "name": id})).unwrap()
    };
    let project: Project =
        serde_json::from_value(serde_json::json!({"id": "p-home", "name": "p", "areaId": "home"}))
            .unwrap();
    let mut app = App::new(
        vec![area("work"), area("home")],
        vec![project],
        vec![],
        vec![],
        None,
    );
    app.focus.area_id = Some("work".into());
    app.rebuild_sidebar();
    app
}

fn go(app: &mut App, item: &SidebarItem) {
    app.sidebar.index = app
        .sidebar
        .items
        .iter()
        .position(|i| i == item)
        .expect("row");
    app.selected_column = 1;
}

fn capture(app: &mut App, line: &str) -> crate::models::Task {
    app.handle_key(key(KeyCode::Char('n')));
    for c in line.chars() {
        app.handle_key(key(KeyCode::Char(c)));
    }
    app.handle_key(key(KeyCode::Enter));
    match app.take_next_mutation() {
        Some(PendingMutation::CreateTask(form)) => task_from_form(app, &form),
        other => panic!("no CreateTask: {}", other.is_some()),
    }
}

#[test]
fn capture_in_today_takes_the_focus_area_and_stays_in_today() {
    let mut app = focused_app();
    go(&mut app, &SidebarItem::Today);
    let t = capture(&mut app, "Book train");
    assert_eq!(t.area_id.as_deref(), Some("work"));
    assert!(t.is_in_today);
}

#[test]
fn capture_in_inbox_stays_unfiled() {
    let mut app = focused_app();
    go(&mut app, &SidebarItem::Inbox);
    let t = capture(&mut app, "Book train");
    assert_eq!(t.area_id, None);
    assert!(t.is_in_inbox);
}

#[test]
fn an_explicit_target_wins_over_the_focus() {
    let mut app = focused_app();
    go(&mut app, &SidebarItem::Today);
    // `@p` resolves nothing here; use the full form with a project location.
    app.open_create_task_modal();
    let mut form = app.modals.task_form.take().unwrap();
    form.title = "x".into();
    form.location = Some(SidebarItem::Project("p-home".into()));
    let t = task_from_form(&app, &form);
    assert_eq!(t.project_id.as_deref(), Some("p-home"));
    assert_eq!(t.area_id.as_deref(), Some("home"));
}

#[test]
fn full_form_in_a_scoped_view_takes_the_focus_area() {
    let mut app = focused_app();
    go(&mut app, &SidebarItem::Anytime);
    app.handle_key(key(KeyCode::Char('N')));
    let mut form = app.modals.task_form.take().unwrap();
    form.title = "x".into();
    assert_eq!(task_from_form(&app, &form).area_id.as_deref(), Some("work"));
}

#[test]
fn lifting_the_scope_stops_the_default() {
    let mut app = focused_app();
    go(&mut app, &SidebarItem::Today);
    app.lift_focus_scope();
    let t = capture(&mut app, "Book train");
    assert_eq!(t.area_id, None);
}

#[test]
fn quick_add_takes_the_focus_area_but_a_subtask_does_not() {
    let loc = Some(SidebarItem::Today);
    let top = quick_add_task("a".into(), None, &loc, None, Some("work"), "now");
    assert_eq!(top.area_id.as_deref(), Some("work"));
    assert!(top.is_in_today);
    let sub = quick_add_task(
        "b".into(),
        None,
        &loc,
        Some("a".into()),
        Some("work"),
        "now",
    );
    assert_eq!(sub.area_id, None);
    let inbox = quick_add_task("c".into(), None, &None, None, Some("work"), "now");
    assert_eq!(inbox.area_id, None);
}
