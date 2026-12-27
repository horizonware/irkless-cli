use super::*;
use crate::core::account::SessionLoss;
use crate::models::{Area, Project, Tag, Task};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use serde_json::json;

const SIZE: (u16, u16) = (130, 40);

fn app(stopped: bool) -> App {
    let from = |value| serde_json::from_value(value).unwrap();
    let area: Area = serde_json::from_value(json!({"id": "a1", "name": "Home"})).unwrap();
    let project: Project =
        serde_json::from_value(json!({"id": "p1", "name": "Shed", "areaId": "a1"})).unwrap();
    let tag: Tag = serde_json::from_value(json!({"id": "g1", "name": "calls"})).unwrap();
    let task: Task = from(json!({"id": "t1", "title": "Paint", "notes": "green"}));
    let other: Task = from(json!({"id": "t2", "title": "Sand"}));
    let mut app = App::new(
        vec![area],
        vec![project],
        vec![task, other],
        vec![tag],
        None,
    );
    app.input_mode = InputMode::Normal;
    app.sync.session_loss = stopped.then_some(SessionLoss::OtherAccount);
    app
}

/// Draw, which also records where a click finds what.
fn draw(app: &mut App) -> String {
    let mut terminal = Terminal::new(TestBackend::new(SIZE.0, SIZE.1)).unwrap();
    terminal.draw(|frame| app.ui(frame)).unwrap();
    terminal.backend().to_string()
}

fn press(app: &mut App, keys: &[KeyEvent]) {
    for key in keys {
        app.handle_key(*key);
    }
}

fn plain(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

/// Every key and two-key chord, in the sidebar and in the list.
fn all_keys() -> Vec<Vec<KeyEvent>> {
    let chars: Vec<char> = (' '..='~').collect();
    let mut keys: Vec<Vec<KeyEvent>> = vec![];
    for column in 0..3 {
        let there = vec![KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE); column];
        let with = |rest: &[KeyEvent]| [&there, rest].concat();
        for c in &chars {
            keys.push(with(&[plain(*c)]));
            for modifier in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
                keys.push(with(&[KeyEvent::new(KeyCode::Char(*c), modifier)]));
            }
            for prefix in ['g', 'm', 'z', 'C'] {
                keys.push(with(&[plain(prefix), plain(*c)]));
            }
        }
        for code in [KeyCode::Enter, KeyCode::Delete, KeyCode::Backspace] {
            keys.push(with(&[KeyEvent::new(code, KeyModifiers::NONE)]));
        }
    }
    keys
}

#[test]
fn no_key_opens_a_form_in_a_stopped_window() {
    let mut opened = vec![];
    for keys in all_keys() {
        let mut running = app(false);
        press(&mut running, &keys);
        if !running.input_mode.is_form() {
            continue;
        }
        opened.push(format!("{:?}", running.input_mode));

        let mut stopped = app(true);
        press(&mut stopped, &keys);

        assert!(!stopped.input_mode.is_form(), "{keys:?}");
        assert_eq!(stopped.undo.feedback.as_deref(), Some(STOPPED), "{keys:?}");
    }
    opened.sort();
    opened.dedup();
    assert!(opened.len() > 6, "the keys reach the forms: {opened:?}");
}

#[test]
fn no_click_opens_a_form_in_a_stopped_window() {
    let mut opened = 0;
    for row in 0..SIZE.1 {
        for column in (0..SIZE.0).step_by(6) {
            let click = MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row,
                modifiers: KeyModifiers::NONE,
            };
            let mut running = app(false);
            draw(&mut running);
            running.handle_mouse_event(click);
            if !running.input_mode.is_form() {
                continue;
            }
            opened += 1;
            let mut stopped = app(true);
            draw(&mut stopped);
            stopped.handle_mouse_event(click);
            assert!(!stopped.input_mode.is_form(), "{column},{row}");
            assert_eq!(stopped.undo.feedback.as_deref(), Some(STOPPED));
        }
    }
    assert!(opened > 0, "clicks reach a form");
}

/// Typed before the window stopped, and submitted after.
#[test]
fn an_open_form_keeps_its_text() {
    let mut app = app(false);
    press(&mut app, &[plain('n'), plain('p'), plain('i'), plain('e')]);
    assert!(draw(&mut app).contains("pie"));
    app.sync.note_session(Some(SessionLoss::OtherAccount));

    press(
        &mut app,
        &[
            plain('x'),
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
        ],
    );
    app.handle_paste("pasted");

    assert!(app.input_mode.is_form());
    let screen = draw(&mut app);
    assert!(screen.contains("pie") && !screen.contains("piex"));
    assert_eq!(app.undo.feedback.as_deref(), Some(STOPPED));
    assert!(!app.has_pending_mutations());
    press(&mut app, &[KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)]);
    assert!(!app.input_mode.is_form());
}

#[test]
fn looking_around_still_works() {
    let mut app = app(true);
    press(&mut app, &[plain('/'), plain('p')]);
    assert!(matches!(app.input_mode, InputMode::Search));
    press(&mut app, &[KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)]);
    press(&mut app, &[plain('q')]);
    assert!(app.loop_flags.should_quit);
}
