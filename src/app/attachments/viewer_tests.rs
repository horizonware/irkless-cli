//! Opening attachments (`att-viewers`) through `handle_key` and the
//! dispatcher: refusals, the text viewer, the system viewer (with an
//! injected opener, so no real viewer ever starts).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tempfile::TempDir;

use super::temp::ViewerFiles;
use super::tests::{att, task_app};
use crate::app::{AccountMode, App, InputMode, PendingMutation};
use crate::core::keymap::{BINDINGS, Mode as KeyMode};
use crate::models::Attachment;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// The info pane on its one attachment row (no notes: row 0 is the file).
fn app_on(attachment: Attachment) -> App {
    task_app(vec![attachment], None, 0)
}

/// Swap in temp files rooted in `root` whose opener records each path.
fn record_opens(app: &mut App, root: &TempDir) -> Arc<Mutex<Vec<PathBuf>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    app.attach.files = ViewerFiles::new(
        root.path().to_path_buf(),
        Box::new(move |p| {
            sink.lock().unwrap().push(p.to_path_buf());
            Ok(())
        }),
    );
    seen
}

fn feedback(app: &App) -> &str {
    app.undo.feedback.as_deref().unwrap_or("")
}

fn text_viewer(lines: usize) -> App {
    let mut app = app_on(att("a1", "log.txt"));
    let text = (1..=lines)
        .map(|n| format!("line {n}\n"))
        .collect::<String>();
    app.show_fetched_attachment(&att("a1", "log.txt"), Some(text.as_bytes()));
    assert!(matches!(app.input_mode, InputMode::AttachmentViewer));
    app.attach.viewer.as_mut().unwrap().layout(80, 10);
    app
}

fn top(app: &App) -> usize {
    app.attach.viewer.as_ref().unwrap().top()
}

#[test]
fn enter_on_a_blocked_type_refuses_without_downloading() {
    for (name, want) in [
        ("setup.app", "Can't open this type (.app)"),
        ("x.pdf.command", "Can't open this type (.command)"),
        ("page.HTML", "Can't open this type (.html)"),
        (
            "README",
            "Can't open this type: README has no file extension",
        ),
    ] {
        let mut app = app_on(att("a1", name));
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(feedback(&app), want, "{name}");
        assert!(app.take_next_mutation().is_none(), "{name}");
        assert!(matches!(app.input_mode, InputMode::Normal));
    }
}

#[test]
fn enter_on_an_expired_stub_never_downloads() {
    let mut stub = att("a1", "scan.pdf");
    stub.expired_at = Some("2026-01-01T00:00:00Z".to_string());
    let mut app = app_on(stub);
    app.handle_key(key(KeyCode::Enter));
    assert!(feedback(&app).contains("expired"), "{}", feedback(&app));
    assert!(app.take_next_mutation().is_none());
}

#[test]
fn enter_on_an_openable_type_queues_the_download() {
    let mut app = app_on(att("a1", "scan.pdf"));
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(feedback(&app), "Opening scan.pdf…");
    assert!(matches!(
        app.take_next_mutation(),
        Some(PendingMutation::OpenAttachment(_, a)) if a.id == "a1"
    ));
    assert!(
        PendingMutation::OpenAttachment(
            crate::core::attachments::AttachParent::Task("t1".into()),
            att("a1", "scan.pdf")
        )
        .is_read()
    );
}

#[test]
fn offline_without_the_bytes_says_a_connection_is_needed() {
    let mut app = app_on(att("a1", "notes.md"));
    app.profile.mode = AccountMode::Offline;
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(feedback(&app), "Opening attachments needs a connection");
    assert!(app.take_next_mutation().is_none());
}

#[test]
fn a_text_file_opens_in_the_viewer_and_q_or_esc_closes_it() {
    let mut app = text_viewer(3);
    assert_eq!(app.keymap_mode(), KeyMode::AttachmentViewer);
    assert_eq!(app.attach.viewer.as_ref().unwrap().title, "log.txt");
    app.handle_key(key(KeyCode::Char('q')));
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert!(app.attach.viewer.is_none());

    let mut app = text_viewer(3);
    app.handle_key(key(KeyCode::Esc));
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert!(app.attach.viewer.is_none());
}

#[test]
fn scrolling_stays_within_the_text() {
    // 20 lines + the trailing empty one = 21 rows; a 10-row page.
    let mut app = text_viewer(20);
    app.handle_key(key(KeyCode::Char('k')));
    assert_eq!(top(&app), 0, "no scrolling above the top");
    app.handle_key(key(KeyCode::Char('j')));
    app.handle_key(key(KeyCode::Down));
    assert_eq!(top(&app), 2);
    app.handle_key(key(KeyCode::PageDown));
    assert_eq!(top(&app), 11, "a page is the height less one, clamped");
    app.handle_key(key(KeyCode::PageDown));
    assert_eq!(top(&app), 11, "the last page stays full");
    app.handle_key(key(KeyCode::Char('g')));
    assert_eq!(top(&app), 0);
    app.handle_key(key(KeyCode::Char('G')));
    assert_eq!(top(&app), 11);
    app.handle_key(key(KeyCode::PageUp));
    assert_eq!(top(&app), 2);
    app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
    assert_eq!(top(&app), 6);
    app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert_eq!(top(&app), 2);
    app.scroll_attachment_viewer(-100);
    assert_eq!(top(&app), 0);

    // A file shorter than the page never scrolls.
    let mut app = text_viewer(2);
    app.handle_key(key(KeyCode::Char('G')));
    assert_eq!(top(&app), 0);
}

#[test]
fn a_resize_keeps_the_top_row_in_range() {
    let mut app = text_viewer(20);
    app.handle_key(key(KeyCode::Char('G')));
    let viewer = app.attach.viewer.as_mut().unwrap();
    viewer.layout(80, 30);
    assert_eq!(viewer.top(), 0);
    assert_eq!(viewer.visible().len(), 21);
}

#[test]
fn other_keys_and_pastes_do_nothing_in_the_viewer() {
    let mut app = text_viewer(20);
    for c in ['n', 'd', 'x', 'e', '?'] {
        app.handle_key(key(KeyCode::Char(c)));
    }
    app.handle_key(key(KeyCode::Backspace));
    app.handle_paste("pasted\ntext");
    assert!(matches!(app.input_mode, InputMode::AttachmentViewer));
    assert!(app.take_next_mutation().is_none());
    assert_eq!(top(&app), 0);
    assert!(!app.show_help);
}

#[test]
fn bytes_that_are_not_utf8_text_are_refused() {
    let mut app = app_on(att("a1", "data.csv"));
    app.show_fetched_attachment(&att("a1", "data.csv"), Some(&[0xff, 0xfe, 0x00]));
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert_eq!(feedback(&app), "Can't show data.csv: it isn't UTF-8 text");
}

#[test]
fn system_types_are_written_privately_and_handed_to_the_opener() {
    let root = TempDir::new().unwrap();
    let mut app = app_on(att("a1", "../Q3.pdf"));
    let seen = record_opens(&mut app, &root);
    app.show_fetched_attachment(&att("a1", "../Q3.pdf"), Some(b"%PDF-1.7"));
    let opened = seen.lock().unwrap().clone();
    assert_eq!(opened.len(), 1);
    assert!(opened[0].starts_with(root.path()));
    assert_eq!(opened[0].file_name().unwrap(), "Q3.pdf");
    assert_eq!(std::fs::read(&opened[0]).unwrap(), b"%PDF-1.7");
    assert_eq!(feedback(&app), "Opened ../Q3.pdf in the system viewer");

    // Reopening uses the written file: no second write, no download.
    app.show_fetched_attachment(&att("a1", "../Q3.pdf"), None);
    assert_eq!(seen.lock().unwrap().len(), 2);
    assert_eq!(seen.lock().unwrap()[1], opened[0]);
    assert!(matches!(app.input_mode, InputMode::Normal));
}

#[test]
fn an_opener_failure_is_reported() {
    // The test build's default opener refuses, as a missing `open` would.
    let root = TempDir::new().unwrap();
    let mut app = app_on(att("a1", "a.mp3"));
    app.attach.files = ViewerFiles::new(
        root.path().to_path_buf(),
        Box::new(|_| Err(std::io::Error::other("no handler"))),
    );
    app.show_fetched_attachment(&att("a1", "a.mp3"), Some(b"ID3"));
    assert_eq!(feedback(&app), "Couldn't open a.mp3: no handler");
}

#[test]
fn control_characters_in_the_name_never_reach_the_screen() {
    let mut app = app_on(att("a1", "x\u{1b}]0;pwned\u{7}.txt"));
    app.show_fetched_attachment(&att("a1", "x\u{1b}]0;pwned\u{7}.txt"), Some(b"hi"));
    let title = &app.attach.viewer.as_ref().unwrap().title;
    assert_eq!(title, "x.txt");
}

#[test]
fn the_keymap_documents_the_viewer() {
    let in_mode = |mode: KeyMode, label: &str| {
        BINDINGS
            .iter()
            .any(|b| b.applies_to(mode) && b.label() == label)
    };
    for label in [
        "j / k",
        "PgDn / PgUp",
        "g / G",
        "Esc / q",
        "Ctrl+D",
        "Ctrl+U",
    ] {
        assert!(in_mode(KeyMode::AttachmentViewer, label), "{label}");
    }
    assert!(BINDINGS.iter().any(|b| b.applies_to(KeyMode::Normal)
        && b.label() == "Enter"
        && b.desc.contains("open the attachment")));
}

#[test]
fn a_file_over_the_system_cap_is_refused_before_downloading() {
    let mut big = att("a1", "film.mov");
    big.size = Some(101 * 1024 * 1024);
    let mut app = app_on(big);
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(
        feedback(&app),
        "film.mov is too large to open (over 100 MiB)"
    );
    assert!(app.take_next_mutation().is_none());

    // A large text file is fine: only its first 1 MiB is ever read.
    let mut log = att("a2", "huge.log");
    log.size = Some(2 * 1024 * 1024 * 1024);
    let mut app = app_on(log);
    app.handle_key(key(KeyCode::Enter));
    assert!(app.take_next_mutation().is_some());
    assert_eq!(
        super::viewer::download_limit(&att("a2", "huge.log")),
        crate::api::DownloadLimit::Truncate(crate::core::attachment_open::TEXT_CAP_BYTES + 4)
    );
    assert_eq!(
        super::viewer::download_limit(&att("a1", "film.mov")),
        crate::api::DownloadLimit::Refuse(crate::core::attachment_open::SYSTEM_CAP_BYTES)
    );
}

#[test]
fn a_download_is_announced_once_before_it_runs() {
    let mut app = app_on(att("a1", "plan.md"));
    assert!(app.announce_download(&att("a1", "plan.md")));
    assert_eq!(feedback(&app), "Opening plan.md…");
    assert!(
        !app.announce_download(&att("a1", "plan.md")),
        "then it runs"
    );
    assert!(
        app.announce_download(&att("a1", "plan.md")),
        "a reopen announces again"
    );
}

#[test]
fn a_text_file_landing_under_another_modal_does_not_take_over() {
    let mut app = app_on(att("a1", "notes.md"));
    app.input_mode = InputMode::EditingNotes;
    app.show_fetched_attachment(&att("a1", "notes.md"), Some(b"hello"));
    assert!(matches!(app.input_mode, InputMode::EditingNotes));
    assert!(app.attach.viewer.is_none());
    assert_eq!(
        feedback(&app),
        "notes.md is ready: press Enter on it again to read it"
    );
}

#[test]
fn a_viewer_narrower_than_a_character_still_shows_every_character() {
    let text = "\u{8CB7}\u{301}\u{3044} e\u{301}x\n\n\u{1F468}\u{200D}\u{1F469}";
    let doc = crate::core::attachment_open::prepare_text(text.as_bytes()).unwrap();
    for width in 1..=4 {
        let mut viewer = super::viewer::ViewerState::new("a.txt", doc.clone());
        viewer.layout(width, 50);
        assert_eq!(viewer.visible().concat(), text.replace('\n', ""));
        let accent = |row: &String| row.starts_with('\u{301}');
        assert!(!viewer.visible().iter().any(accent), "width {width}");
    }
}
