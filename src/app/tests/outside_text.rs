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
