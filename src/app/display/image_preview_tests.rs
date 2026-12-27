use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;
use crate::api::test_server::{client_for, serve_nothing, serve_once, serve_raw, serve_replies};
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
