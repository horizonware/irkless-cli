//! Whole-screen snapshots (`insta`) of the main views and of drag rendering,
//! drawn through `App::ui` into a `TestBackend`.
//!
//! Fixtures avoid anything that renders relative to "today": dated tasks sit
//! in 2099 (always future) or 2001 (always past) and no fixture is due-soon,
//! so output is stable whatever day the suite runs. Review changes with
//! `cargo insta review` (or `INSTA_UPDATE=always cargo test`).

use ratatui::{Terminal, backend::TestBackend, buffer::Buffer, layout::Rect, style::Modifier};

use crate::app::{App, InputMode, LogbookDateFilter, SidebarItem};
use crate::models::{Area, Project, Task};

const WIDE: (u16, u16) = (100, 30);
const NARROW: (u16, u16) = (60, 30);

fn mk_area(id: &str, name: &str, order: &str) -> Area {
    serde_json::from_value(serde_json::json!({"id": id, "name": name, "order": order})).unwrap()
}

fn mk_project(id: &str, name: &str, area_id: Option<&str>, order: &str) -> Project {
    serde_json::from_value(serde_json::json!({
        "id": id, "name": name, "areaId": area_id, "order": order,
    }))
    .unwrap()
}

fn mk_task(id: &str, title: &str, extra: serde_json::Value) -> Task {
    let mut v = serde_json::json!({"id": id, "title": title});
    for (k, val) in extra.as_object().unwrap() {
        v[k] = val.clone();
    }
    serde_json::from_value(v).unwrap()
}

fn fixture() -> App {
    let areas = vec![
        mk_area("a-work", "Work", "0|h"),
        mk_area("a-home", "Home", "0|i"),
    ];
    let projects = vec![
        mk_project("p-site", "Website relaunch", Some("a-work"), "0|h"),
        mk_project("p-garden", "Garden", Some("a-home"), "0|i"),
    ];
    let tasks = vec![
        mk_task(
            "t1",
            "Reply to Dana",
            serde_json::json!({"isInInbox": true, "order": "0|h"}),
        ),
        mk_task(
            "t2",
            "Book dentist",
            serde_json::json!({"isInInbox": true, "order": "0|i", "notes": "Ask about the crown."}),
        ),
        mk_task(
            "t3",
            "Draft launch email",
            serde_json::json!({
                "projectId": "p-site", "projectName": "Website relaunch",
                "isInToday": true, "isFlagged": true, "order": "0|h",
            }),
        ),
        mk_task(
            "t4",
            "Review homepage copy",
            serde_json::json!({
                "projectId": "p-site", "projectName": "Website relaunch",
                "isInToday": true, "isAnytime": true, "order": "0|i",
            }),
        ),
        mk_task(
            "t5",
            "Check analytics",
            serde_json::json!({
                "projectId": "p-site", "projectName": "Website relaunch",
                "isAnytime": true, "order": "0|j",
            }),
        ),
        mk_task(
            "t6",
            "Prune the roses",
            serde_json::json!({
                "projectId": "p-garden", "projectName": "Garden",
                "isAnytime": true, "order": "0|h",
            }),
        ),
        mk_task(
            "t7",
            "Plan summer trip",
            serde_json::json!({
                "isScheduled": true, "startDate": "2099-06-01",
                "dueDate": "2099-06-01", "order": "0|k",
            }),
        ),
        mk_task(
            "t8",
            "Learn the cello",
            serde_json::json!({"isInSomedayMaybe": true, "order": "0|l"}),
        ),
        mk_task(
            "t9",
            "File 2000 taxes",
            serde_json::json!({
                "isCompleted": true, "isLogged": true,
                "completedAt": "2001-03-04T10:00:00Z", "order": "0|m",
            }),
        ),
    ];
    App::new(areas, projects, tasks, vec![], None)
}

/// Point the sidebar cursor at `item` and focus the task list.
fn open(app: &mut App, item: &SidebarItem) {
    app.sidebar.index = app
        .sidebar
        .items
        .iter()
        .position(|i| i == item)
        .unwrap_or_else(|| panic!("sidebar has no {item:?}"));
    app.selected_column = 1;
    app.task_list.state.select(Some(0));
}

fn render(app: &mut App, (w, h): (u16, u16)) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| app.ui(f)).unwrap();
    terminal.backend().buffer().clone()
}

/// The buffer as text, trailing blanks trimmed so the snapshots diff cleanly.
fn text(buf: &Buffer) -> String {
    let w = usize::from(buf.area.width);
    buf.content()
        .chunks(w)
        .map(|row| {
            row.iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Per task-pane row, the foreground/background colour and weight of the
/// first visible glyph inside the pane: shows which rows a drag dims or
/// highlights, which the plain text cannot.
fn emphasis(buf: &Buffer, pane: Rect) -> String {
    (pane.top() + 1..pane.bottom().saturating_sub(1))
        .filter_map(|y| {
            let cell = (pane.left() + 1..pane.right().saturating_sub(1))
                .map(|x| &buf[(x, y)])
                .find(|c| !c.symbol().trim().is_empty())?;
            let flags = [
                (Modifier::BOLD, " bold"),
                (Modifier::DIM, " dim"),
                (Modifier::REVERSED, " reversed"),
            ]
            .iter()
            .filter(|(m, _)| cell.modifier.contains(*m))
            .map(|(_, n)| *n)
            .collect::<String>();
            Some(format!("{y:>2} fg={:?} bg={:?}{flags}", cell.fg, cell.bg))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn view(item: &SidebarItem) -> String {
    let mut app = fixture();
    open(&mut app, item);
    text(&render(&mut app, WIDE))
}

#[test]
fn inbox_view() {
    insta::assert_snapshot!(view(&SidebarItem::Inbox));
}

/// `cli-inbox-departures`: `t1` completed and swept (Completed, faded; IR-22
/// lists it only once logged), `t2` moved to Trash (Deleted).
#[test]
fn inbox_departures() {
    let mut app = fixture();
    open(&mut app, &SidebarItem::Inbox);
    let mut tasks = app.data.tasks.clone();
    for t in &mut tasks {
        match t.id.as_str() {
            "t1" => {
                t.is_completed = true;
                t.is_logged = true;
            }
            "t2" => t.is_trashed = true,
            _ => {}
        }
    }
    app.replace_tasks(tasks);
    let buf = render(&mut app, WIDE);
    insta::assert_snapshot!(format!(
        "{}\n\n{}",
        text(&buf),
        emphasis(&buf, app.rects.tasks)
    ));
}

#[test]
fn today_view() {
    insta::assert_snapshot!(view(&SidebarItem::Today));
}

#[test]
fn anytime_view() {
    insta::assert_snapshot!(view(&SidebarItem::Anytime));
}

#[test]
fn upcoming_view() {
    insta::assert_snapshot!(view(&SidebarItem::Scheduled));
}

#[test]
fn someday_view() {
    insta::assert_snapshot!(view(&SidebarItem::SomedayMaybe));
}

#[test]
fn project_view() {
    insta::assert_snapshot!(view(&SidebarItem::Project("p-site".into())));
}

#[test]
fn area_view() {
    insta::assert_snapshot!(view(&SidebarItem::Area("a-work".into())));
}

#[test]
fn logbook_view() {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let mut app = fixture();
    app.selected_column = 0;
    app.handle_key(KeyEvent::new(KeyCode::Char('6'), KeyModifiers::NONE));
    let all = app
        .sidebar
        .items
        .iter()
        .position(|i| matches!(i, SidebarItem::LogbookFilter(LogbookDateFilter::All, ..)))
        .expect("Logbook `All` filter row");
    app.sidebar.index = all;
    app.selected_column = 1;
    app.task_list.state.select(Some(0));
    insta::assert_snapshot!(text(&render(&mut app, WIDE)));
}

/// Logbook headings are calendar periods, so every row, task or project,
/// names its completion day at the right edge; a long title gives way to it.
#[test]
fn logbook_rows_name_their_completion_day() {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let mut logged = mk_project("p-old", "Old launch", None, "0|h");
    logged.is_completed = true;
    logged.is_logged = true;
    logged.completed_at = Some("2001-03-05T10:00:00Z".into());
    let long = "An extremely long logged task title that cannot possibly fit the pane";
    let tasks = vec![mk_task(
        "t-long",
        long,
        serde_json::json!({
            "isCompleted": true, "isLogged": true,
            "completedAt": "2001-03-04T10:00:00Z", "order": "0|m",
        }),
    )];
    let mut app = App::new(vec![], vec![logged], tasks, vec![], None);
    app.selected_column = 0;
    app.handle_key(KeyEvent::new(KeyCode::Char('6'), KeyModifiers::NONE));
    open(
        &mut app,
        &SidebarItem::LogbookFilter(LogbookDateFilter::All, "All Logged".into(), 2),
    );
    for size in [WIDE, NARROW] {
        let screen = text(&render(&mut app, size));
        let row = |needle: &str| {
            screen
                .lines()
                .find(|l| l.contains(needle))
                .unwrap_or_else(|| panic!("no {needle} row:\n{screen}"))
                .to_string()
        };
        // The day closes the row, just inside the pane border.
        assert!(row("Old launch").contains(" 2001│"), "{screen}");
        assert!(row("An extremely").contains(" 2001│"), "{screen}");
        assert!(!screen.contains(long), "the long title is truncated");
    }
}

#[test]
fn empty_state() {
    let mut app = App::new(vec![], vec![], vec![], vec![], None);
    open(&mut app, &SidebarItem::Inbox);
    insta::assert_snapshot!(text(&render(&mut app, WIDE)));
}

#[test]
fn narrow_width() {
    let mut app = fixture();
    open(&mut app, &SidebarItem::Today);
    insta::assert_snapshot!(text(&render(&mut app, NARROW)));
}

#[test]
fn task_detail_pane() {
    let mut app = fixture();
    open(&mut app, &SidebarItem::Inbox);
    app.task_list.state.select(Some(1));
    app.update_info_items();
    app.selected_column = 2;
    insta::assert_snapshot!(text(&render(&mut app, WIDE)));
}

// ── Drag ─────────────────────────────────────────────────────────────────

fn drag_app() -> App {
    let mut app = fixture();
    open(&mut app, &SidebarItem::Anytime);
    // Land on the first real task row (skipping any group header).
    let first = app
        .get_grouped_tasks()
        .iter()
        .position(|i| matches!(i, crate::app::DisplayItem::Task(_)))
        .expect("a task row");
    app.task_list.state.select(Some(first));
    assert!(app.enter_task_drag_mode());
    assert!(matches!(app.input_mode, InputMode::Reorder));
    app
}

#[test]
fn drag_start() {
    let mut app = drag_app();
    let buf = render(&mut app, WIDE);
    insta::assert_snapshot!("drag_start", text(&buf));
    insta::assert_snapshot!("drag_start_styles", emphasis(&buf, app.rects.tasks));
}

#[test]
fn drag_hover_target() {
    let mut app = drag_app();
    app.drag_move(1);
    let buf = render(&mut app, WIDE);
    insta::assert_snapshot!("drag_hover", text(&buf));
    insta::assert_snapshot!("drag_hover_styles", emphasis(&buf, app.rects.tasks));
}

#[test]
fn drag_nest_drop_indicator() {
    let mut app = drag_app();
    app.drag_move(1);
    app.drag_nest();
    let buf = render(&mut app, WIDE);
    insta::assert_snapshot!("drag_nest", text(&buf));
    insta::assert_snapshot!("drag_nest_styles", emphasis(&buf, app.rects.tasks));
}

/// NO_COLOR: the stripped frame has no colour left, yet the selected task row
/// still stands out (reversed) from the rows around it.
#[test]
fn no_color_keeps_the_selection_visible() {
    for theme in crate::theme::ALL_THEMES {
        no_color_selection_in(theme);
    }
}

/// One theme's NO_COLOR frame, drawn the way the event loop draws it.
fn no_color_selection_in(theme: &'static crate::theme::Theme) {
    let mut app = fixture();
    app.current_theme = theme;
    open(&mut app, &SidebarItem::Anytime);
    let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
    terminal
        .draw(|f| crate::theme::no_color::draw_without_colour(&mut app, f))
        .unwrap();
    let buf = terminal.backend().buffer().clone();
    assert_eq!(app.current_theme.id, theme.id, "theme restored");

    assert!(
        buf.content()
            .iter()
            .all(|c| c.fg == ratatui::style::Color::Reset && c.bg == ratatui::style::Color::Reset)
    );
    let pane = app.rects.tasks;
    let reversed_rows: Vec<u16> = (pane.top() + 1..pane.bottom().saturating_sub(1))
        .filter(|&y| {
            (pane.left() + 1..pane.right().saturating_sub(1))
                .any(|x| buf[(x, y)].modifier.contains(Modifier::REVERSED))
        })
        .collect();
    assert_eq!(
        reversed_rows.len(),
        1,
        "one selected row: {reversed_rows:?}"
    );
}
