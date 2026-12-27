//! Text from outside (imports, emails, shared files) drawn by the whole UI.

use super::super::*;
use crate::models::Task;
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

fn drawn(app: &mut App, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| app.ui(f)).unwrap();
    terminal.backend().buffer().clone()
}

/// A parent and its subtask, both titled `title` with `notes`, the cursor on
/// row `row`.
fn app_with(title: &str, notes: &str, row: usize) -> App {
    let parent = Task {
        id: "p".to_string(),
        title: title.to_string(),
        notes: Some(notes.to_string()),
        is_in_inbox: true,
        ..Task::default()
    };
    let child = Task {
        id: "c".to_string(),
        parent_id: Some("p".to_string()),
        ..parent.clone()
    };
    let mut app = App::new(vec![], vec![], vec![parent, child], vec![], None);
    app.selected_column = 1;
    app.task_list.state.select(Some(row));
    app
}

#[test]
fn a_very_narrow_info_pane_draws_wide_text() {
    let text = "Ryan\u{2019}s \u{1F600}\u{1F600} \u{8CB7}\u{3044}\u{7269} e\u{301}e\u{301}";
    for row in 0..4 {
        for width in (1..=30).chain([80]) {
            let mut app = app_with(text, text, row);
            app.column_layout.info_pct = 10;
            drawn(&mut app, width, 24);
        }
    }
}

#[test]
fn bidi_overrides_never_reach_the_screen_and_letters_do() {
    let controls = |c: char| matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    let hebrew = "\u{05E9}\u{05DC}\u{05D5}\u{05DD}";
    let text = format!("a\u{202E}gpj.exe\u{202C} \u{2067}{hebrew}\u{2069}\u{200F}!");
    let text = text.as_str();
    for column in 0..3 {
        let mut app = app_with(text, text, 0);
        app.selected_column = column;
        app.undo.feedback = Some(format!("Refused: {text}"));
        let screen = |app: &mut App| -> String {
            let buffer = drawn(app, 160, 40);
            buffer
                .content
                .iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect()
        };
        let main = screen(&mut app);
        app.info.notes_state = edtui::EditorState::new(edtui::Lines::from(text));
        app.input_mode = InputMode::EditingNotes;
        let editor = screen(&mut app);
        for drawn in [&main, &editor] {
            assert!(!drawn.contains(controls), "column {column}");
            assert!(drawn.contains("agpj.exe"), "column {column}");
            for letter in hebrew.chars() {
                assert!(drawn.contains(letter), "column {column}");
            }
        }
        assert!(main.contains('\u{200F}'), "the right-to-left mark stays");
    }
}
