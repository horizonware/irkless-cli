//! Bulk-capable keys while tasks are marked (`add-cli-multi-select`): each
//! enqueues one `PendingMutation::Bulk` for the visible marked rows. A batch
//! completion with open parents asks the Parent Completion Choice once.

use crate::app::{App, InputMode, PendingMutation};
use crate::core::commands::{BulkAction, bulk_needs_completion_choice};

impl App {
    /// Queue `action` for the marked rows.
    pub(crate) fn enqueue_bulk(&mut self, action: BulkAction) {
        if let Some(ids) = self.marked_targets() {
            self.enqueue_mutation(PendingMutation::Bulk(action, ids));
        }
    }

    /// The marked rows. `None`, and it says so: all of them left this list.
    pub(in crate::app::input) fn marked_targets(&mut self) -> Option<Vec<String>> {
        let targets = self.action_targets();
        if targets.is_none() && !self.marks.is_empty() {
            self.undo.feedback =
                Some("None of the marked tasks is in this list any more".to_string());
        }
        targets
    }

    /// `Space` with marks: complete all (any open) or reopen all, through the
    /// Parent Completion Choice once when open parents would complete.
    pub(in crate::app::input) fn request_bulk_completion(&mut self) {
        let Some(ids) = self.marked_targets() else {
            return;
        };
        if ids.iter().any(|id| self.repeat_busy(id)) {
            self.undo.feedback = Some(crate::app::repeat::BUSY_TEXT.to_string());
            return;
        }
        if bulk_needs_completion_choice(&self.data.tasks, &ids) {
            self.modals.complete_parent = ids.first().cloned();
            self.marks.pending_completion = Some(ids);
            self.input_mode = InputMode::CompleteParent;
        } else {
            self.enqueue_mutation(PendingMutation::Bulk(
                BulkAction::Complete { parents: None },
                ids,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, DisplayItem, InputMode, PendingMutation};
    use crate::core::commands::{BulkAction, ParentCompletion};
    use crate::models::Task;

    fn key(code: KeyCode) -> KeyEvent {
        let mods = match code {
            KeyCode::Char(c) if c.is_ascii_uppercase() => KeyModifiers::SHIFT,
            _ => KeyModifiers::NONE,
        };
        KeyEvent::new(code, mods)
    }

    /// Inbox with roots a, p (open subtask k), b, c.
    fn app() -> App {
        let t = |id: &str, order: &str, parent: Option<&str>| Task {
            id: id.to_string(),
            title: id.to_string(),
            order: Some(order.to_string()),
            parent_id: parent.map(str::to_string),
            is_in_inbox: parent.is_none(),
            ..Task::default()
        };
        let mut app = App::new(
            vec![],
            vec![],
            vec![
                t("a", "0|a", None),
                t("p", "0|b", None),
                t("k", "0|c", Some("p")),
                t("b", "0|d", None),
                t("c", "0|e", None),
            ],
            vec![],
            None,
        );
        app.selected_column = 1;
        app.task_list.state.select(Some(first_task(&app)));
        app
    }

    fn first_task(app: &App) -> usize {
        app.get_grouped_tasks()
            .iter()
            .position(|i| matches!(i, DisplayItem::Task(_)))
            .unwrap()
    }

    fn focus(app: &mut App, id: &str) {
        let idx = app
            .get_grouped_tasks()
            .iter()
            .position(|i| matches!(i, DisplayItem::Task(t) if t.id == id))
            .unwrap();
        app.task_list.state.select(Some(idx));
    }

    fn take_bulk(app: &mut App) -> (BulkAction, Vec<String>) {
        match app.take_next_mutation() {
            Some(PendingMutation::Bulk(action, ids)) => (action, ids),
            _ => panic!("a bulk mutation"),
        }
    }

    #[test]
    fn x_toggles_and_moves_down_and_flag_acts_on_marks() {
        let mut app = app();
        focus(&mut app, "a");
        app.handle_key(key(KeyCode::Char('x')));
        focus(&mut app, "b");
        app.handle_key(key(KeyCode::Char('x')));
        assert_eq!(app.marks.len(), 2);
        app.handle_key(key(KeyCode::Char('f')));
        let (action, ids) = take_bulk(&mut app);
        assert!(matches!(action, BulkAction::Flag));
        assert_eq!(ids, ["a", "b"], "display order");
    }

    #[test]
    fn v_range_extends_with_j_and_ends_with_v() {
        let mut app = app();
        focus(&mut app, "b");
        app.handle_key(key(KeyCode::Char('V')));
        app.handle_key(key(KeyCode::Char('j')));
        assert!(app.marks.contains("b") && app.marks.contains("c"));
        app.handle_key(key(KeyCode::Char('V')));
        app.handle_key(key(KeyCode::Char('k')));
        assert_eq!(app.marks.len(), 2, "an ended range no longer grows");
    }

    #[test]
    fn esc_and_view_changes_clear_marks() {
        let mut app = app();
        app.handle_key(key(KeyCode::Char('x')));
        app.handle_key(key(KeyCode::Esc));
        assert!(app.marks.is_empty());
        app.handle_key(key(KeyCode::Char('x')));
        assert!(!app.marks.is_empty());
        app.handle_key(key(KeyCode::Char('t'))); // Today view
        assert!(app.marks.is_empty());
    }

    #[test]
    fn single_row_keys_refuse_while_marked() {
        let mut app = app();
        app.handle_key(key(KeyCode::Char('x')));
        app.handle_key(key(KeyCode::Char('e')));
        assert!(matches!(app.input_mode, InputMode::Normal), "no form");
        assert!(
            app.undo
                .feedback
                .as_deref()
                .is_some_and(|f| f.contains("one task"))
        );
    }

    #[test]
    fn batch_with_an_open_parent_asks_once() {
        let mut app = app();
        focus(&mut app, "a");
        app.handle_key(key(KeyCode::Char('x')));
        focus(&mut app, "p");
        app.handle_key(key(KeyCode::Char('x')));
        app.handle_key(key(KeyCode::Char(' ')));
        assert!(matches!(app.input_mode, InputMode::CompleteParent));
        assert!(!app.has_pending_mutations());
        app.handle_key(key(KeyCode::Char('c')));
        let (action, ids) = take_bulk(&mut app);
        assert!(matches!(
            action,
            BulkAction::Complete {
                parents: Some(ParentCompletion::CompleteAll)
            }
        ));
        assert_eq!(ids, ["a", "p"]);
    }

    #[test]
    fn tag_picker_on_marks_toggles_changed_tags_in_one_bulk() {
        let home = crate::models::Tag {
            id: "home".to_string(),
            name: "home".to_string(),
            ..Default::default()
        };
        let mut app = app();
        app.data.tags = vec![home.clone()];
        app.data.tasks[0].tags = vec![home];
        focus(&mut app, "a");
        app.handle_key(key(KeyCode::Char('x')));
        focus(&mut app, "b");
        app.handle_key(key(KeyCode::Char('x')));
        app.handle_key(key(KeyCode::Char('#')));
        assert!(
            app.modals
                .inline_tag_picker
                .as_ref()
                .is_some_and(|p| p.current_tags.is_empty()),
            "only a carries home: not common"
        );
        app.handle_key(key(KeyCode::Enter)); // pick "home"
        app.handle_key(key(KeyCode::Esc));
        let (action, ids) = take_bulk(&mut app);
        assert!(
            matches!(&action, BulkAction::ToggleTags(tags) if tags.len() == 1 && tags[0].id == "home")
        );
        assert_eq!(ids, ["a", "b"]);
    }
}
