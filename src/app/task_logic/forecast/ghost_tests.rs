//! Forecast repeats (`cli-forecast-ghosts`): placement after real rows,
//! never selectable or acted on, the view's filters, the focus scope, `z r`
//! and its persistence, Past / Future windows, NO_COLOR.

use chrono::{Duration, Local};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};
use serde_json::{Value, json};

use crate::app::{App, DisplayItem, ForecastInterval, ForecastMode, SidebarItem, SidebarView};
use crate::models::Task;

fn day(n: i64) -> String {
    (Local::now().date_naive() + Duration::days(n))
        .format("%Y-%m-%d")
        .to_string()
}

fn task(id: &str, extra: Value) -> Task {
    let mut v = json!({"id": id, "title": id});
    for (k, val) in extra.as_object().into_iter().flatten() {
        v[k] = val.clone();
    }
    serde_json::from_value(v).unwrap()
}

/// A daily series from today; `rule` overrides recurrence keys.
fn series(id: &str, rule: Value, extra: Value) -> Task {
    let mut recurrence = json!({
        "repeatMode": "schedule", "rruleString": "FREQ=DAILY",
        "dateAnchor": "due_date", "dtstart": day(0), "exdates": [],
    });
    for (k, val) in rule.as_object().into_iter().flatten() {
        recurrence[k] = val.clone();
    }
    let mut base = json!({"isTemplate": true, "isRecurring": true, "recurrence": recurrence});
    for (k, val) in extra.as_object().into_iter().flatten() {
        base[k] = val.clone();
    }
    task(id, base)
}

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn on_forecast(mut app: App) -> App {
    app.sidebar.view = SidebarView::Forecast;
    app.rebuild_sidebar();
    app.sidebar.index = app
        .sidebar
        .items
        .iter()
        .position(|i| {
            matches!(
                i,
                SidebarItem::ForecastInterval(ForecastInterval::Next14Days, _)
            )
        })
        .expect("Next 14 Days row");
    app.selected_column = 1;
    app
}

fn forecast(tasks: Vec<Task>) -> App {
    on_forecast(App::new(vec![], vec![], tasks, vec![], None))
}

fn ghost_dues(items: &[DisplayItem]) -> Vec<String> {
    items
        .iter()
        .filter_map(|i| match i {
            DisplayItem::Ghost(t) => t.due_date.clone(),
            _ => None,
        })
        .collect()
}

#[test]
fn repeats_follow_the_real_rows_of_their_group() {
    let app = forecast(vec![
        series("s", json!({"until": day(1)}), json!({})),
        task("real", json!({"dueDate": day(1)})),
    ]);
    let items = app.get_grouped_tasks();
    let tomorrow: Vec<&str> = items
        .iter()
        .skip_while(|i| !matches!(i, DisplayItem::DateHeader(h) if h == "TOMORROW"))
        .skip(1)
        .take_while(|i| !matches!(i, DisplayItem::Spacer))
        .map(|i| match i {
            DisplayItem::Task(t) => t.id.as_str(),
            DisplayItem::Ghost(_) => "ghost",
            _ => "other",
        })
        .collect();
    assert_eq!(tomorrow, ["real", "ghost"]);
    assert!(
        items
            .iter()
            .all(|i| !matches!(i, DisplayItem::Ghost(_)) || !i.is_selectable(false))
    );
}

#[test]
fn the_interval_window_starts_tomorrow_and_ends_with_the_interval() {
    let app = forecast(vec![series("s", json!({}), json!({}))]);
    let dues = ghost_dues(&app.get_grouped_tasks());
    assert_eq!(dues.first(), Some(&day(1)));
    assert_eq!(dues.last(), Some(&day(14)), "Next 14 Days is inclusive");
    assert_eq!(dues.len(), 14);
}

#[test]
fn past_has_none_and_future_starts_after_the_interval() {
    let mut app = forecast(vec![series("s", json!({}), json!({}))]);
    app.forecast.mode = ForecastMode::Past;
    assert!(ghost_dues(&app.get_grouped_tasks()).is_empty());
    app.forecast.mode = ForecastMode::Future;
    let dues = ghost_dues(&app.get_grouped_tasks());
    assert_eq!(dues.first(), Some(&day(15)));
    assert_eq!(dues.len(), 30, "the per-series cap");
}

#[test]
fn a_selected_day_shows_only_its_repeats() {
    let mut app = forecast(vec![series("s", json!({}), json!({}))]);
    app.forecast.selected_date = Some(Local::now().date_naive() + Duration::days(3));
    assert_eq!(ghost_dues(&app.get_grouped_tasks()), [day(3)]);
}

#[test]
fn the_cursor_skips_a_repeat_and_no_key_acts_on_one() {
    let mut app = forecast(vec![
        task("a", json!({"dueDate": day(0)})),
        series("s", json!({"until": day(1)}), json!({})),
        task("b", json!({"dueDate": day(2)})),
    ]);
    let items = app.get_grouped_tasks();
    let at = |id: &str| {
        items
            .iter()
            .position(|i| matches!(i, DisplayItem::Task(t) if t.id == id))
            .unwrap()
    };
    let ghost = items
        .iter()
        .position(|i| matches!(i, DisplayItem::Ghost(_)))
        .unwrap();
    assert!(at("a") < ghost && ghost < at("b"));
    app.task_list.state.select(Some(at("a")));
    app.handle_key(key('j'));
    assert_eq!(
        app.task_list.state.selected(),
        Some(at("b")),
        "skipped the repeat"
    );
    app.handle_key(key('k'));
    assert_eq!(app.task_list.state.selected(), Some(at("a")));

    // Even a cursor left on a repeat row acts on nothing.
    app.task_list.state.select(Some(ghost));
    assert!(app.focused_task_id().is_none());
    for c in [' ', 'f', 'e', '*', 'x'] {
        app.handle_key(key(c));
    }
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    app.handle_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    assert!(app.pending_mutations.is_empty(), "nothing queued");
    assert!(app.marks.is_empty(), "nothing marked");
    assert!(app.modals.task_form.is_none(), "no editor");
}

#[test]
fn a_repeat_shows_only_if_its_occurrence_passes_the_filters() {
    let mut app = forecast(vec![
        series("plain", json!({}), json!({})),
        series(
            "flagged",
            json!({}),
            json!({"isFlagged": true, "title": "Flagged"}),
        ),
    ]);
    app.filters.flagged = true;
    let items = app.get_grouped_tasks();
    assert!(items.iter().all(
        |i| !matches!(i, DisplayItem::Ghost(t) if t.template_id.as_deref() != Some("flagged"))
    ));
    assert_eq!(ghost_dues(&items).len(), 14);
}

#[test]
fn the_focus_scope_narrows_repeats_too() {
    let area = |id: &str| serde_json::from_value(json!({"id": id, "name": id})).unwrap();
    let mut app = on_forecast(App::new(
        vec![area("work"), area("home")],
        vec![],
        vec![
            series("w", json!({}), json!({"areaId": "work"})),
            series("h", json!({}), json!({"areaId": "home"})),
        ],
        vec![],
        None,
    ));
    app.focus.area_id = Some("work".to_string());
    let items = app.get_grouped_tasks();
    assert!(!items.is_empty());
    assert!(items.iter().all(|i| match i {
        DisplayItem::Ghost(t) => t.area_id.as_deref() == Some("work"),
        _ => true,
    }));
}

#[test]
fn z_r_toggles_repeats_in_forecast_only_and_persists() {
    let dir = tempfile::TempDir::new().unwrap();
    let tasks = || vec![series("s", json!({}), json!({}))];
    let mut app = on_forecast(App::new(
        vec![],
        vec![],
        tasks(),
        vec![],
        Some(dir.path().into()),
    ));
    assert!(app.forecast.show_repeats, "shown by default");
    let filter = app.filters.status.clone();
    app.handle_key(key('z'));
    app.handle_key(key('r'));
    assert!(!app.forecast.show_repeats);
    assert_eq!(
        app.filters.status, filter,
        "`r` went to the chord, not the filter"
    );
    assert!(ghost_dues(&app.get_grouped_tasks()).is_empty());

    let reopened = on_forecast(App::new(
        vec![],
        vec![],
        tasks(),
        vec![],
        Some(dir.path().into()),
    ));
    assert!(!reopened.forecast.show_repeats, "remembered per device");

    app.handle_key(key('z'));
    app.handle_key(key('r'));
    assert!(app.forecast.show_repeats);

    app.sidebar.view = SidebarView::Lists;
    app.rebuild_sidebar();
    app.handle_key(key('z'));
    app.handle_key(key('r'));
    assert!(app.forecast.show_repeats, "inert outside Forecast");
    assert_eq!(app.filters.status, filter);
}

fn draw(app: &mut App, no_color: bool) -> ratatui::buffer::Buffer {
    let mut terminal = Terminal::new(TestBackend::new(110, 30)).expect("test terminal");
    terminal
        .draw(|f| {
            if no_color {
                crate::theme::no_color::draw_without_colour(app, f);
            } else {
                app.ui(f);
            }
        })
        .expect("draw");
    terminal.backend().buffer().clone()
}

#[test]
fn a_list_of_repeats_only_is_not_empty_and_stays_faded_without_colour() {
    let mut app = forecast(vec![series(
        "s",
        json!({}),
        json!({"title": "Water plants"}),
    )]);
    for no_color in [false, true] {
        let buffer = draw(&mut app, no_color);
        let screen: String = buffer
            .content()
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        assert!(!screen.contains("schedule is clear"), "not the empty state");
        let glyph = buffer
            .content()
            .iter()
            .find(|c| c.symbol() == "\u{21BB}")
            .expect("a repeat row is drawn");
        let faded = ratatui::style::Modifier::DIM | ratatui::style::Modifier::ITALIC;
        assert!(
            glyph.modifier.contains(faded),
            "no_color={no_color}: {:?}",
            glyph.modifier
        );
    }
}

#[test]
fn trailing_repeats_and_a_repeats_only_list_never_take_the_cursor() {
    let mut app = forecast(vec![
        task("a", json!({"dueDate": day(0)})),
        series("s", json!({}), json!({})),
    ]);
    let items = app.get_grouped_tasks();
    let real = items
        .iter()
        .position(|i| matches!(i, DisplayItem::Task(_)))
        .unwrap();
    assert!(
        matches!(items.last(), Some(DisplayItem::Ghost(_))),
        "repeats trail"
    );
    app.task_list.state.select(Some(real));
    for keys in [&['j'][..], &['G'], &['j', 'j', 'j'], &['k'], &['g', 'g']] {
        for c in keys {
            app.handle_key(key(*c));
        }
        let at = app.task_list.state.selected();
        assert!(
            at.and_then(|i| items.get(i))
                .is_none_or(|i| i.is_selectable(false)),
            "{keys:?} left the cursor on {at:?}"
        );
        assert_eq!(app.focused_task_id().as_deref(), Some("a"), "{keys:?}");
    }

    let mut only = forecast(vec![series("s", json!({}), json!({}))]);
    let items = only.get_grouped_tasks();
    for keys in [&['j'][..], &['G'], &['k'], &['g', 'g'], &[' '], &['e']] {
        for c in keys {
            only.handle_key(key(*c));
        }
        let at = only.task_list.state.selected();
        assert!(
            at.and_then(|i| items.get(i))
                .is_none_or(|i| !matches!(i, DisplayItem::Ghost(_))),
            "{keys:?} left the cursor on a repeat ({at:?})"
        );
        assert!(only.focused_task_id().is_none());
    }
    assert!(only.pending_mutations.is_empty());
    assert!(only.modals.task_form.is_none());
}

#[test]
fn a_rebuild_never_clamps_the_cursor_onto_a_trailing_repeat() {
    let mut app = forecast(vec![
        task("a", json!({"dueDate": day(0)})),
        series("s", json!({}), json!({})),
    ]);
    let items = app.get_grouped_tasks();
    // A cursor past the end (the list shrank) clamps to the last row: a repeat.
    app.task_list.state.select(Some(items.len() + 5));
    app.rebuild_sidebar();
    assert_eq!(app.focused_task_id().as_deref(), Some("a"));
}
