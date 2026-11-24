//! Reorder-mode key handler (`InputMode::Reorder`). J/K drags an item up/down
//! in the current list (sidebar or tasks); L/H nests/outdents the dragged
//! task as a subtask of the row above (task drags only); Enter commits the
//! drop; Esc cancels.

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::App;

impl App {
    pub(in crate::app::input) fn handle_reorder_key(&mut self, key: KeyEvent) {
        let is_sidebar_drag = self.reorder.drag.as_ref().is_some_and(|d| d.is_sidebar);
        match key.code {
            KeyCode::Char('J' | 'j') | KeyCode::Down => {
                if is_sidebar_drag {
                    self.sidebar_drag_move(1);
                } else {
                    self.drag_move(1);
                }
            }
            KeyCode::Char('K' | 'k') | KeyCode::Up => {
                if is_sidebar_drag {
                    self.sidebar_drag_move(-1);
                } else {
                    self.drag_move(-1);
                }
            }
            KeyCode::Char('L' | 'l') | KeyCode::Right => {
                if !is_sidebar_drag {
                    self.drag_nest();
                }
            }
            KeyCode::Char('H' | 'h') | KeyCode::Left => {
                if !is_sidebar_drag {
                    self.drag_outdent();
                }
            }
            KeyCode::Enter => {
                if is_sidebar_drag {
                    self.commit_sidebar_drag();
                } else {
                    self.commit_task_drag();
                }
            }
            KeyCode::Esc => {
                self.cancel_drag();
            }
            _ => {} // All other keys ignored during drag
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, DragState, InputMode};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn sidebar_drag_state() -> DragState {
        DragState {
            snapshot: Vec::new(),
            sidebar_snapshot: Vec::new(),
            original_index: 0,
            current_index: 0,
            is_sidebar: true,
            original_sidebar_index: 0,
            dragged_task_id: String::new(),
            pending_parent: None,
            group_drop: None,
            before_group_drop: None,
        }
    }

    #[test]
    fn esc_cancels_drag_and_returns_to_normal() {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.input_mode = InputMode::Reorder;
        app.reorder.drag = Some(sidebar_drag_state());

        app.handle_reorder_key(key(KeyCode::Esc));

        assert!(app.reorder.drag.is_none(), "drag cleared");
        assert!(matches!(app.input_mode, InputMode::Normal));
    }

    #[test]
    fn l_key_nests_dragged_task_under_row_above() {
        let tasks: Vec<crate::models::Task> = ["a", "b"]
            .iter()
            .enumerate()
            .map(|(i, id)| {
                serde_json::from_value(serde_json::json!({
                    "id": id, "title": id, "isAnytime": true, "order": format!("0|{}", i + 1)
                }))
                .unwrap()
            })
            .collect();
        let mut app = App::new(vec![], vec![], tasks, vec![], None);
        app.sidebar.items = vec![crate::app::SidebarItem::Anytime];
        app.sidebar.index = 0;
        let snapshot = app.get_grouped_tasks();
        app.reorder.drag = Some(DragState {
            snapshot,
            sidebar_snapshot: Vec::new(),
            original_index: 1,
            current_index: 1,
            is_sidebar: false,
            original_sidebar_index: 0,
            dragged_task_id: "b".to_string(),
            pending_parent: None,
            group_drop: None,
            before_group_drop: None,
        });
        app.input_mode = InputMode::Reorder;

        app.handle_reorder_key(key(KeyCode::Char('L')));
        assert_eq!(
            app.reorder.drag.as_ref().unwrap().pending_parent,
            Some(Some("a".to_string())),
            "shift-l nests under the task above"
        );

        app.handle_reorder_key(key(KeyCode::Char('H')));
        assert_eq!(
            app.reorder.drag.as_ref().unwrap().pending_parent,
            Some(None),
            "shift-h outdents back to top level"
        );
    }

    #[test]
    fn unrelated_keys_are_noops_without_drag_state() {
        // Reorder mode without an active drag is a degenerate state; the
        // handler must not panic, and unrecognised keys do nothing.
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.input_mode = InputMode::Reorder;

        app.handle_reorder_key(key(KeyCode::Char('x')));
        app.handle_reorder_key(key(KeyCode::Tab));

        assert!(matches!(app.input_mode, InputMode::Reorder));
        assert!(app.reorder.drag.is_none());
    }
}
