use std::fs;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tempfile::TempDir;

use super::super::tests::{att, project_app, task_app};
use super::*;
use crate::app::InputMode;

fn press(app: &mut App, code: KeyCode) {
    app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, KeyCode::Char(c));
    }
}

/// A Downloads folder holding `a/`, `b/`, `.hidden/` and `notes.txt`.
fn downloads() -> TempDir {
    let dir = TempDir::new().unwrap();
    for folder in ["a", "b", ".hidden"] {
        fs::create_dir(dir.path().join(folder)).unwrap();
    }
    fs::write(dir.path().join("notes.txt"), "x").unwrap();
    dir
}

/// `D` pressed on an attachment called `name`.
fn prompted(dir: &TempDir, name: &str) -> App {
    let mut app = task_app(vec![att("a1", name)], None, 0);
    app.profile.mode = AccountMode::Online;
    app.attach.downloads = Some(dir.path().to_path_buf());
    press(&mut app, KeyCode::Char('D'));
    app
}

fn prompt(app: &App) -> &PathPromptState {
    app.attach.prompt.as_ref().expect("the prompt is open")
}

fn folders(app: &App) -> Vec<&str> {
    let prompt = prompt(app);
    let entries = &prompt.listing.as_ref().unwrap().entries;
    let shown = prompt.matches().into_iter();
    shown.map(|i| entries[i].name.as_str()).collect()
}

/// The path of the queued save.
fn saved_to(app: &mut App) -> PathBuf {
    match app.take_next_mutation() {
        Some(PendingMutation::SaveAttachment(_, attachment, target)) => {
            assert_eq!(attachment.id, "a1");
            target
        }
        _ => panic!("a save must be queued"),
    }
}

#[test]
fn enter_saves_to_downloads_under_the_attachments_name() {
    let dir = downloads();
    let mut app = prompted(&dir, "scan.exe");
    assert!(matches!(app.input_mode, InputMode::AttachPrompt));
    assert_eq!(folders(&app), ["a", "b"], "folders only");
    assert!(!prompt(&app).highlights());

    press(&mut app, KeyCode::Enter);
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert!(app.attach.prompt.is_none());
    assert_eq!(saved_to(&mut app), dir.path().join("scan.exe"));
}

#[test]
fn project_attachments_are_saved_too() {
    let mut app = project_app();
    app.profile.mode = AccountMode::Online;
    app.enter_project_info("p1");
    app.info.state.select(Some(0));
    assert!(app.open_save_prompt());
    assert_eq!(prompt(&app).parent, AttachParent::Project("p1".to_string()));
}

#[test]
fn a_hostile_name_stays_in_the_chosen_folder() {
    let dir = downloads();
    for (name, expected) in [
        ("../../evil.sh", "evil.sh"),
        ("/etc/passwd", "passwd"),
        (".zshrc", "zshrc"),
        ("a\u{1b}]0;x\u{7}b.txt", "ab.txt"),
    ] {
        let mut app = prompted(&dir, name);
        press(&mut app, KeyCode::Enter);
        assert_eq!(saved_to(&mut app), dir.path().join(expected));
    }
}

#[test]
fn a_taken_name_is_offered_with_a_number() {
    let dir = downloads();
    let mut app = prompted(&dir, "notes.txt");
    assert!(prompt(&app).input.ends_with("/notes (2).txt"));
    assert_eq!(folders(&app), ["a", "b"]);

    // Typing the taken name anyway: said, not overwritten.
    let taken = dir.path().join("notes.txt");
    app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_text(&mut app, taken.to_str().unwrap());
    press(&mut app, KeyCode::Enter);
    assert!(prompt(&app).error.as_ref().unwrap().contains("taken"));
    assert!(prompt(&app).input.ends_with("/notes (2).txt"));
    press(&mut app, KeyCode::Enter);
    assert_eq!(saved_to(&mut app), dir.path().join("notes (2).txt"));
}

#[test]
fn browsing_folders_keeps_the_name() {
    let dir = downloads();
    fs::write(dir.path().join("b/scan.pdf"), "x").unwrap();
    let mut app = prompted(&dir, "scan.pdf");
    // The first `↓` lands on the first folder, the next moves.
    press(&mut app, KeyCode::Down);
    assert_eq!(prompt(&app).selected_entry().unwrap().name, "a");
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    assert!(prompt(&app).input.ends_with("/b/scan (2).pdf"));
    assert!(!app.has_pending_mutations(), "opened, not saved");

    press(&mut app, KeyCode::Left);
    assert!(prompt(&app).input.ends_with("/scan.pdf"));
    assert!(!prompt(&app).input.ends_with("/b/scan.pdf"));
    press(&mut app, KeyCode::Enter);
    assert_eq!(saved_to(&mut app), dir.path().join("scan.pdf"));
}

#[test]
fn tab_completes_a_folder_and_a_typed_folder_opens() {
    let dir = downloads();
    let mut app = prompted(&dir, "scan.pdf");
    app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_text(&mut app, &format!("{}/b", dir.path().display()));
    press(&mut app, KeyCode::Tab);
    assert!(prompt(&app).input.ends_with("/b/scan.pdf"));

    app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_text(&mut app, &format!("{}/a", dir.path().display()));
    press(&mut app, KeyCode::Enter);
    assert!(prompt(&app).input.ends_with("/a/scan.pdf"));
    press(&mut app, KeyCode::Enter);
    assert_eq!(saved_to(&mut app), dir.path().join("a/scan.pdf"));
}

#[test]
fn deleting_the_name_does_not_bring_it_back() {
    let dir = downloads();
    let mut app = prompted(&dir, "x");
    press(&mut app, KeyCode::Backspace);
    let folder = prompt(&app).input.clone();
    assert!(folder.ends_with('/'));
    press(&mut app, KeyCode::Backspace);
    let up = &prompt(&app).input;
    assert!(up.ends_with('/') && folder.starts_with(up.as_str()), "{up}");
}

#[test]
fn a_folder_that_is_not_there_or_no_path_is_refused() {
    let dir = downloads();
    for typed in [
        String::new(),
        format!("{}/gone/", dir.path().display()),
        format!("{}/gone/x.pdf", dir.path().display()),
        format!("{}/notes.txt/x.pdf", dir.path().display()),
    ] {
        let mut app = prompted(&dir, "scan.pdf");
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        type_text(&mut app, &typed);
        press(&mut app, KeyCode::Enter);
        assert!(prompt(&app).error.is_some(), "{typed}");
        assert!(!app.has_pending_mutations());
    }
}

#[test]
fn what_cannot_be_saved_says_why() {
    let dir = downloads();
    let mut expired = att("a1", "old.pdf");
    expired.expired_at = Some("2026-01-01T00:00:00Z".to_string());
    let mut large = att("a1", "big.iso");
    large.size = Some(200 * 1024 * 1024);
    for (attachment, mode, words) in [
        (expired, AccountMode::Online, "expired"),
        (large, AccountMode::Online, "too large"),
        (
            att("a1", "a.pdf"),
            AccountMode::Offline,
            "needs a connection",
        ),
    ] {
        let mut app = task_app(vec![attachment], None, 0);
        app.profile.mode = mode;
        app.attach.downloads = Some(dir.path().to_path_buf());
        press(&mut app, KeyCode::Char('D'));
        assert!(app.attach.prompt.is_none());
        let said = app.undo.feedback.clone().unwrap();
        assert!(said.contains(words), "{said}");
    }
}

#[test]
fn a_cached_file_can_be_saved_offline_unless_it_was_edited() {
    let dir = downloads();
    let mut attachment = att("a1", "a.pdf");
    attachment.size = Some(3);
    let mut app = task_app(vec![attachment.clone()], None, 0);
    app.profile.mode = AccountMode::Offline;
    app.attach.downloads = Some(dir.path().to_path_buf());
    let files = super::super::temp::ViewerFiles::new(
        dir.path().join("a"),
        Box::new(|_| panic!("saving opens nothing")),
    );
    app.attach.files = files;
    let written = app
        .attach
        .files
        .write("a1", "a.pdf", "pdf", b"pdf")
        .unwrap();
    press(&mut app, KeyCode::Char('D'));
    assert!(app.attach.prompt.is_some());

    fs::write(written, b"annotated").unwrap();
    assert!(app.cached_file(&attachment).is_none());
}

#[test]
fn d_elsewhere_does_nothing() {
    let mut app = task_app(vec![att("a1", "a.pdf")], None, 1);
    app.profile.mode = AccountMode::Online;
    press(&mut app, KeyCode::Char('D'));
    app.selected_column = 1;
    press(&mut app, KeyCode::Char('D'));
    assert!(app.attach.prompt.is_none() && !app.has_pending_mutations());
}

#[test]
fn the_prompt_and_the_row_say_what_the_keys_do() {
    let dir = downloads();
    let draw = |app: &mut App| {
        let backend = ratatui::backend::TestBackend::new(140, 40);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.ui(f)).unwrap();
        terminal.backend().to_string()
    };
    let mut app = prompted(&dir, "scan.pdf");
    let screen = draw(&mut app);
    for words in ["Save attachment", "Enter save", "scan.pdf"] {
        assert!(screen.contains(words), "{words}: {screen}");
    }
    assert!(!screen.contains("Attach file ─"), "{screen}");
    press(&mut app, KeyCode::Esc);
    assert!(app.attach.prompt.is_none());
    assert!(draw(&mut app).contains("Attachments · D saves"));
}

/// Another account signed in on the profile. The prompt is a form, so it
/// doesn't open, and one that is open keeps its path and saves nothing.
#[test]
fn the_prompt_is_stopped_with_its_window() {
    use crate::app::STOPPED;
    use crate::core::account::SessionLoss;
    let dir = downloads();
    let mut app = prompted(&dir, "scan.pdf");
    let before = prompt(&app).input.clone();
    app.sync.note_session(Some(SessionLoss::OtherAccount));

    for code in [KeyCode::Tab, KeyCode::Right, KeyCode::Left, KeyCode::Enter] {
        app.undo.feedback = None;
        press(&mut app, code);
        assert_eq!(app.undo.feedback.as_deref(), Some(STOPPED), "{code:?}");
        assert_eq!(prompt(&app).input, before);
    }
    assert!(!app.has_pending_mutations());

    press(&mut app, KeyCode::Esc);
    app.undo.feedback = None;
    press(&mut app, KeyCode::Char('D'));
    assert!(app.attach.prompt.is_none());
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert_eq!(app.undo.feedback.as_deref(), Some(STOPPED));
}
