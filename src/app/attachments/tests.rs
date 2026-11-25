//! Key paths and rendering of the attachment UI, through `handle_key`.

use ratatui::{
    Terminal,
    backend::TestBackend,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
};
use tempfile::TempDir;

use super::browser::display_dir;
use crate::app::{
    App, DeleteTarget, InfoItem, InputMode, PendingMutation, ProfileUiState, SidebarItem,
    SyncStatus,
};
use crate::core::attachments::AttachParent;
use crate::core::keymap::{BINDINGS, Mode as KeyMode};
use crate::core::workspace::WorkspaceData;
use crate::models::{Attachment, Project, Task};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

pub(super) fn att(id: &str, name: &str) -> Attachment {
    Attachment {
        id: id.to_string(),
        filename: Some(name.to_string()),
        file_path: None,
        thumbnail_path: None,
        mime_type: None,
        size: None,
        expires_at: None,
        expired_at: None,
    }
}

fn task(attachments: Vec<Attachment>, notes: Option<&str>) -> Task {
    Task {
        id: "t1".to_string(),
        title: "Expenses".to_string(),
        is_in_inbox: true,
        notes: notes.map(str::to_string),
        attachments,
        ..Task::default()
    }
}

/// Focus on the info pane of the only task, cursor on `row`.
pub(super) fn task_app(attachments: Vec<Attachment>, notes: Option<&str>, row: usize) -> App {
    let mut app = App::new(vec![], vec![], vec![task(attachments, notes)], vec![], None);
    app.task_list.state.select(Some(0));
    app.selected_column = 2;
    app.update_info_items();
    app.info.state.select(Some(row));
    app
}

pub(super) fn project_app() -> App {
    let project = Project {
        id: "p1".to_string(),
        name: "Offsite".to_string(),
        attachments: vec![att("a9", "venue.png")],
        ..Project::default()
    };
    let mut app = App::new(vec![], vec![project], vec![], vec![], None);
    app.sidebar.index = app
        .sidebar
        .items
        .iter()
        .position(|i| matches!(i, SidebarItem::Project(id) if id == "p1"))
        .expect("project row");
    app.selected_column = 0;
    app
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        app.handle_key(key(KeyCode::Char(c)));
    }
}

fn screen(app: &mut App) -> String {
    let mut terminal = Terminal::new(TestBackend::new(70, 40)).unwrap();
    terminal
        .draw(|f| {
            let area = f.area();
            app.render_info(f, area);
        })
        .unwrap();
    terminal
        .backend()
        .buffer()
        .content()
        .chunks(70)
        .map(|row| {
            row.iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// ── Info pane rows ───────────────────────────────────────────────────────

#[test]
fn a_task_pane_lists_its_attachments_then_the_attach_row() {
    let app = task_app(vec![att("a1", "taxi.pdf")], None, 0);
    assert_eq!(
        app.info.items,
        vec![InfoItem::Attachment(0), InfoItem::AttachFile]
    );
}

#[test]
fn the_attach_row_shows_even_without_attachments() {
    let mut app = task_app(vec![], None, 0);
    assert_eq!(app.info.items, vec![InfoItem::AttachFile]);
    assert!(screen(&mut app).contains("Attach file"));
}

#[test]
fn moving_down_leaves_short_notes_for_the_rows_below() {
    let mut app = task_app(vec![att("a1", "taxi.pdf")], Some("note"), 0);
    app.info.notes_max_scroll = Some(0);
    app.handle_key(key(KeyCode::Char('j')));
    assert_eq!(
        app.info.items[app.info.state.selected().unwrap()],
        InfoItem::Attachment(0)
    );
    app.handle_key(key(KeyCode::Char('j')));
    assert_eq!(
        app.info.items[app.info.state.selected().unwrap()],
        InfoItem::AttachFile
    );
    app.handle_key(key(KeyCode::Char('k')));
    app.handle_key(key(KeyCode::Char('k')));
    assert_eq!(
        app.info.items[app.info.state.selected().unwrap()],
        InfoItem::Notes
    );
}

#[test]
fn the_pane_draws_the_attachment_rows() {
    let mut app = task_app(vec![att("a1", "taxi.pdf")], None, 0);
    let text = screen(&mut app);
    assert!(text.contains("taxi.pdf"), "{text}");
    assert!(text.contains("Attach file"), "{text}");
}

// ── Attach prompt ────────────────────────────────────────────────────────

#[test]
fn enter_on_the_attach_row_opens_the_prompt_for_the_task() {
    let mut app = task_app(vec![], None, 0);
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(app.input_mode, InputMode::AttachPrompt));
    assert_eq!(
        app.attach.prompt.as_ref().map(|p| p.parent.clone()),
        Some(AttachParent::Task("t1".to_string()))
    );
}

#[test]
fn offline_the_prompt_does_not_open_and_nothing_is_queued() {
    let mut app = App::new_with_profile(
        WorkspaceData {
            tasks: vec![task(vec![], None)],
            ..WorkspaceData::default()
        },
        None,
        ProfileUiState::mock(),
        SyncStatus::Offline,
    );
    app.task_list.state.select(Some(0));
    app.selected_column = 2;
    app.update_info_items();
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert!(app.undo.feedback.as_deref().unwrap().contains("connection"));
    assert!(!app.has_pending_mutations());
}

/// The picker open on the task, starting in `dir` (as the last folder used).
pub(super) fn prompting(dir: &TempDir) -> App {
    let mut app = task_app(vec![], None, 0);
    app.attach.last_dir = Some(display_dir(dir.path(), dirs::home_dir().as_deref()));
    app.handle_key(key(KeyCode::Enter));
    app
}

fn input(app: &App) -> String {
    app.attach.prompt.as_ref().unwrap().input.clone()
}

/// The names the list shows, in order.
pub(super) fn listed(app: &App) -> Vec<String> {
    let prompt = app.attach.prompt.as_ref().unwrap();
    let listing = prompt.listing.as_ref().unwrap();
    prompt
        .matches()
        .iter()
        .map(|&i| listing.entries[i].name.clone())
        .collect()
}

pub(super) fn selected(app: &App) -> Option<String> {
    let prompt = app.attach.prompt.as_ref().unwrap();
    prompt.selected_entry().map(|e| e.name.clone())
}

/// `old/`, `Tax-2025.csv`, `taxi.pdf`, `.hidden` (the spec's receipts).
pub(super) fn receipts() -> TempDir {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir(dir.path().join("old")).unwrap();
    std::fs::write(dir.path().join("old/2019.pdf"), b"x").unwrap();
    std::fs::write(dir.path().join("taxi.pdf"), b"pdf").unwrap();
    std::fs::write(dir.path().join("Tax-2025.csv"), b"x").unwrap();
    std::fs::write(dir.path().join(".hidden"), b"x").unwrap();
    dir
}

fn shown(dir: &TempDir, rest: &str) -> String {
    format!(
        "{}{rest}",
        display_dir(dir.path(), dirs::home_dir().as_deref())
    )
}

pub(super) fn uploaded(app: &mut App) -> Option<std::path::PathBuf> {
    match app.take_next_mutation() {
        Some(PendingMutation::UploadAttachment(_, path)) => Some(path),
        _ => None,
    }
}

#[test]
fn a_quoted_dropped_path_queues_the_upload_for_the_parent() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("my taxi.pdf");
    std::fs::write(&file, b"pdf").unwrap();
    let mut app = prompting(&dir);

    type_text(&mut app, &format!("\"{}\"", file.display()));
    app.handle_key(key(KeyCode::Enter));

    assert!(matches!(app.input_mode, InputMode::Normal));
    match app.take_next_mutation() {
        Some(PendingMutation::UploadAttachment(parent, path)) => {
            assert_eq!(parent, AttachParent::Task("t1".to_string()));
            assert_eq!(path, file);
        }
        _ => panic!("UploadAttachment not queued"),
    }
}

#[test]
fn a_missing_file_keeps_the_prompt_open_with_an_error() {
    let dir = TempDir::new().unwrap();
    let mut app = prompting(&dir);
    type_text(&mut app, &format!("{}/nope.pdf", dir.path().display()));
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(app.input_mode, InputMode::AttachPrompt));
    assert_eq!(
        app.attach.prompt.as_ref().and_then(|p| p.error.as_deref()),
        Some("No such file")
    );
    assert!(!app.has_pending_mutations());
}

#[test]
fn a_file_over_the_cap_is_refused_in_the_prompt() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("big.bin");
    std::fs::File::create(&file)
        .unwrap()
        .set_len(101 * 1024 * 1024)
        .unwrap();
    let mut app = prompting(&dir);
    type_text(&mut app, &file.display().to_string());
    app.handle_key(key(KeyCode::Enter));
    let error = app.attach.prompt.as_ref().and_then(|p| p.error.clone());
    assert!(error.unwrap().contains("100 MiB"));
    assert!(!app.has_pending_mutations(), "nothing is sent");
}

#[test]
fn a_big_file_picked_from_the_list_is_refused_until_the_selection_moves() {
    let dir = TempDir::new().unwrap();
    std::fs::File::create(dir.path().join("big.bin"))
        .unwrap()
        .set_len(101 * 1024 * 1024)
        .unwrap();
    std::fs::write(dir.path().join("small.txt"), b"x").unwrap();
    let mut app = prompting(&dir);
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(app.input_mode, InputMode::AttachPrompt));
    assert!(!app.has_pending_mutations(), "nothing is sent");
    let error = app.attach.prompt.as_ref().and_then(|p| p.error.clone());
    assert!(error.unwrap().contains("100 MiB"));
    app.handle_key(key(KeyCode::Down));
    assert!(app.attach.prompt.as_ref().unwrap().error.is_none());
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(uploaded(&mut app), Some(dir.path().join("small.txt")));
}

#[test]
fn tab_completes_the_path_and_esc_cancels() {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("receipt.pdf"), b"x").unwrap();
    let mut app = prompting(&dir);
    type_text(&mut app, &format!("{}/rec", dir.path().display()));
    app.handle_key(key(KeyCode::Tab));
    assert_eq!(
        app.attach.prompt.as_ref().unwrap().input,
        format!("{}/receipt.pdf", dir.path().display())
    );
    app.handle_key(key(KeyCode::Esc));
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert!(app.attach.prompt.is_none());
    assert!(!app.has_pending_mutations());
}

#[test]
fn an_empty_entry_is_refused() {
    let dir = TempDir::new().unwrap();
    let mut app = prompting(&dir);
    app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert_eq!(input(&app), "");
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(app.input_mode, InputMode::AttachPrompt));
    assert!(app.attach.prompt.as_ref().unwrap().error.is_some());
}

#[test]
fn the_prompt_draws_over_the_frame() {
    let dir = TempDir::new().unwrap();
    let mut app = prompting(&dir);
    type_text(&mut app, "~/rec");
    let mut terminal = Terminal::new(TestBackend::new(90, 20)).unwrap();
    terminal.draw(|f| app.render_attach_prompt(f)).unwrap();
    let text: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    assert!(text.contains("Attach file") && text.contains("~/rec"));
}

// ── Picker ───────────────────────────────────────────────────────────────

#[test]
fn it_opens_in_the_last_folder_else_home() {
    let dir = receipts();
    let app = prompting(&dir);
    assert_eq!(input(&app), shown(&dir, ""));
    assert_eq!(listed(&app), ["old", "Tax-2025.csv", "taxi.pdf"]);

    let mut app = task_app(vec![], None, 0);
    app.attach.last_dir = Some(format!("{}/gone/", dir.path().display()));
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(input(&app), "~/", "a vanished folder falls back to home");
}

#[test]
fn typing_filters_the_list_and_hidden_entries_need_a_dot() {
    let dir = receipts();
    let mut app = prompting(&dir);
    type_text(&mut app, "ta");
    assert_eq!(
        input(&app),
        shown(&dir, "ta"),
        "letters append to the prefill"
    );
    assert_eq!(listed(&app), ["Tax-2025.csv", "taxi.pdf"]);
    app.handle_key(key(KeyCode::Backspace));
    app.handle_key(key(KeyCode::Backspace));
    type_text(&mut app, ".");
    assert_eq!(
        listed(&app)[0],
        ".hidden",
        "a dot reveals hidden entries first"
    );
    type_text(&mut app, "pdf");
    assert_eq!(listed(&app), ["taxi.pdf"], "and filters by extension");
}

#[test]
fn a_typed_or_dropped_path_replaces_the_prefilled_folder() {
    let dir = receipts();
    for first in ['/', '~', '"', '\''] {
        let mut app = prompting(&dir);
        type_text(&mut app, &first.to_string());
        assert_eq!(input(&app), first.to_string());
    }
}

#[test]
fn arrows_pick_a_file_from_the_list_and_enter_attaches_it() {
    let dir = receipts();
    let mut app = prompting(&dir);
    app.handle_key(key(KeyCode::Down));
    app.handle_key(key(KeyCode::Down));
    app.handle_key(key(KeyCode::Down));
    assert_eq!(
        selected(&app).as_deref(),
        Some("taxi.pdf"),
        "clamped at the end"
    );
    app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));
    assert_eq!(selected(&app).as_deref(), Some("Tax-2025.csv"));
    app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert_eq!(uploaded(&mut app), Some(dir.path().join("taxi.pdf")));
    assert_eq!(app.attach.last_dir, Some(shown(&dir, "")));
}

#[test]
fn enter_on_a_folder_opens_it_and_uploads_nothing() {
    let dir = receipts();
    let mut app = prompting(&dir);
    assert_eq!(selected(&app).as_deref(), Some("old"));
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(app.input_mode, InputMode::AttachPrompt));
    assert!(!app.has_pending_mutations());
    assert_eq!(input(&app), shown(&dir, "old/"));
    assert_eq!(listed(&app), ["2019.pdf"]);
}

#[test]
fn right_opens_left_and_backspace_go_up_to_the_folder_left() {
    let dir = receipts();
    let mut app = prompting(&dir);
    app.handle_key(key(KeyCode::Right));
    assert_eq!(input(&app), shown(&dir, "old/"));
    app.handle_key(key(KeyCode::Left));
    assert_eq!(input(&app), shown(&dir, ""));
    assert_eq!(selected(&app).as_deref(), Some("old"));

    app.handle_key(key(KeyCode::Down));
    app.handle_key(key(KeyCode::Right));
    assert_eq!(input(&app), shown(&dir, ""), "→ on a file does nothing");

    app.handle_key(key(KeyCode::Up));
    app.handle_key(key(KeyCode::Right));
    app.handle_key(key(KeyCode::Backspace));
    assert_eq!(
        input(&app),
        shown(&dir, ""),
        "Backspace on an empty segment climbs"
    );
    assert_eq!(selected(&app).as_deref(), Some("old"));
    type_text(&mut app, "o");
    app.handle_key(key(KeyCode::Backspace));
    assert_eq!(
        input(&app),
        shown(&dir, ""),
        "otherwise it deletes a character"
    );
}

#[test]
fn tab_completes_to_the_selection_and_cycles_both_ways() {
    let dir = receipts();
    let mut app = prompting(&dir);
    type_text(&mut app, "ta");
    app.handle_key(key(KeyCode::Tab));
    assert_eq!(input(&app), shown(&dir, "Tax-2025.csv"));
    app.handle_key(key(KeyCode::Tab));
    assert_eq!(input(&app), shown(&dir, "taxi.pdf"));
    assert_eq!(
        listed(&app),
        ["Tax-2025.csv", "taxi.pdf"],
        "list holds while cycling"
    );
    app.handle_key(key(KeyCode::Tab));
    assert_eq!(input(&app), shown(&dir, "Tax-2025.csv"), "wraps");
    app.handle_key(key(KeyCode::BackTab));
    assert_eq!(input(&app), shown(&dir, "taxi.pdf"));
    app.handle_key(key(KeyCode::Up));
    assert_eq!(
        input(&app),
        shown(&dir, "Tax-2025.csv"),
        "arrows move the menu"
    );
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(uploaded(&mut app), Some(dir.path().join("Tax-2025.csv")));
}

#[test]
fn tab_on_a_single_folder_match_opens_it() {
    let dir = receipts();
    let mut app = prompting(&dir);
    type_text(&mut app, "ol");
    app.handle_key(key(KeyCode::Tab));
    assert_eq!(input(&app), shown(&dir, "old/"));
    assert_eq!(listed(&app), ["2019.pdf"]);
}

#[test]
fn a_folder_is_read_once_until_the_input_names_another() {
    let dir = receipts();
    let mut app = prompting(&dir);
    std::fs::write(dir.path().join("zeta.txt"), b"x").unwrap();
    type_text(&mut app, "z");
    assert!(listed(&app).is_empty(), "same folder: cached listing");
    app.handle_key(key(KeyCode::Backspace));
    app.handle_key(key(KeyCode::Right));
    app.handle_key(key(KeyCode::Left));
    assert!(
        listed(&app).contains(&"zeta.txt".to_string()),
        "re-read on return"
    );
}

#[test]
fn the_last_folder_survives_a_restart() {
    let data = TempDir::new().unwrap();
    let files = receipts();
    let mut app = App::new(
        vec![],
        vec![],
        vec![task(vec![], None)],
        vec![],
        Some(data.path().to_path_buf()),
    );
    app.task_list.state.select(Some(0));
    app.selected_column = 2;
    app.update_info_items();
    app.info.state.select(Some(0));
    app.attach.last_dir = Some(shown(&files, "old/"));
    app.handle_key(key(KeyCode::Enter));
    app.handle_key(key(KeyCode::Enter));
    assert!(uploaded(&mut app).is_some());

    let again = App::new(
        vec![],
        vec![],
        vec![],
        vec![],
        Some(data.path().to_path_buf()),
    );
    assert_eq!(again.attach.last_dir, Some(shown(&files, "old/")));
}

#[test]
fn the_picker_draws_the_list_and_a_preview() {
    let dir = receipts();
    let mut app = prompting(&dir);
    app.handle_key(key(KeyCode::Down));
    app.handle_key(key(KeyCode::Down));
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    terminal.draw(|f| app.render_attach_prompt(f)).unwrap();
    let text: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    assert!(text.contains("old/") && text.contains("Tax-2025.csv"));
    assert!(text.contains("PDF · 3 B") && text.contains("under 100 MiB"));
    assert!(!text.contains(".hidden"));
    assert!(text.contains('┬'), "preview meets the list rule");
}

// ── Delete ───────────────────────────────────────────────────────────────

#[test]
fn bksp_on_an_attachment_confirms_then_queues_the_delete() {
    let mut app = task_app(vec![att("a1", "taxi.pdf")], None, 0);
    app.handle_key(key(KeyCode::Backspace));
    assert!(matches!(app.input_mode, InputMode::ConfirmDelete));
    assert!(matches!(
        app.modals.confirm_delete.as_ref().map(|s| &s.target),
        Some(DeleteTarget::Attachment { id, name, .. }) if id == "a1" && name == "taxi.pdf"
    ));
    assert!(!app.has_pending_mutations(), "not before the confirm");

    app.handle_key(key(KeyCode::Char('d')));
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert!(matches!(
        app.take_next_mutation(),
        Some(PendingMutation::DeleteAttachment(AttachParent::Task(t), id))
            if t == "t1" && id == "a1"
    ));
}

#[test]
fn cancelling_the_confirm_deletes_nothing() {
    let mut app = task_app(vec![att("a1", "taxi.pdf")], None, 0);
    app.handle_key(key(KeyCode::Backspace));
    app.handle_key(key(KeyCode::Char('c')));
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert!(!app.has_pending_mutations());
}

#[test]
fn bksp_on_the_attach_row_does_not_open_a_confirm() {
    let mut app = task_app(vec![att("a1", "taxi.pdf")], None, 1);
    app.handle_key(key(KeyCode::Backspace));
    assert!(matches!(app.input_mode, InputMode::Normal));
    assert!(!app.has_pending_mutations());
}

// ── Projects ─────────────────────────────────────────────────────────────

#[test]
fn the_sidebar_project_pane_lists_its_attachments() {
    let mut app = project_app();
    let text = screen(&mut app);
    assert!(text.contains("venue.png"), "{text}");
    assert!(text.contains("Attach file"), "{text}");
}

#[test]
fn enter_on_a_project_moves_into_its_pane_and_h_returns() {
    let mut app = project_app();
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.selected_column, 2);
    assert_eq!(
        app.info.items,
        vec![InfoItem::Attachment(0), InfoItem::AttachFile]
    );
    assert!(
        screen(&mut app).contains("venue.png"),
        "stays on the project"
    );

    app.handle_key(key(KeyCode::Char('h')));
    assert_eq!(app.selected_column, 0);
    assert!(app.attach.project_focus.is_none());
}

#[test]
fn esc_leaves_the_project_pane() {
    let mut app = project_app();
    app.handle_key(key(KeyCode::Enter));
    app.handle_key(key(KeyCode::Esc));
    assert_eq!(app.selected_column, 0);
}

#[test]
fn attach_and_delete_work_on_the_project() {
    let mut app = project_app();
    app.handle_key(key(KeyCode::Enter));
    // Entering the pane queued the preview refresh.
    assert!(matches!(
        app.take_next_mutation(),
        Some(PendingMutation::ImagePreview)
    ));
    app.handle_key(key(KeyCode::Backspace));
    app.handle_key(key(KeyCode::Char('d')));
    assert!(matches!(
        app.take_next_mutation(),
        Some(PendingMutation::DeleteAttachment(AttachParent::Project(p), id))
            if p == "p1" && id == "a9"
    ));

    app.handle_key(key(KeyCode::Char('j')));
    assert_eq!(
        app.info.items[app.info.state.selected().unwrap()],
        InfoItem::AttachFile
    );
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(
        app.attach.prompt.as_ref().map(|p| p.parent.clone()),
        Some(AttachParent::Project("p1".to_string()))
    );
}

#[test]
fn the_cache_helpers_keep_the_cursor_on_a_real_row() {
    let mut app = task_app(vec![att("a1", "a.pdf"), att("a2", "b.pdf")], None, 2);
    app.cache_attachment_removed(&AttachParent::Task("t1".to_string()), "a1");
    assert_eq!(app.info.items.len(), 2);
    assert!(app.info.state.selected().unwrap() < app.info.items.len());
    app.cache_attachment_added(&AttachParent::Task("t1".to_string()), att("a3", "c.pdf"));
    assert_eq!(app.info.items.len(), 3);
}

// ── Keymap ───────────────────────────────────────────────────────────────

#[test]
fn the_keymap_documents_the_new_keys_and_the_prompt_mode() {
    let in_mode = |mode: KeyMode, label: &str| {
        BINDINGS
            .iter()
            .any(|b| b.applies_to(mode) && b.label() == label)
    };
    for label in [
        "↑ / ↓",
        "Tab / Shift+Tab",
        "→",
        "←",
        "Enter",
        "Ctrl+U",
        "Esc",
    ] {
        assert!(in_mode(KeyMode::AttachPrompt, label), "{label}");
    }
    assert!(BINDINGS.iter().any(|b| b.applies_to(KeyMode::Normal)
        && b.label() == "Bksp"
        && b.desc.contains("attachment")));
    assert!(BINDINGS.iter().any(|b| b.applies_to(KeyMode::Normal)
        && b.label() == "Enter"
        && b.desc.contains("Attach file")));

    let mut app = task_app(vec![], None, 0);
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.keymap_mode(), KeyMode::AttachPrompt);
}
