use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{App, InputMode, PendingMutation, SidebarItem};
use crate::models::{Project, Task};

fn inbox(id: &str, order: &str) -> Task {
    Task {
        id: id.into(),
        title: id.into(),
        order: Some(format!("0|{order}")),
        is_in_inbox: true,
        ..Task::default()
    }
}

/// The Inbox with a, b and c; the cursor on b.
fn app() -> App {
    let tasks = vec![inbox("a", "b"), inbox("b", "c"), inbox("c", "d")];
    let mut app = App::new(vec![], vec![], tasks, vec![], None);
    app.rebuild_sidebar();
    app.goto_gtd_view(&SidebarItem::Inbox);
    app.selected_column = 1;
    app.task_list.state.select(Some(1));
    assert_eq!(app.focused_task_id().as_deref(), Some("b"));
    app
}

/// As a reload does it.
fn reload(app: &mut App, change: impl FnOnce(&mut Vec<Task>)) {
    let place = app.place();
    let mut tasks = app.data.full_workspace().tasks;
    change(&mut tasks);
    app.replace_tasks(tasks);
    app.rebuild_sidebar();
    app.return_to(&place);
}

fn someday(id: &'static str) -> impl FnOnce(&mut Vec<Task>) {
    move |tasks| {
        let task = tasks.iter_mut().find(|t| t.id == id).unwrap();
        crate::core::gtd::apply_status(task, crate::core::gtd::GtdStatus::Someday);
    }
}

fn press(app: &mut App, code: KeyCode) {
    app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
}

fn type_in(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, KeyCode::Char(c));
    }
}

fn focused(app: &App) -> Option<String> {
    app.focused_task_id()
}

#[test]
fn the_cursor_stays_on_its_task_when_others_come_and_go() {
    let mut app = app();
    reload(&mut app, |tasks| tasks.insert(0, inbox("new", "a")));
    assert_eq!(focused(&app).as_deref(), Some("b"));
    app.inbox_watch.show = false;
    reload(&mut app, someday("a"));
    assert_eq!(focused(&app).as_deref(), Some("b"));
    // Nothing went from under the cursor: no key waits.
    press(&mut app, KeyCode::Char('f'));
    let queued = app.take_next_mutation();
    assert!(matches!(queued, Some(PendingMutation::ToggleFlag(id)) if id == "b"));
}

#[test]
fn the_neighbour_of_a_task_that_went_is_safe_from_the_key_meant_for_it() {
    for code in [
        KeyCode::Char('f'),
        KeyCode::Char(' '),
        KeyCode::Char('x'),
        KeyCode::Char('m'),
        KeyCode::Char('*'),
        KeyCode::Char('e'),
        KeyCode::Char('M'),
        KeyCode::Char('#'),
        KeyCode::Char('R'),
        KeyCode::Char('p'),
        KeyCode::Char('J'),
        KeyCode::Backspace,
        KeyCode::Enter,
    ] {
        let mut app = app();
        app.inbox_watch.show = false;
        reload(&mut app, someday("b"));
        assert_eq!(focused(&app).as_deref(), Some("c"), "the next one");
        press(&mut app, code);
        assert!(app.take_next_mutation().is_none(), "{code:?}");
        assert!(matches!(app.input_mode, InputMode::Normal), "{code:?}");
        assert!(app.marks.is_empty() && !app.chord.m, "{code:?}");
        assert!(app.undo.feedback.is_some(), "it says so");

        app.place_guard.expire();
        press(&mut app, KeyCode::Char('f'));
        let queued = app.take_next_mutation();
        assert!(matches!(queued, Some(PendingMutation::ToggleFlag(id)) if id == "c"));
    }
}

#[test]
fn moving_and_new_tasks_do_not_wait() {
    let mut app = app();
    app.inbox_watch.show = false;
    reload(&mut app, someday("b"));
    press(&mut app, KeyCode::Char('k'));
    assert_eq!(focused(&app).as_deref(), Some("a"));
    press(&mut app, KeyCode::Char('n'));
    assert!(matches!(app.input_mode, InputMode::Capture));
}

#[test]
fn another_view_the_user_goes_to_does_not_wait() {
    let mut app = app();
    app.inbox_watch.show = false;
    reload(&mut app, someday("b"));
    type_in(&mut app, "sf");
    let queued = app.take_next_mutation();
    assert!(matches!(queued, Some(PendingMutation::ToggleFlag(id)) if id == "b"));
}

#[test]
fn text_typed_for_a_form_that_did_not_open_is_no_command() {
    let mut app = app();
    app.inbox_watch.show = false;
    reload(&mut app, someday("b"));
    type_in(&mut app, "equit now");
    assert!(!app.loop_flags.should_quit);
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert_eq!(focused(&app).as_deref(), Some("c"));
}

#[test]
fn a_held_key_that_opens_nothing_holds_no_others() {
    let mut app = app();
    app.inbox_watch.show = false;
    reload(&mut app, someday("b"));
    type_in(&mut app, "fk");
    assert_eq!(focused(&app).as_deref(), Some("a"));
    assert!(app.take_next_mutation().is_none());
    type_in(&mut app, "q");
    assert!(app.loop_flags.should_quit);
}

#[test]
fn a_repeated_key_is_held_for_two_seconds_at_most_and_undo_and_quick_add_never() {
    let held = || {
        let mut app = app();
        app.inbox_watch.show = false;
        reload(&mut app, someday("b"));
        type_in(&mut app, "ek");
        assert_eq!(focused(&app).as_deref(), Some("c"), "held");
        assert!(app.undo.feedback.as_deref().unwrap().contains("Pause"));
        app
    };
    let mut app = held();
    app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
    let queued = app.take_next_mutation();
    assert!(matches!(queued, Some(PendingMutation::Undo)));
    app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));
    assert!(!matches!(app.input_mode, InputMode::Normal));

    let mut app = held();
    app.place_guard.held_first(super::AT_MOST);
    // The first moment is about over too: only typing on would prolong it.
    app.place_guard.until = Some(std::time::Instant::now() + super::QUIET / 25);
    type_in(&mut app, "k");
    std::thread::sleep(super::QUIET / 20);
    type_in(&mut app, "k");
    assert_eq!(focused(&app).as_deref(), Some("a"));
}

#[test]
fn a_title_typed_for_a_form_that_did_not_open_runs_no_commands() {
    let mut app = app();
    app.inbox_watch.show = false;
    reload(&mut app, someday("b"));
    type_in(&mut app, "e");
    for c in "Ask Zoe about the quote".chars() {
        // Typed for longer than a repeated key is held, and nearly a pause.
        app.place_guard.held_first(super::AT_MOST);
        app.place_guard.until = Some(std::time::Instant::now() + super::QUIET / 5);
        press(&mut app, KeyCode::Char(c));
        let held_on = std::time::Instant::now() + super::QUIET / 2;
        assert!(app.place_guard.until.unwrap() > held_on, "{c}");
    }
    assert!(app.take_next_mutation().is_none());
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert_eq!(focused(&app).as_deref(), Some("c"));
    assert!(!app.loop_flags.should_quit);

    // Esc ends it at once.
    press(&mut app, KeyCode::Esc);
    type_in(&mut app, "q");
    assert!(app.loop_flags.should_quit);
}

#[test]
fn ctrl_with_a_key_for_the_item_is_held_like_the_key() {
    for held_before in ["", "e"] {
        for key in ['f', 'e', 'x'] {
            let mut app = app();
            app.inbox_watch.show = false;
            reload(&mut app, someday("b"));
            type_in(&mut app, held_before);
            app.handle_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::CONTROL));
            assert!(app.take_next_mutation().is_none(), "{key}");
            assert!(matches!(app.input_mode, InputMode::Normal), "{key}");
            assert!(app.marks.is_empty(), "{key}");
        }
    }
}

#[test]
fn the_time_starts_when_what_was_open_closes() {
    let mut app = app();
    app.inbox_watch.show = false;
    press(&mut app, KeyCode::Char('/'));
    reload(&mut app, someday("b"));
    app.place_guard.expire();
    press(&mut app, KeyCode::Esc);
    assert!(matches!(app.input_mode, InputMode::Normal));
    press(&mut app, KeyCode::Char('f'));
    assert!(app.take_next_mutation().is_none());
}

#[test]
fn a_mark_chord_is_for_the_task_it_was_started_on() {
    let mut app = app();
    press(&mut app, KeyCode::Char('m'));
    app.inbox_watch.show = false;
    reload(&mut app, someday("b"));
    app.place_guard.expire();
    press(&mut app, KeyCode::Char('w'));
    assert!(app.take_next_mutation().is_none());
}

#[test]
fn a_view_that_went_leaves_its_neighbour_and_no_key_acts_on_it() {
    let project = |id: &str, order: &str| -> Project {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "order": format!("0|{order}"),
        }))
        .unwrap()
    };
    let mut app = app();
    let projects = vec![project("p", "b"), project("q", "c"), project("r", "d")];
    app.replace_projects(projects.clone());
    app.rebuild_sidebar();
    let on = |app: &App| app.sidebar.items[app.sidebar.index].clone();
    let shown = SidebarItem::Project("q".into());
    let mut items = app.sidebar.items.iter();
    app.sidebar.index = items.position(|item| *item == shown).unwrap();
    app.selected_column = 0;

    let place = app.place();
    app.replace_projects(projects[1..].to_vec());
    app.rebuild_sidebar();
    app.return_to(&place);
    assert_eq!(on(&app), SidebarItem::Project("q".into()));

    let place = app.place();
    app.replace_projects(projects[2..].to_vec());
    app.rebuild_sidebar();
    app.return_to(&place);
    assert_eq!(on(&app), SidebarItem::Project("r".into()));
    for code in [
        KeyCode::Backspace,
        KeyCode::Char(' '),
        KeyCode::Char('e'),
        KeyCode::Char('n'),
    ] {
        press(&mut app, code);
        assert!(app.take_next_mutation().is_none(), "{code:?}");
        assert!(matches!(app.input_mode, InputMode::Normal), "{code:?}");
    }
}
