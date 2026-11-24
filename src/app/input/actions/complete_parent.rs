//! Parent completion choice (`cli-subtasks` *Parent Completion Choice*; web
//! `useCompleteTasks`). Completing a parent that still has open subtasks
//! asks first — nothing is written until a choice is made: `c` complete
//! all, `m` move the open subtasks out, `t` move them to Trash, `Esc`
//! cancel. Reached from `Space` and a click on the checkbox; un-completing
//! never asks. The CLI has no multi-selection, so one parent per modal.

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::{App, InputMode, PendingMutation, status_for_create_location};
use crate::core::commands::{ParentCompletion, needs_completion_choice};
use crate::core::gtd::GtdStatus;

impl App {
    /// Toggle `task_id`'s completion — through the choice modal when it is an
    /// open parent with open subtasks.
    pub(in crate::app::input) fn request_completion(&mut self, task_id: String) {
        if self.repeat_busy(&task_id) {
            self.undo.feedback = Some(crate::app::repeat::BUSY_TEXT.to_string());
            return;
        }
        if needs_completion_choice(&self.data.tasks, &task_id) {
            self.modals.complete_parent = Some(task_id);
            self.input_mode = InputMode::CompleteParent;
        } else {
            self.enqueue_mutation(PendingMutation::ToggleCompletion(task_id));
        }
    }

    /// The status moved-out subtasks take: the one a task created in the
    /// current view gets.
    pub(crate) fn move_out_status(&self) -> GtdStatus {
        status_for_create_location(self.get_current_sidebar_item())
    }

    pub(in crate::app::input) fn handle_complete_parent_key(&mut self, key: KeyEvent) {
        let choice = match key.code {
            KeyCode::Char('c') => Some(ParentCompletion::CompleteAll),
            KeyCode::Char('m') => Some(ParentCompletion::MoveOpenOut(self.move_out_status())),
            KeyCode::Char('t') => Some(ParentCompletion::TrashOpen {
                batch_id: uuid::Uuid::new_v4().to_string(),
            }),
            KeyCode::Esc => None,
            _ => return,
        };
        let parent = self.modals.complete_parent.take();
        self.input_mode = InputMode::Normal;
        if let Some(ids) = self.marks.pending_completion.take() {
            if let Some(choice) = choice {
                self.enqueue_mutation(PendingMutation::Bulk(
                    crate::core::commands::BulkAction::Complete {
                        parents: Some(choice),
                    },
                    ids,
                ));
            }
            return;
        }
        if let (Some(parent_id), Some(choice)) = (parent, choice) {
            self.enqueue_mutation(PendingMutation::CompleteParent(parent_id, choice));
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, DisplayItem, InputMode, PendingMutation, SidebarItem, TaskFilter};
    use crate::core::commands::ParentCompletion;
    use crate::core::gtd::GtdStatus;
    use crate::models::Task;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// Project view holding parent `p` (open) with subtasks `a` (open) and
    /// `b` (completed), `focus` selected in the task column.
    fn app(focus: &str, parent_done: bool) -> App {
        let t = |id: &str, parent: Option<&str>, order: &str, done: bool| Task {
            id: id.to_string(),
            title: id.to_string(),
            parent_id: parent.map(str::to_string),
            project_id: Some("proj".to_string()),
            order: Some(order.to_string()),
            is_completed: done,
            is_anytime: parent.is_none(),
            ..Task::default()
        };
        let mut app = App::new(
            vec![],
            vec![],
            vec![
                t("p", None, "0|h", parent_done),
                t("a", Some("p"), "0|hi", false),
                t("b", Some("p"), "0|hj", true),
            ],
            vec![],
            None,
        );
        app.sidebar.items = vec![SidebarItem::Project("proj".into())];
        app.sidebar.index = 0;
        app.selected_column = 1;
        app.filters.status = TaskFilter::All;
        let at = app
            .get_grouped_tasks()
            .iter()
            .position(|i| matches!(i, DisplayItem::Task(t) if t.id == focus))
            .expect("focus row");
        app.task_list.state.select(Some(at));
        app
    }

    fn unchanged(app: &App) -> bool {
        let find = |id: &str| app.data.tasks.iter().find(|t| t.id == id).unwrap();
        !find("p").is_completed && !find("a").is_completed && find("b").is_completed
    }

    /// Spec "The choice appears before anything changes".
    #[test]
    fn space_on_a_parent_with_open_subtasks_opens_the_choice_and_writes_nothing() {
        let mut app = app("p", false);
        app.handle_key(key(KeyCode::Char(' ')));
        assert!(matches!(app.input_mode, InputMode::CompleteParent));
        assert_eq!(app.modals.complete_parent.as_deref(), Some("p"));
        assert!(!app.has_pending_mutations());
        assert!(unchanged(&app));
    }

    /// Spec "Cancel changes nothing".
    #[test]
    fn esc_cancels_with_nothing_queued() {
        let mut app = app("p", false);
        app.handle_key(key(KeyCode::Char(' ')));
        app.handle_key(key(KeyCode::Esc));
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(app.modals.complete_parent.is_none());
        assert!(!app.has_pending_mutations());
        assert!(unchanged(&app));
    }

    type ChoiceCheck = fn(&ParentCompletion) -> bool;

    #[test]
    fn each_choice_queues_one_complete_parent_mutation() {
        let cases: [(char, ChoiceCheck); 3] = [
            ('c', |c| *c == ParentCompletion::CompleteAll),
            ('m', |c| {
                *c == ParentCompletion::MoveOpenOut(GtdStatus::Anytime)
            }),
            (
                't',
                |c| matches!(c, ParentCompletion::TrashOpen { batch_id } if !batch_id.is_empty()),
            ),
        ];
        for (ch, expected) in cases {
            let mut app = app("p", false);
            app.handle_key(key(KeyCode::Char(' ')));
            app.handle_key(key(KeyCode::Char(ch)));
            assert!(matches!(app.input_mode, InputMode::Normal), "{ch}");
            match app.take_next_mutation() {
                Some(PendingMutation::CompleteParent(id, choice)) => {
                    assert_eq!(id, "p");
                    assert!(expected(&choice), "{ch}: {choice:?}");
                }
                _ => panic!("{ch}: no CompleteParent queued"),
            }
            assert!(!app.has_pending_mutations());
        }
    }

    #[test]
    fn other_keys_keep_the_modal_open() {
        let mut app = app("p", false);
        app.handle_key(key(KeyCode::Char(' ')));
        app.handle_key(key(KeyCode::Char('x')));
        assert!(matches!(app.input_mode, InputMode::CompleteParent));
        assert!(!app.has_pending_mutations());
    }

    /// Spec "Option hidden on subtasks".
    #[test]
    fn the_edit_form_offers_the_completion_option_on_top_level_tasks_only() {
        let mut parent = app("p", false);
        parent.handle_key(key(KeyCode::Char('e')));
        let form = parent.modals.task_form.as_ref().expect("edit form");
        assert_eq!(form.completion_independent, Some(false));

        let mut subtask = app("a", false);
        subtask.handle_key(key(KeyCode::Char('e')));
        let form = subtask.modals.task_form.as_ref().expect("edit form");
        assert_eq!(form.completion_independent, None);
    }

    #[test]
    fn uncompleting_a_parent_and_completing_a_subtask_never_ask() {
        let mut done_parent = app("p", true);
        done_parent.handle_key(key(KeyCode::Char(' ')));
        assert!(matches!(
            done_parent.take_next_mutation(),
            Some(PendingMutation::ToggleCompletion(id)) if id == "p"
        ));

        let mut subtask = app("a", false);
        subtask.handle_key(key(KeyCode::Char(' ')));
        assert!(matches!(
            subtask.take_next_mutation(),
            Some(PendingMutation::ToggleCompletion(id)) if id == "a"
        ));
    }
}
