use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::*;
use crate::app::{SidebarItem, SidebarView};
use crate::models::Project;

fn k(view: SidebarView, item: &str) -> ViewKey {
    ViewKey {
        view,
        item: Some(item.to_string()),
    }
}

fn lists(item: &str) -> ViewKey {
    k(SidebarView::Lists, item)
}

// ─── model ──────────────────────────────────────────────────────────────────

#[test]
fn duplicates_collapse_and_the_cap_drops_the_oldest() {
    let mut h = ViewHistory::default();
    assert!(h.record(lists("gtd:Inbox")));
    assert!(!h.record(lists("gtd:Inbox")), "consecutive duplicate");
    for i in 0..HISTORY_CAP + 5 {
        h.record(lists(&format!("project:{i}")));
    }
    assert_eq!(h.entries().len(), HISTORY_CAP);
    assert_eq!(h.entries()[0], lists("project:5"));
    assert_eq!(
        h.current(),
        Some(&lists(&format!("project:{}", HISTORY_CAP + 4)))
    );
}

#[test]
fn recording_after_a_step_back_drops_the_forward_branch() {
    let mut h = ViewHistory::default();
    for item in ["gtd:Inbox", "gtd:Today", "gtd:Anytime"] {
        h.record(lists(item));
    }
    h.cursor = 1; // stepped back to Today
    h.record(lists("project:p1"));
    assert_eq!(
        h.entries(),
        [lists("gtd:Inbox"), lists("gtd:Today"), lists("project:p1")]
    );
}

// ─── App: recording and stepping ────────────────────────────────────────────

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn app() -> App {
    let project = |id: &str, name: &str| Project {
        id: id.to_string(),
        name: name.to_string(),
        ..Default::default()
    };
    let mut app = App::new(
        vec![],
        vec![project("p1", "Kitchen"), project("p2", "Shed")],
        vec![],
        vec![],
        None,
    );
    app.selected_column = 0;
    select(&mut app, &SidebarItem::Inbox);
    app
}

fn select(app: &mut App, item: &SidebarItem) {
    app.sidebar.index = app
        .sidebar
        .items
        .iter()
        .position(|i| i == item)
        .expect("sidebar row");
}

/// One event through the loop's hook, as `event_loop` runs it.
fn press(app: &mut App, code: KeyCode) {
    let before = app.view_key();
    let event = key(code);
    app.handle_key(event);
    app.note_view_after_key(&before, &event);
}

fn current_item(app: &App) -> SidebarItem {
    app.sidebar.items[app.sidebar.index].clone()
}

/// Settle on `item` the way a user does: browse to it, Tab into the tasks,
/// Tab back out (sidebar focus again).
fn settle(app: &mut App, item: &SidebarItem) {
    select(app, item);
    press(app, KeyCode::Tab);
    app.selected_column = 0;
}

/// Spec "Keyboard browsing is not history".
#[test]
fn keyboard_browsing_records_only_the_settled_view() {
    let mut app = app();
    press(&mut app, KeyCode::Tab); // settle Inbox
    app.selected_column = 0;
    while current_item(&app) != SidebarItem::Anytime {
        press(&mut app, KeyCode::Char('j'));
    }
    press(&mut app, KeyCode::Tab);
    assert_eq!(
        app.sidebar.history.entries(),
        [lists("gtd:Inbox"), lists("gtd:Anytime")],
        "Today and Upcoming were only browsed"
    );
}

#[test]
fn a_view_switch_key_records() {
    let mut app = app();
    press(&mut app, KeyCode::Char('2'));
    let entries = app.sidebar.history.entries();
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert_eq!(entries[0], lists("gtd:Inbox"), "entry 0 = start-up view");
    assert_eq!(entries[1].view, SidebarView::Tags);
}

/// Spec "Back and forward" — and a step is never recorded.
#[test]
fn back_twice_then_forward() {
    let mut app = app();
    settle(&mut app, &SidebarItem::Inbox);
    settle(&mut app, &SidebarItem::Today);
    settle(&mut app, &SidebarItem::Project("p1".into()));

    press(&mut app, KeyCode::Char('['));
    assert_eq!(current_item(&app), SidebarItem::Today);
    press(&mut app, KeyCode::Char('['));
    assert_eq!(current_item(&app), SidebarItem::Inbox);
    press(&mut app, KeyCode::Char(']'));
    assert_eq!(current_item(&app), SidebarItem::Today);
    assert_eq!(
        app.sidebar.history.entries().len(),
        3,
        "steps are not recorded"
    );
    assert_eq!(app.selected_column, 0, "focused pane kept");
}

/// Spec "Stepping back then navigating drops the forward branch".
#[test]
fn navigating_after_a_step_drops_the_forward_entries() {
    let mut app = app();
    settle(&mut app, &SidebarItem::Inbox);
    settle(&mut app, &SidebarItem::Today);
    settle(&mut app, &SidebarItem::Anytime);
    press(&mut app, KeyCode::Char('['));
    settle(&mut app, &SidebarItem::Project("p1".into()));
    assert_eq!(
        app.sidebar.history.entries(),
        [lists("gtd:Inbox"), lists("gtd:Today"), lists("project:p1")]
    );
    press(&mut app, KeyCode::Char(']'));
    assert_eq!(app.undo.feedback.as_deref(), Some("No later view"));
}

/// Spec "Deleted target is skipped" / "Nowhere to go".
#[test]
fn a_deleted_project_is_skipped_and_the_oldest_entry_stops() {
    let mut app = app();
    settle(&mut app, &SidebarItem::Inbox);
    settle(&mut app, &SidebarItem::Project("p1".into()));
    settle(&mut app, &SidebarItem::Project("p2".into()));
    app.replace_projects(
        app.data
            .projects
            .iter()
            .filter(|p| p.id != "p1")
            .cloned()
            .collect(),
    );
    app.rebuild_sidebar();
    select(&mut app, &SidebarItem::Project("p2".into()));

    press(&mut app, KeyCode::Char('['));
    assert_eq!(current_item(&app), SidebarItem::Inbox, "p1 skipped");
    press(&mut app, KeyCode::Char('['));
    assert_eq!(app.undo.feedback.as_deref(), Some("No earlier view"));
    assert_eq!(current_item(&app), SidebarItem::Inbox, "nothing changed");
}

#[test]
fn back_after_browsing_away_returns_to_the_last_settled_view() {
    let mut app = app();
    settle(&mut app, &SidebarItem::Inbox);
    settle(&mut app, &SidebarItem::Today);
    press(&mut app, KeyCode::Char('j')); // browsing, unsettled
    assert_ne!(current_item(&app), SidebarItem::Today);
    press(&mut app, KeyCode::Char('['));
    assert_eq!(current_item(&app), SidebarItem::Today);
}
