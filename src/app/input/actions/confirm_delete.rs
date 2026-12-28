//! Confirm-delete modal key handler (`InputMode::ConfirmDelete`). Three
//! options for a live project/area: [M]ove contents elsewhere, [D]elete
//! (trash) everything, [C]ancel. Two for the permanent targets inside
//! Trash: [D]elete permanently, [C]ancel.

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::{App, InputMode};

impl App {
    pub(in crate::app::input) fn handle_confirm_delete_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.modals.confirm_delete = None;
                self.input_mode = InputMode::Normal;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if let Some(st) = self.modals.confirm_delete.as_mut()
                    && st.selected > 0
                {
                    st.selected -= 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if let Some(st) = self.modals.confirm_delete.as_mut()
                    && st.selected + 1 < st.target.option_count()
                {
                    st.selected += 1;
                }
            }
            // Single-letter accelerators mirror the labels.
            KeyCode::Char('m' | 'M') => {
                let Some(st) = self.modals.confirm_delete.as_mut() else {
                    return;
                };
                if st.target.is_permanent() {
                    return; // no "move" option for permanent deletes
                }
                st.selected = 0;
                self.confirm_delete_commit();
            }
            KeyCode::Char('d' | 'D') => {
                if let Some(st) = self.modals.confirm_delete.as_mut() {
                    st.selected = usize::from(!st.target.is_permanent());
                }
                self.confirm_delete_commit();
            }
            KeyCode::Char('c' | 'C') => {
                self.modals.confirm_delete = None;
                self.input_mode = InputMode::Normal;
            }
            KeyCode::Enter => self.confirm_delete_commit(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, ConfirmDeleteState, DeleteTarget, InputMode};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn app_with_confirm_delete(selected: usize) -> App {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.modals.confirm_delete = Some(ConfirmDeleteState {
            target: DeleteTarget::Project("p1".to_string()),
            selected,
        });
        app.input_mode = InputMode::ConfirmDelete;
        app
    }

    #[test]
    fn esc_cancels_and_clears_modal() {
        let mut app = app_with_confirm_delete(0);
        app.handle_confirm_delete_key(key(KeyCode::Esc));
        assert!(app.modals.confirm_delete.is_none());
        assert!(matches!(app.input_mode, InputMode::Normal));
    }

    #[test]
    fn j_and_down_advance_selection_clamped_to_two() {
        let mut app = app_with_confirm_delete(0);
        app.handle_confirm_delete_key(key(KeyCode::Char('j')));
        assert_eq!(app.modals.confirm_delete.as_ref().unwrap().selected, 1);
        app.handle_confirm_delete_key(key(KeyCode::Down));
        assert_eq!(app.modals.confirm_delete.as_ref().unwrap().selected, 2);
        // Already at 2 — further down does not overflow.
        app.handle_confirm_delete_key(key(KeyCode::Down));
        assert_eq!(app.modals.confirm_delete.as_ref().unwrap().selected, 2);
    }

    #[test]
    fn k_and_up_retreat_selection_clamped_to_zero() {
        let mut app = app_with_confirm_delete(2);
        app.handle_confirm_delete_key(key(KeyCode::Char('k')));
        assert_eq!(app.modals.confirm_delete.as_ref().unwrap().selected, 1);
        app.handle_confirm_delete_key(key(KeyCode::Up));
        assert_eq!(app.modals.confirm_delete.as_ref().unwrap().selected, 0);
        // Already at 0 — further up does not underflow.
        app.handle_confirm_delete_key(key(KeyCode::Up));
        assert_eq!(app.modals.confirm_delete.as_ref().unwrap().selected, 0);
    }

    #[test]
    fn c_cancels_without_committing() {
        let mut app = app_with_confirm_delete(1); // even if "delete" highlighted
        app.handle_confirm_delete_key(key(KeyCode::Char('c')));
        assert!(app.modals.confirm_delete.is_none());
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(!app.has_pending_mutations());
    }

    #[test]
    fn d_commits_cascade_delete() {
        let mut app = app_with_confirm_delete(0);
        app.handle_confirm_delete_key(key(KeyCode::Char('d')));
        // Cascade delete enqueues a mutation and returns to Normal.
        assert!(app.has_pending_mutations());
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(app.modals.confirm_delete.is_none());
    }

    #[test]
    fn m_opens_move_modal_subflow_for_project() {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.modals.confirm_delete = Some(ConfirmDeleteState {
            target: DeleteTarget::Project("p1".to_string()),
            selected: 1, // m overrides → selected=0 then commit
        });
        app.input_mode = InputMode::ConfirmDelete;

        app.handle_confirm_delete_key(key(KeyCode::Char('m')));

        assert!(matches!(app.input_mode, InputMode::MoveTask));
        assert_eq!(
            app.move_modal.for_delete_project.as_deref(),
            Some("p1"),
            "sub-flow flag set"
        );
        // Confirm modal stays set so Esc from Move returns here.
        assert!(app.modals.confirm_delete.is_some());
    }

    #[test]
    fn d_on_a_live_project_enqueues_trash_project_cascade() {
        let mut app = app_with_confirm_delete(0);
        app.handle_confirm_delete_key(key(KeyCode::Char('d')));
        let m = app.take_next_mutation().expect("TrashProject queued");
        assert!(matches!(
            m,
            crate::app::PendingMutation::TrashProject(
                ref pid,
                crate::app::DeleteProjectMode::Cascade
            ) if pid == "p1"
        ));
        assert!(matches!(app.input_mode, InputMode::Normal));
    }

    fn app_with_permanent_confirm(target: DeleteTarget) -> App {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.modals.confirm_delete = Some(ConfirmDeleteState {
            target,
            selected: 0,
        });
        app.input_mode = InputMode::ConfirmDelete;
        app
    }

    #[test]
    fn permanent_targets_offer_two_options_and_d_commits_the_delete() {
        let mut app = app_with_permanent_confirm(DeleteTarget::TrashedTask("t1".to_string()));
        // Only [D]elete / [C]ancel: `j` stops at 1, `m` is inert.
        app.handle_confirm_delete_key(key(KeyCode::Char('j')));
        app.handle_confirm_delete_key(key(KeyCode::Char('j')));
        assert_eq!(app.modals.confirm_delete.as_ref().unwrap().selected, 1);
        app.handle_confirm_delete_key(key(KeyCode::Char('m')));
        assert!(app.modals.confirm_delete.is_some(), "no move option");
        assert!(!app.has_pending_mutations());

        // Enter on Cancel (index 1) closes without a mutation.
        app.handle_confirm_delete_key(key(KeyCode::Enter));
        assert!(app.modals.confirm_delete.is_none());
        assert!(!app.has_pending_mutations());

        let mut app = app_with_permanent_confirm(DeleteTarget::TrashedProject("p1".to_string()));
        app.handle_confirm_delete_key(key(KeyCode::Char('D')));
        let m = app.take_next_mutation().expect("PermanentDelete queued");
        assert!(matches!(
            m,
            crate::app::PendingMutation::PermanentDelete(
                crate::core::commands::TrashEntity::Project(ref id)
            ) if id == "p1"
        ));

        let mut app = app_with_permanent_confirm(DeleteTarget::EmptyTrash(vec![]));
        app.handle_confirm_delete_key(key(KeyCode::Enter));
        assert!(matches!(
            app.take_next_mutation(),
            Some(crate::app::PendingMutation::EmptyTrash)
        ));
    }
}
