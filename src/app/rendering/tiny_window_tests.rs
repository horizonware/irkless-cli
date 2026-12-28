//! No screen, key or click may end the app because the window is tiny.

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

use crate::app::App;
use crate::models::Task;

#[test]
fn forms_and_clicks_survive_windows_of_any_small_size() {
    let task = Task {
        id: "t".into(),
        title: "a title".into(),
        is_in_inbox: true,
        ..Task::default()
    };
    for (width, height) in (0..14).flat_map(|w| (0..8).map(move |h| (w, h))) {
        for keys in ["", "Nab", "CAab", "CPab", "#", "#a", "nab", "e", "jk", "?"] {
            let mut app = App::new(vec![], vec![], vec![task.clone()], vec![], None);
            app.rebuild_sidebar();
            app.selected_column = 1;
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|f| app.ui(f)).unwrap();
            for c in keys.chars() {
                app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
                terminal.draw(|f| app.ui(f)).unwrap();
            }
            app.handle_mouse_event(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 0,
                row: 0,
                modifiers: KeyModifiers::NONE,
            });
            terminal.draw(|f| app.ui(f)).unwrap();
        }
    }
    let mut empty = App::new(vec![], vec![], vec![], vec![], None);
    empty.sidebar.items.clear();
    empty.selected_column = 0;
    empty.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
}
