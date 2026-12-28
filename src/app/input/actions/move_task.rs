//! Move-task modal handlers (`InputMode::MoveTask`). Key handler drives the
//! typeahead filter; the mouse handler routes clicks inside the popup. When
//! the modal is reopened as a sub-flow of `ConfirmDelete`, the chosen target
//! is routed into the corresponding delete mutation instead of a single-task
//! move.

use ratatui::crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEventKind};

use crate::app::nav::list_nav::next_row;
use crate::app::{App, ConvertPick, InputMode, MoveTarget, PendingMutation};
use crate::core::commands::{BulkAction, DeleteAreaMode, DeleteProjectMode};

impl App {
    pub(in crate::app::input) fn handle_move_task_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.cancel_move_modal(),
            KeyCode::Enter => self.commit_move_modal(),
            KeyCode::Down | KeyCode::Char('\t') => {
                self.move_modal.selected =
                    next_row(self.move_modal.selected, self.move_modal.filtered.len());
            }
            KeyCode::Up | KeyCode::BackTab => {
                self.move_modal.selected = self.move_modal.selected.saturating_sub(1);
            }
            KeyCode::Char(c) => {
                self.move_modal.search.push(c);
                self.update_move_filter();
            }
            KeyCode::Backspace => {
                self.move_modal.search.pop();
                self.update_move_filter();
            }
            _ => {}
        }
    }

    fn cancel_move_modal(&mut self) {
        // If the modal is acting as a ConfirmDelete sub-flow, return to the
        // confirm modal instead of Normal so the user can pick another option
        // or cancel outright.
        let was_for_delete = self.move_modal.for_delete_project.is_some()
            || self.move_modal.for_delete_area.is_some();
        self.move_modal.forget_what_for();
        self.move_modal.search.clear();
        self.input_mode = if was_for_delete && self.modals.confirm_delete.is_some() {
            InputMode::ConfirmDelete
        } else {
            InputMode::Normal
        };
    }

    /// Apply the highlighted destination to what the modal was opened for: a
    /// conversion, a delete that moves the contents out first (opened from
    /// `ConfirmDelete`), the marked tasks, or one task.
    fn commit_move_modal(&mut self) {
        let modal = &mut self.move_modal;
        let picked = modal.filtered.get(modal.selected);
        let Some(target) = picked.and_then(|idx| modal.items.get(*idx)).cloned() else {
            return;
        };
        let for_task = modal.for_task.take();
        let mutation = if let Some(pick) = modal.for_convert.take() {
            Some(match pick {
                ConvertPick::Promote(task_id) => {
                    let area = match &target {
                        MoveTarget::Area(id, _) => Some(id.clone()),
                        _ => None,
                    };
                    PendingMutation::PromoteTask(task_id, area)
                }
                ConvertPick::Demote(project_id) => {
                    PendingMutation::DemoteProject(project_id, target.location_target())
                }
            })
        } else if let Some(project_id) = modal.for_delete_project.take() {
            // Delete is trash now: relocate the tasks, then trash the project
            // alone.
            Some(PendingMutation::TrashProject(
                project_id,
                DeleteProjectMode::MoveTasksThenDelete(target.location_target()),
            ))
        } else if let Some(area_id) = modal.for_delete_area.take() {
            // Area move: only Area targets (or "No Area" → NoProject) make sense.
            let new_area_id = match &target {
                MoveTarget::Area(id, _) => Some(id.clone()),
                MoveTarget::NoProject | MoveTarget::Inbox => None,
                // Projects aren't a sensible target for a bulk area-move; fall
                // back to the project's area.
                MoveTarget::Project(pid, _, _) => {
                    let mut projects = self.data.projects.iter();
                    let project = projects.find(|p| &p.id == pid);
                    project.and_then(|p| p.area_id.clone())
                }
            };
            Some(PendingMutation::DeleteArea(
                area_id,
                DeleteAreaMode::MoveContentsThenDelete { new_area_id },
            ))
        } else if self.marks.is_empty() {
            for_task.map(|id| PendingMutation::MoveTask(id, target))
        } else {
            self.enqueue_bulk(BulkAction::Move(target.location_target()));
            None
        };
        if let Some(mutation) = mutation {
            self.enqueue_mutation(mutation);
        }
        self.input_mode = InputMode::Normal;
        self.move_modal.search.clear();
    }

    pub(in crate::app::input) fn handle_move_task_mouse(
        &mut self,
        mouse: ratatui::crossterm::event::MouseEvent,
    ) {
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if Self::is_in_rect(mouse.column, mouse.row, self.move_modal.popup_rect) {
                    let list_top = self.move_modal.popup_rect.y + 4;
                    if mouse.row >= list_top
                        && mouse.row
                            < self.move_modal.popup_rect.y + self.move_modal.popup_rect.height - 1
                    {
                        let clicked = (mouse.row - list_top) as usize;
                        if clicked < self.move_modal.filtered.len() {
                            self.move_modal.selected = clicked;
                            self.commit_move_modal();
                        }
                    }
                } else {
                    self.cancel_move_modal();
                }
            }
            MouseEventKind::ScrollUp => {
                self.move_modal.selected = self.move_modal.selected.saturating_sub(1);
            }
            MouseEventKind::ScrollDown => {
                self.move_modal.selected =
                    next_row(self.move_modal.selected, self.move_modal.filtered.len());
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{
        KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };

    use crate::app::{
        App, ConfirmDeleteState, DeleteTarget, InputMode, MoveTarget, PendingMutation,
    };
    use crate::models::Task;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn task(id: &str) -> Task {
        Task {
            id: id.to_string(),
            title: id.to_string(),
            is_in_inbox: true,
            ..Task::default()
        }
    }

    fn move_app() -> App {
        let mut app = App::new(vec![], vec![], vec![task("t1")], vec![], None);
        app.input_mode = InputMode::MoveTask;
        app.move_modal.items = vec![
            MoveTarget::Inbox,
            MoveTarget::Area("a1".to_string(), "Work".to_string()),
        ];
        app.move_modal.filtered = (0..app.move_modal.items.len()).collect();
        app.move_modal.selected = 0;
        app.move_modal.for_task = Some("t1".to_string());
        app.task_list.state.select(Some(0));
        app
    }

    #[test]
    fn esc_clears_search_and_returns_to_normal() {
        let mut app = move_app();
        app.move_modal.search = "wo".to_string();
        app.handle_move_task_key(key(KeyCode::Esc));
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(app.move_modal.search.is_empty());
    }

    #[test]
    fn esc_from_delete_subflow_returns_to_confirm_delete() {
        let mut app = move_app();
        app.modals.confirm_delete = Some(ConfirmDeleteState {
            target: DeleteTarget::Project("p1".to_string()),
            selected: 0,
        });
        app.move_modal.for_delete_project = Some("p1".to_string());

        app.handle_move_task_key(key(KeyCode::Esc));

        assert!(matches!(app.input_mode, InputMode::ConfirmDelete));
        assert!(app.move_modal.for_delete_project.is_none());
        assert!(app.modals.confirm_delete.is_some());
    }

    #[test]
    fn enter_emits_move_task_mutation_for_selected_target() {
        let mut app = move_app();
        app.move_modal.selected = 1; // Area("a1")

        app.handle_move_task_key(key(KeyCode::Enter));

        assert!(matches!(app.input_mode, InputMode::Normal));
        let m = app.take_next_mutation().expect("MoveTask queued");
        match m {
            PendingMutation::MoveTask(id, target) => {
                assert_eq!(id, "t1");
                assert!(matches!(target, MoveTarget::Area(ref aid, _) if aid == "a1"));
            }
            _ => panic!("wrong mutation"),
        }
    }

    fn click(app: &mut App, row: u16) {
        app.move_modal.popup_rect = ratatui::layout::Rect::new(10, 10, 40, 12);
        app.handle_move_task_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 12,
            row,
            modifiers: KeyModifiers::NONE,
        });
    }

    #[test]
    fn a_click_does_what_enter_does() {
        let mut app = move_app();
        app.move_modal.for_delete_project = Some("p9".to_string());
        click(&mut app, 15);
        let queued = app.take_next_mutation();
        assert!(matches!(queued, Some(PendingMutation::TrashProject(id, _)) if id == "p9"));

        let mut app = move_app();
        app.input_mode = InputMode::Normal;
        app.selected_column = 1;
        app.handle_key(key(KeyCode::Char('x')));
        app.input_mode = InputMode::MoveTask;
        click(&mut app, 15);
        let queued = app.take_next_mutation();
        assert!(matches!(queued, Some(PendingMutation::Bulk(..))));
    }

    #[test]
    fn a_click_outside_forgets_what_it_was_opened_for() {
        let mut app = move_app();
        app.move_modal.for_delete_project = Some("p9".to_string());
        click(&mut app, 2);
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(app.move_modal.for_delete_project.is_none());
        assert!(app.take_next_mutation().is_none());
    }

    #[test]
    fn enter_in_project_delete_subflow_emits_trash_project_with_move() {
        let mut app = move_app();
        app.move_modal.for_delete_project = Some("p9".to_string());
        app.move_modal.selected = 0; // Inbox

        app.handle_move_task_key(key(KeyCode::Enter));

        let m = app.take_next_mutation().expect("TrashProject queued");
        assert!(matches!(
            m,
            PendingMutation::TrashProject(
                ref pid,
                crate::app::DeleteProjectMode::MoveTasksThenDelete(_)
            ) if pid == "p9"
        ));
        assert!(matches!(app.input_mode, InputMode::Normal));
    }

    #[test]
    fn down_and_up_clamp_selection_within_filtered_range() {
        let mut app = move_app();
        app.handle_move_task_key(key(KeyCode::Down));
        assert_eq!(app.move_modal.selected, 1);
        app.handle_move_task_key(key(KeyCode::Down));
        assert_eq!(app.move_modal.selected, 1, "clamps to last index");
        app.handle_move_task_key(key(KeyCode::Up));
        assert_eq!(app.move_modal.selected, 0);
        app.handle_move_task_key(key(KeyCode::Up));
        assert_eq!(app.move_modal.selected, 0, "clamps to first index");
    }

    #[test]
    fn typing_pushes_to_search_and_refilters() {
        let mut app = move_app();
        app.handle_move_task_key(key(KeyCode::Char('w')));
        assert_eq!(app.move_modal.search, "w");
        // After "w" filter, only "Work" area matches (Inbox does not).
        assert_eq!(app.move_modal.filtered, vec![1]);
    }

    #[test]
    fn backspace_pops_search_and_refilters() {
        let mut app = move_app();
        app.handle_move_task_key(key(KeyCode::Char('w')));
        app.handle_move_task_key(key(KeyCode::Backspace));
        assert_eq!(app.move_modal.search, "");
        // Empty search returns all items.
        assert_eq!(app.move_modal.filtered.len(), 2);
    }
}
