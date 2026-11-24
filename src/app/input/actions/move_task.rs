//! Move-task modal handlers (`InputMode::MoveTask`). Key handler drives the
//! typeahead filter; the mouse handler routes clicks inside the popup. When
//! the modal is reopened as a sub-flow of `ConfirmDelete`, the chosen target
//! is routed into the corresponding delete mutation instead of a single-task
//! move.

use ratatui::crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEventKind};

use crate::app::nav::list_nav::next_row;
use crate::app::{App, DisplayItem, InputMode, PendingMutation};

impl App {
    pub(in crate::app::input) fn handle_move_task_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                // If the modal is acting as a ConfirmDelete sub-flow, return
                // to the confirm modal instead of Normal so the user can pick
                // another option or cancel outright.
                let was_for_delete = self.move_modal.for_delete_project.is_some()
                    || self.move_modal.for_delete_area.is_some();
                self.move_modal.for_delete_project = None;
                self.move_modal.for_delete_area = None;
                self.move_modal.for_convert = None;
                self.move_modal.search.clear();
                if was_for_delete && self.modals.confirm_delete.is_some() {
                    self.input_mode = InputMode::ConfirmDelete;
                } else {
                    self.input_mode = InputMode::Normal;
                }
            }
            KeyCode::Enter => {
                // Apply the move. If the modal was opened as a sub-flow of
                // ConfirmDelete (project or area), route the chosen target
                // into the corresponding delete mutation instead of a
                // single-task move.
                if let Some(idx) = self.move_modal.filtered.get(self.move_modal.selected) {
                    let target = self.move_modal.items[*idx].clone();

                    if let Some(pick) = self.move_modal.for_convert.take() {
                        self.enqueue_mutation(match pick {
                            crate::app::ConvertPick::Promote(task_id) => {
                                let area = match &target {
                                    crate::app::MoveTarget::Area(id, _) => Some(id.clone()),
                                    _ => None,
                                };
                                PendingMutation::PromoteTask(task_id, area)
                            }
                            crate::app::ConvertPick::Demote(project_id) => {
                                PendingMutation::DemoteProject(project_id, target.location_target())
                            }
                        });
                        self.input_mode = InputMode::Normal;
                        self.move_modal.search.clear();
                    } else if let Some(project_id) = self.move_modal.for_delete_project.take() {
                        // Delete is trash now: relocate the tasks, then trash
                        // the project alone.
                        self.enqueue_mutation(PendingMutation::TrashProject(
                            project_id,
                            crate::app::DeleteProjectMode::MoveTasksThenDelete(
                                target.location_target(),
                            ),
                        ));
                        self.input_mode = InputMode::Normal;
                        self.move_modal.search.clear();
                    } else if let Some(area_id) = self.move_modal.for_delete_area.take() {
                        // Area move: only Area targets (or "No Area" → NoProject) make sense.
                        let new_area_id = match &target {
                            crate::app::MoveTarget::Area(id, _) => Some(id.clone()),
                            crate::app::MoveTarget::NoProject | crate::app::MoveTarget::Inbox => {
                                None
                            }
                            // Projects aren't a sensible target for a bulk
                            // area-move; fall back to the project's area.
                            crate::app::MoveTarget::Project(pid, _, _) => self
                                .data
                                .projects
                                .iter()
                                .find(|p| &p.id == pid)
                                .and_then(|p| p.area_id.clone()),
                        };
                        self.enqueue_mutation(PendingMutation::DeleteArea(
                            area_id,
                            crate::app::DeleteAreaMode::MoveContentsThenDelete { new_area_id },
                        ));
                        self.input_mode = InputMode::Normal;
                        self.move_modal.search.clear();
                    } else if !self.marks.is_empty() {
                        self.enqueue_bulk(crate::core::commands::BulkAction::Move(
                            target.location_target(),
                        ));
                        self.input_mode = InputMode::Normal;
                        self.move_modal.search.clear();
                    } else if let Some(i) = self.task_list.state.selected() {
                        let items = self.get_grouped_tasks();
                        if let Some(DisplayItem::Task(task)) = items.get(i) {
                            self.enqueue_mutation(PendingMutation::MoveTask(
                                task.id.clone(),
                                target,
                            ));
                            self.input_mode = InputMode::Normal;
                            self.move_modal.search.clear();
                        }
                    }
                }
            }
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
                            let target =
                                self.move_modal.items[self.move_modal.filtered[clicked]].clone();
                            if let Some(i) = self.task_list.state.selected() {
                                let items = self.get_grouped_tasks();
                                if let Some(DisplayItem::Task(task)) = items.get(i) {
                                    self.enqueue_mutation(PendingMutation::MoveTask(
                                        task.id.clone(),
                                        target,
                                    ));
                                    self.input_mode = InputMode::Normal;
                                    self.move_modal.search.clear();
                                }
                            }
                        }
                    }
                } else {
                    self.input_mode = InputMode::Normal;
                    self.move_modal.search.clear();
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
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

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
