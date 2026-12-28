use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;
use crate::api::test_server::{client_for, serve_nothing, serve_once, serve_raw, serve_replies};
use crate::app::{InfoItem, InputMode};
use crate::graphics::Protocol;
use crate::models::Task;

const JPEG: &[u8] = include_bytes!("../../../tests/fixtures/preview/progressive.jpg");
const CELL: (u16, u16) = (10, 20);

fn attachment(id: &str, filename: Option<&str>, mime_type: Option<&str>) -> Attachment {
    Attachment {
        id: id.to_string(),
        filename: filename.map(str::to_string),
        file_path: None,
        thumbnail_path: None,
        mime_type: mime_type.map(str::to_string),
        size: None,
        expires_at: None,
        expired_at: None,
    }
}

/// An app in a terminal with images, its cursor on the first attachment.
fn app(attachments: Vec<Attachment>) -> App {
    let task = Task {
        id: "t1".to_string(),
        title: "Task".to_string(),
        is_in_inbox: true,
        attachments,
        ..Default::default()
    };
    let mut app = App::new(vec![], vec![], vec![task], vec![], None);
    app.image_preview.protocol = Some(Protocol::Kitty);
    app.task_list.state.select(Some(0));
    app.selected_column = 2;
    app.update_info_items();
    app
}

fn draw(app: &mut App) -> String {
    let mut terminal = Terminal::new(TestBackend::new(150, 50)).unwrap();
    terminal.draw(|f| app.ui(f)).unwrap();
    terminal.backend().to_string()
}

fn cached(app: &mut App, id: &str) {
    let key = preview_cache_key(id);
    app.image_preview.cache.insert(key, JPEG.to_vec());
}

/// Draw and poll as the event loop does until the preview has settled.
async fn settle(app: &mut App, client: Option<&Arc<Client>>) -> Option<MissingFile> {
    let started = Instant::now();
    let mut missing = None;
    while started.elapsed() < Duration::from_secs(20) {
        draw(app);
        if let Some(file) = app.poll_image_preview(Instant::now(), client, || CELL) {
            missing = Some(file);
        }
        if matches!(
            app.image_preview.progress.stage,
            Stage::Idle | Stage::Ready(_) | Stage::Failed(_)
        ) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    draw(app);
    missing
}

#[test]
fn preview_eligibility_uses_mime_type_or_image_extension() {
    for (filename, mime_type, expected) in [
        (Some("report.pdf"), Some("image/png"), true),
        (Some("photo.WEBP"), None, true),
        (Some("report.pdf"), None, false),
        (None, None, false),
    ] {
        let attachment = attachment("a1", filename, mime_type);
        assert_eq!(is_previewable_image_attachment(&attachment), expected);
    }
}

#[tokio::test]
async fn an_image_is_downloaded_once_and_shown_under_the_list() {
    let mut response = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
    response.extend_from_slice(JPEG);
    let (base, _server) = serve_raw(response).await;
    let (client, _tokens) = client_for(base);
    let client = Arc::new(client);
    let mut app = app(vec![attachment("a1", Some("a.jpg"), None)]);
    settle(&mut app, Some(&client)).await;

    let (fitted, cells) = app.image_on_screen().expect("shown");
    assert_eq!((cells.width, cells.height), fitted.cells);
    let row = draw(&mut app);
    let row = row.lines().position(|l| l.contains("Attach file")).unwrap();
    assert_eq!(usize::from(cells.y), row + 2, "one empty row between");
    assert!(app.image_preview.cache.contains_key("attachment_a1"));

    // Back again without a server: from the cache.
    app.selected_column = 1;
    settle(&mut app, None).await;
    assert!(app.image_on_screen().is_none());
    app.selected_column = 2;
    settle(&mut app, None).await;
    assert!(app.image_on_screen().is_some());
}

#[tokio::test]
async fn without_image_support_nothing_is_fetched_decoded_or_drawn() {
    let mut app = app(vec![attachment("a1", Some("a.jpg"), None)]);
    let with = draw(&mut app);
    app.image_preview.protocol = None;
    cached(&mut app, "a1");
    let later = Instant::now() + Duration::from_secs(60);
    for _ in 0..3 {
        assert_eq!(draw(&mut app), with);
        assert!(app.poll_image_preview(later, None, || CELL).is_none());
        let progress = &app.image_preview.progress;
        assert!(matches!(progress.stage, Stage::Idle) && progress.target.is_none());
    }
}

#[tokio::test]
async fn nothing_is_fetched_while_moving_through_the_list() {
    let (base, _server) = serve_nothing().await;
    let (client, _tokens) = client_for(base);
    let client = Arc::new(client);
    let mut app = app(vec![
        attachment("a1", Some("a.jpg"), None),
        attachment("a2", Some("b.jpg"), None),
        attachment("a3", Some("c.zip"), None),
    ]);
    let start = Instant::now();
    let stage = |app: &mut App, ms: u64| {
        draw(app);
        app.poll_image_preview(start + Duration::from_millis(ms), Some(&client), || CELL);
        match app.image_preview.progress.stage {
            Stage::Idle => "idle",
            Stage::Resting(_) => "resting",
            Stage::Loading(_) => "loading",
            _ => "other",
        }
    };
    assert_eq!(stage(&mut app, 0), "resting");
    assert_eq!(stage(&mut app, 200), "resting");
    app.move_info_selection(1);
    assert_eq!(stage(&mut app, 300), "resting", "the rest starts over");
    assert_eq!(stage(&mut app, 500), "resting");
    assert_eq!(stage(&mut app, 600), "loading");
    app.move_info_selection(1);
    assert_eq!(
        stage(&mut app, 700),
        "idle",
        "stopped; a zip has no preview"
    );
}

#[tokio::test]
async fn a_missing_file_is_reported_once() {
    let (base, _server) = serve_once("404 Not Found", "{}").await;
    let (client, _tokens) = client_for(base);
    let mut app = app(vec![attachment("a1", Some("a.jpg"), None)]);
    let missing = settle(&mut app, Some(&Arc::new(client))).await.unwrap();
    assert_eq!(missing.parent, AttachParent::Task("t1".to_string()));
    assert_eq!(missing.attachment.id, "a1");
    assert!(missing.listed.is_none(), "the server is gone");
    let later = Instant::now() + Duration::from_secs(60);
    assert!(app.poll_image_preview(later, None, || CELL).is_none());
}

/// The parent is looked up by the download's task: the app only learns the
/// answer, and has nothing left to wait for.
#[tokio::test]
async fn a_missing_file_comes_with_what_the_server_lists_now() {
    let replies = vec![
        ("404 Not Found", "{}"),
        (
            "200 OK",
            r#"{"attachments":[{"id":"a2","filename":"b.jpg"}]}"#,
        ),
    ];
    let (base, server) = serve_replies(replies).await;
    let (client, _tokens) = client_for(base);
    let mut app = app(vec![attachment("a1", Some("a.jpg"), None)]);
    let missing = settle(&mut app, Some(&Arc::new(client))).await.unwrap();
    let listed = missing.listed.expect("the server said");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "a2");
    assert!(server.await.unwrap()[1].starts_with("GET /tasks/t1"));
}

#[tokio::test]
async fn what_cannot_be_shown_says_why_and_is_not_fetched() {
    let mut big = attachment("a1", Some("a.png"), None);
    big.size = Some(MAX_PREVIEW_IMAGE_BYTES as i64 + 1);
    let mut app = app(vec![big, attachment("a2", Some("b.png"), None)]);
    settle(&mut app, None).await;
    assert!(draw(&mut app).contains(TOO_LARGE));

    app.move_info_selection(1);
    app.image_preview
        .cache
        .insert(preview_cache_key("a2"), b"not an image".to_vec());
    settle(&mut app, None).await;
    let text = draw(&mut app);
    assert!(text.contains(NOT_LOADED) && !text.contains(TOO_LARGE));
}

/// The very next frame, before anything has looked at the new row.
#[tokio::test]
async fn neither_an_image_nor_a_message_stays_under_another_row() {
    let mut app = app(vec![
        attachment("a1", Some("a.jpg"), None),
        attachment("a2", Some("b.jpg"), None),
    ]);
    cached(&mut app, "a1");
    let key = preview_cache_key("a2");
    app.image_preview.cache.insert(key, b"no image".to_vec());
    settle(&mut app, None).await;
    assert!(app.image_on_screen().is_some());

    app.move_info_selection(1);
    draw(&mut app);
    assert!(app.image_on_screen().is_none());

    settle(&mut app, None).await;
    assert!(draw(&mut app).contains(NOT_LOADED));
    app.move_info_selection(-1);
    assert!(!draw(&mut app).contains(NOT_LOADED));
}

#[tokio::test]
async fn an_expired_attachment_has_no_preview() {
    let mut expired = attachment("a1", Some("a.jpg"), None);
    expired.expired_at = Some("2026-01-01T00:00:00Z".to_string());
    let mut app = app(vec![expired]);
    cached(&mut app, "a1");
    settle(&mut app, None).await;
    assert!(app.image_on_screen().is_none());
}

#[tokio::test]
async fn an_overlay_over_the_image_hides_it_and_leaves_no_marks() {
    let mut app = app(vec![attachment("a1", Some("a.jpg"), None)]);
    cached(&mut app, "a1");
    settle(&mut app, None).await;
    assert!(app.image_on_screen().is_some());
    assert!(!draw(&mut app).contains(MARK));

    app.show_help = true;
    assert!(!draw(&mut app).contains(MARK));
    assert!(app.image_on_screen().is_none(), "covered");
    app.show_help = false;
    draw(&mut app);
    assert!(app.image_on_screen().is_some(), "back without a new decode");
}

#[test]
fn an_image_needs_a_few_empty_rows() {
    let pane = Rect::new(2, 1, 20, 8);
    let mut buf = Buffer::empty(Rect::new(0, 0, 30, 10));
    assert_eq!(free_space(&buf, pane), Some(Rect::new(2, 2, 20, 7)));
    buf.set_string(2, 4, "text", Style::default());
    assert_eq!(free_space(&buf, pane), Some(Rect::new(2, 6, 20, 3)));
    buf.set_string(21, 5, "x", Style::default());
    assert_eq!(free_space(&buf, pane), None);
    assert_eq!(free_space(&buf, Rect::new(2, 1, 5, 4)), None, "too narrow");
}

fn draw_at(app: &mut App, (width, height): (u16, u16)) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| app.ui(f)).unwrap();
    let screen = terminal.backend().to_string();
    screen.lines().map(str::to_string).collect()
}

/// `app` with notes of so many lines.
fn with_notes(lines: usize) -> App {
    let mut app = app(vec![
        attachment("a1", Some("a.jpg"), None),
        attachment("a2", Some("b.jpg"), None),
    ]);
    let notes: Vec<String> = (1..=lines).map(|n| format!("note {n}.")).collect();
    app.data.tasks[0].notes = (lines > 0).then(|| notes.join("\n"));
    app.update_info_items();
    app.selected_column = 2;
    app
}

const NORMAL: [(u16, u16); 2] = [(80, 24), (120, 40)];
const SMALL: (u16, u16) = (60, 14);

/// The rows with this text, from the top.
fn rows_of(screen: &[String], text: &str) -> Vec<u16> {
    let rows = (0u16..).zip(screen);
    let found = rows.filter(|(_, line)| line.contains(text));
    found.map(|(row, _)| row).collect()
}

#[test]
fn short_notes_take_only_their_own_rows() {
    for size in NORMAL {
        let mut app = with_notes(2);
        let screen = draw_at(&mut app, size);
        let notes = rows_of(&screen, "note ");
        assert_eq!(notes.len(), 2, "{size:?}");
        // A divider between them.
        assert_eq!(rows_of(&screen, "Attachments"), [notes[1] + 2], "{size:?}");
        let list = app.rects.info_attachments.area;
        assert_eq!(list.y, notes[1] + 2, "clicks follow");
        assert!(!screen.iter().any(|line| line.contains("more")));
    }

    let room = |lines| {
        let mut app = with_notes(lines);
        draw_at(&mut app, (120, 40));
        app.image_preview.progress.space.map(|space| space.height)
    };
    let (none, short, long) = (room(0).unwrap(), room(2).unwrap(), room(60));
    assert_eq!(none - short, 4, "two notes, their header and a divider");
    assert_eq!(long, None);

    // The list has room there now, but an image doesn't yet.
    let mut app = with_notes(2);
    draw_at(&mut app, (80, 24));
    assert!(app.rects.info_attachments.area.height > 0);
    assert_eq!(app.image_preview.progress.space, None);
}

#[test]
fn a_long_line_of_notes_takes_the_rows_it_wraps_to() {
    let mut app = with_notes(1);
    app.data.tasks[0].notes = Some("word ".repeat(20));
    let screen = draw_at(&mut app, (120, 40));
    let notes = rows_of(&screen, "word");
    assert!(notes.len() > 2, "{notes:?}");
    assert_eq!(
        rows_of(&screen, "Attachments"),
        [notes[0] + notes.len() as u16 + 1]
    );
}

/// As before short ones shrank: 19 rows under the header, then scrolling.
#[test]
fn long_notes_keep_their_height_and_scroll() {
    for lines in [19, 20, 21, 60] {
        let mut app = with_notes(lines);
        let screen = draw_at(&mut app, (120, 40));
        let notes = rows_of(&screen, "note ");
        assert_eq!(notes.len(), 19, "{lines}");
        assert_eq!(app.rects.info_attachments.area.y, notes[18] + 2);
        let hidden = u16::try_from(lines).unwrap() - 19;
        assert_eq!(app.info.notes_max_scroll, Some(hidden));
        assert_eq!(rows_of(&screen, "▼ more").len(), usize::from(hidden > 0));

        app.info.notes_scroll = 99;
        let screen = draw_at(&mut app, (120, 40));
        assert_eq!(app.info.notes_scroll, hidden);
        let first = format!("note {}.", hidden + 1);
        assert_eq!(rows_of(&screen, &first), [notes[0]]);
        assert_eq!(app.rects.info_attachments.area.y, notes[18] + 2);
    }
}

#[test]
fn notes_and_images_never_break_a_small_window() {
    for lines in [0, 2, 60] {
        for size in [SMALL, (30, 8), (10, 3)] {
            let mut app = with_notes(lines);
            draw_at(&mut app, size);
            assert_eq!(
                app.image_preview.progress.space, None,
                "{lines} at {size:?}"
            );
        }
    }
    let mut app = with_notes(60);
    let screen = draw_at(&mut app, (80, 24));
    assert!(!rows_of(&screen, "note 1.").is_empty());
    assert_eq!(app.rects.info_attachments.area.height, 0, "no room left");
}

/// Nothing needs the room there: the row to attach a file stays put.
#[test]
fn a_task_without_attachments_keeps_the_height_of_its_notes() {
    let row = |lines| {
        let mut app = with_notes(lines);
        app.data.tasks[0].attachments.clear();
        app.update_info_items();
        let screen = draw_at(&mut app, (120, 40));
        let area = app.rects.info_attachments.area;
        (rows_of(&screen, "Attachments"), area)
    };
    assert_eq!(row(2), row(60));
}

/// Every line of long notes can be scrolled to, and no further, in a window of
/// any size; the rows below stay where the mouse finds them.
#[test]
fn notes_scroll_to_their_last_line() {
    type Line = fn(usize) -> String;
    // Rows each, with the pane 120 columns leave: plain, wrapped, wide.
    let kinds: [(Line, usize); 3] = [
        (|n| format!("note {n}."), 1),
        (
            |n| format!("{n} {} end{n}.", "word ".repeat(7).trim_end()),
            2,
        ),
        (
            |n| format!("{n} {} end{n}.", "会議 ".repeat(6).trim_end()),
            2,
        ),
    ];
    for (line, rows) in kinds {
        for lines in [18, 19, 20, 21, 60] {
            for attachments in [true, false] {
                for size in [(120, 40), (120, 30), (120, 24), (120, 18)] {
                    let context = format!("{}, {lines}, {attachments}, {size:?}", line(1));
                    let mut app = with_notes(1);
                    let text: Vec<String> = (1..=lines).map(line).collect();
                    app.data.tasks[0].notes = Some(text.join("\n"));
                    if !attachments {
                        app.data.tasks[0].attachments.clear();
                    }
                    app.update_info_items();
                    app.info.state.select(Some(0));

                    let top = draw_at(&mut app, size);
                    let list = app.rects.info_attachments.area;
                    let header = rows_of(&top, "││Notes")[0];
                    let drawn = usize::from(list.y - header - 2);
                    let hidden = (lines * rows).saturating_sub(drawn);
                    assert_eq!(
                        rows_of(&top, "▼ more").len(),
                        usize::from(hidden > 0),
                        "{context}"
                    );

                    // One row for each key, then on to the row below.
                    for _ in 0..hidden {
                        assert_eq!(app.info.state.selected(), Some(0), "{context}");
                        app.move_info_selection(1);
                    }
                    let end = draw_at(&mut app, size);
                    assert_eq!(usize::from(app.info.notes_scroll), hidden, "{context}");
                    let last = line(lines);
                    let last = last.rsplit(' ').next().unwrap();
                    let last = rows_of(&end, last);
                    let bottom = header + u16::try_from(drawn.min(lines * rows)).unwrap();
                    assert_eq!(last, [bottom], "{context}");
                    assert!(rows_of(&end, "▼").is_empty(), "{context}");
                    assert_eq!(app.rects.info_attachments.area, list, "{context}");
                    app.move_info_selection(1);
                    assert_eq!(app.info.state.selected(), Some(1), "{context}");
                }
            }
        }
    }
}

/// A larger window shows more, so the scroll position goes back with it.
#[test]
fn notes_scrolled_to_the_end_stay_there_when_the_window_grows() {
    let mut app = with_notes(21);
    draw_at(&mut app, (120, 24));
    app.info.notes_scroll = u16::MAX;
    let small = draw_at(&mut app, (120, 24));
    let before = app.info.notes_scroll;
    let large = draw_at(&mut app, (120, 40));
    assert!(app.info.notes_scroll < before);
    for screen in [small, large] {
        assert_eq!(rows_of(&screen, "note 21.").len(), 1);
    }
}

/// With no row for them there is nothing to scroll through unseen.
#[test]
fn notes_without_a_row_do_not_hold_the_cursor() {
    let mut app = with_notes(60);
    draw_at(&mut app, (60, 10));
    app.info.state.select(Some(0));
    app.move_info_selection(1);
    assert_eq!(app.info.state.selected(), Some(1));
}

/// Scrolled to the end, the notes still open in the editor whole, closing it
/// comes back to the same rows, and a click lands on the row drawn there.
#[test]
fn the_editor_and_the_mouse_agree_with_scrolled_notes() {
    use ratatui::crossterm::event::{
        KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    for size in [(120, 45), (120, 24)] {
        let mut app = with_notes(21);
        app.info.state.select(Some(0));
        draw_at(&mut app, size);
        app.info.notes_scroll = u16::MAX;
        let before = draw_at(&mut app, size);

        app.handle_key(KeyCode::Enter.into());
        assert!(matches!(app.input_mode, InputMode::EditingNotes));
        let editing: String = app
            .info
            .notes_state
            .lines
            .flatten(&Some('\n'))
            .iter()
            .collect();
        assert_eq!(Some(&editing), app.data.tasks[0].notes.as_ref());
        draw_at(&mut app, size);
        app.handle_key(KeyCode::Esc.into());
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert_eq!(draw_at(&mut app, size), before);

        // The small window has no row left for the list.
        let row = rows_of(&before, "Attach file").first().copied();
        assert_eq!(row.is_some(), size.1 == 45);
        let Some(row) = row else { continue };
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: app.rects.info_attachments.area.x + 3,
            row,
            modifiers: KeyModifiers::NONE,
        });
        let at = app.info.state.selected().unwrap();
        assert_eq!(app.info.items[at], InfoItem::AttachFile, "{size:?}");
    }
}

/// Another account signed in on the profile, before the download began or
/// while it ran: what comes with the old sign-in is neither shown nor kept.
#[tokio::test]
async fn a_window_replaced_by_another_account_takes_no_image() {
    for switched_while_loading in [false, true] {
        let dir = tempfile::TempDir::new().unwrap();
        let owned_by = |owner: &str| {
            let text = serde_json::json!({"owner": owner}).to_string();
            std::fs::write(dir.path().join("sync_state.json"), text).unwrap();
        };
        owned_by("ann");
        let store = crate::store::Store::new_at(dir.path().to_path_buf()).unwrap();
        let mut response = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
        response.extend_from_slice(JPEG);
        let (base, _server) = serve_raw(response).await;
        let (client, _tokens) = client_for(base);
        let client = Arc::new(client);
        let mut app = app(vec![attachment("a1", Some("a.jpg"), None)]);
        app.sync.store_guard = Some(store.guard().clone());
        draw(&mut app);
        // Not drawn again: the notice of a stopped window leaves no room.
        let poll = |app: &mut App| {
            assert!(
                app.poll_image_preview(Instant::now(), Some(&client), || CELL)
                    .is_none()
            );
        };
        poll(&mut app);
        while switched_while_loading
            && !matches!(app.image_preview.progress.stage, Stage::Loading(_))
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
            poll(&mut app);
        }
        owned_by("bob");
        if !switched_while_loading {
            app.sync.look_at_owner();
        }

        let started = Instant::now();
        while !matches!(app.image_preview.progress.stage, Stage::Failed(None)) {
            assert!(started.elapsed() < Duration::from_secs(20));
            assert!(!matches!(app.image_preview.progress.stage, Stage::Decoding));
            tokio::time::sleep(Duration::from_millis(5)).await;
            poll(&mut app);
            let loading = matches!(app.image_preview.progress.stage, Stage::Loading(_));
            assert!(switched_while_loading || !loading, "nothing is asked for");
        }
        assert!(app.sync.is_stopped());
        assert!(!app.image_preview.cache.contains_key("attachment_a1"));
    }
}
