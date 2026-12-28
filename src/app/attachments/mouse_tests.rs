//! IR-19: the mouse on the info pane's attachment rows and in the picker,
//! through `handle_mouse_event` after a real draw.

use ratatui::{
    Terminal,
    backend::TestBackend,
    crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind},
    layout::Rect,
};

use super::tests::{att, listed, project_app, prompting, receipts, selected, task_app, uploaded};
use crate::app::{App, InfoItem, InputMode};
use crate::core::attachments::AttachParent;

fn mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16) {
    app.handle_mouse_event(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    });
}

fn click(app: &mut App, (column, row): (u16, u16)) {
    mouse(app, MouseEventKind::Down(MouseButton::Left), column, row);
}

/// The info pane drawn alone at the origin, tall enough for the notes block
/// and the attachments under it; the other panes kept out of the way.
fn info_screen(app: &mut App) -> String {
    app.rects.info = Rect::new(0, 0, 70, 60);
    app.rects.sidebar = Rect::new(200, 200, 1, 1);
    app.rects.tasks = Rect::new(200, 200, 1, 1);
    let mut terminal = Terminal::new(TestBackend::new(70, 60)).unwrap();
    terminal
        .draw(|f| {
            let area = f.area();
            let rows = app.get_display_tasks();
            app.render_info(f, area, &rows);
        })
        .unwrap();
    dump(&terminal, 70)
}

fn dump(terminal: &Terminal<TestBackend>, width: usize) -> String {
    terminal
        .backend()
        .buffer()
        .content()
        .chunks(width)
        .map(|row| {
            row.iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Where `needle` is drawn on a screen dump (column of its first char).
fn find(text: &str, needle: &str) -> (u16, u16) {
    for (row, line) in text.lines().enumerate() {
        if let Some(byte) = line.find(needle) {
            let col = line[..byte].chars().count();
            return (u16::try_from(col).unwrap(), u16::try_from(row).unwrap());
        }
    }
    panic!("{needle:?} not drawn:\n{text}");
}

fn selected_item(app: &App) -> Option<InfoItem> {
    app.info
        .state
        .selected()
        .and_then(|i| app.info.items.get(i).cloned())
}

#[test]
fn clicking_attach_file_opens_the_picker_for_the_task() {
    let mut app = task_app(vec![att("a1", "taxi.pdf")], Some("short"), 0);
    app.selected_column = 1;
    let text = info_screen(&mut app);
    click(&mut app, find(&text, "Attach file"));
    assert!(matches!(app.input_mode, InputMode::AttachPrompt));
    assert_eq!(app.selected_column, 2);
    assert_eq!(selected_item(&app), Some(InfoItem::AttachFile));
    assert_eq!(
        app.attach.prompt.as_ref().map(|p| p.parent.clone()),
        Some(AttachParent::Task("t1".to_string()))
    );
}

#[test]
fn clicking_an_attachment_selects_it() {
    let mut app = task_app(
        vec![att("a1", "taxi.pdf"), att("a2", "hotel.png")],
        Some("short"),
        0,
    );
    let text = info_screen(&mut app);
    click(&mut app, find(&text, "hotel.png"));
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert_eq!(selected_item(&app), Some(InfoItem::Attachment(1)));
    assert!(
        !app.has_pending_mutations(),
        "the preview follows by itself"
    );
}

#[test]
fn clicking_the_header_or_elsewhere_only_focuses_the_pane() {
    let mut app = task_app(vec![att("a1", "taxi.pdf")], None, 0);
    app.selected_column = 1;
    let text = info_screen(&mut app);
    click(&mut app, find(&text, "Attachments"));
    assert_eq!(app.selected_column, 2);
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert!(!app.has_pending_mutations());
}

#[test]
fn clicking_attach_file_on_a_sidebar_project_attaches_to_the_project() {
    let mut app = project_app();
    let text = info_screen(&mut app);
    click(&mut app, find(&text, "Attach file"));
    assert!(matches!(app.input_mode, InputMode::AttachPrompt));
    assert_eq!(app.attach.project_focus.as_deref(), Some("p1"));
    assert_eq!(
        app.attach.prompt.as_ref().map(|p| p.parent.clone()),
        Some(AttachParent::Project("p1".to_string()))
    );
}

/// Draw the picker on a 90×20 screen; returns the dump.
fn picker_screen(app: &mut App) -> String {
    let mut terminal = Terminal::new(TestBackend::new(90, 20)).unwrap();
    terminal.draw(|f| app.render_attach_prompt(f)).unwrap();
    dump(&terminal, 90)
}

#[test]
fn a_click_selects_an_entry_and_a_double_click_attaches_it() {
    let dir = receipts();
    let mut app = prompting(&dir);
    assert_eq!(listed(&app), ["old", "Tax-2025.csv", "taxi.pdf"]);
    let text = picker_screen(&mut app);
    let at = find(&text, "taxi.pdf");

    click(&mut app, at);
    assert_eq!(selected(&app).as_deref(), Some("taxi.pdf"));
    assert!(matches!(app.input_mode, InputMode::AttachPrompt));
    assert!(!app.has_pending_mutations());

    click(&mut app, at);
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert_eq!(uploaded(&mut app), Some(dir.path().join("taxi.pdf")));
}

#[test]
fn a_double_click_on_a_folder_opens_it() {
    let dir = receipts();
    let mut app = prompting(&dir);
    let text = picker_screen(&mut app);
    let at = find(&text, "old/");
    click(&mut app, at);
    click(&mut app, at);
    assert!(matches!(app.input_mode, InputMode::AttachPrompt));
    assert_eq!(listed(&app), ["2019.pdf"]);

    // The next click is a fresh single click, not the end of a double one.
    let text = picker_screen(&mut app);
    click(&mut app, find(&text, "2019.pdf"));
    assert!(matches!(app.input_mode, InputMode::AttachPrompt));
    assert!(!app.has_pending_mutations());
}

#[test]
fn clicks_on_different_entries_do_not_pair() {
    let dir = receipts();
    let mut app = prompting(&dir);
    let text = picker_screen(&mut app);
    click(&mut app, find(&text, "taxi.pdf"));
    click(&mut app, find(&text, "Tax-2025.csv"));
    assert_eq!(selected(&app).as_deref(), Some("Tax-2025.csv"));
    assert!(matches!(app.input_mode, InputMode::AttachPrompt));
}

#[test]
fn clicks_below_the_entries_and_on_the_path_are_ignored() {
    let dir = receipts();
    let mut app = prompting(&dir);
    let text = picker_screen(&mut app);
    let (col, row) = find(&text, "taxi.pdf");
    click(&mut app, (col, row + 3));
    click(&mut app, find(&text, "Path:"));
    assert_eq!(selected(&app).as_deref(), Some("old"));
    assert!(matches!(app.input_mode, InputMode::AttachPrompt));
}

#[test]
fn the_wheel_moves_the_picker_selection() {
    let dir = receipts();
    let mut app = prompting(&dir);
    picker_screen(&mut app);
    mouse(&mut app, MouseEventKind::ScrollDown, 10, 10);
    assert_eq!(selected(&app).as_deref(), Some("Tax-2025.csv"));
    mouse(&mut app, MouseEventKind::ScrollUp, 10, 10);
    assert_eq!(selected(&app).as_deref(), Some("old"));
}
