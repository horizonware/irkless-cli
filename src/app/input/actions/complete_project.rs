//! Project completion (`add-cli-project-completion`; web
//! `useProjectCompletionController`). `Space` on a sidebar or Review project
//! completes it — through a choice when it still has open tasks: `c` complete
//! them all, `t` move them to Trash, `Esc` cancel. `Space` on a completed
//! project, or on a logged one in the Logbook, reopens it.

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::{App, InputMode, PendingMutation};
use crate::core::commands::{ProjectCompletion, project_needs_completion_choice};

impl App {
    /// Complete or reopen `project_id`, asking first when open tasks remain.
    pub(in crate::app::input) fn request_project_completion(&mut self, project_id: String) {
        let Some(project) = self.data.projects.iter().find(|p| p.id == project_id) else {
            return;
        };
        if project.is_trashed {
            return;
        }
        if project.is_completed || project.is_logged {
            self.enqueue_mutation(PendingMutation::ReopenProject(project_id));
        } else if project_needs_completion_choice(
            &self.data.projects,
            &self.data.tasks,
            &project_id,
        ) {
            self.modals.complete_project = Some(project_id);
            self.input_mode = InputMode::CompleteProject;
        } else {
            self.enqueue_mutation(PendingMutation::CompleteProject(project_id, None));
        }
    }

    pub(in crate::app::input) fn handle_complete_project_key(&mut self, key: KeyEvent) {
        let choice = match key.code {
            KeyCode::Char('c') => Some(ProjectCompletion::CompleteAll),
            KeyCode::Char('t') => Some(ProjectCompletion::TrashRemaining {
                batch_id: uuid::Uuid::new_v4().to_string(),
            }),
            KeyCode::Esc => None,
            _ => return,
        };
        let project = self.modals.complete_project.take();
        self.input_mode = InputMode::Normal;
        if let (Some(id), Some(choice)) = (project, choice) {
            self.enqueue_mutation(PendingMutation::CompleteProject(id, Some(choice)));
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, InputMode, PendingMutation, SidebarItem};
    use crate::core::commands::ProjectCompletion;
    use crate::models::{Project, Task};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn app(open_task: bool, completed: bool) -> App {
        let tasks = if open_task {
            vec![Task {
                id: "t1".to_string(),
                title: "Venue".to_string(),
                project_id: Some("p1".to_string()),
                ..Task::default()
            }]
        } else {
            vec![]
        };
        let mut app = App::new(vec![], vec![], tasks, vec![], None);
        app.replace_projects(vec![Project {
            id: "p1".to_string(),
            name: "Offsite".to_string(),
            is_completed: completed,
            ..Project::default()
        }]);
        app.rebuild_sidebar();
        app.selected_column = 0;
        app.sidebar.index = app
            .sidebar
            .items
            .iter()
            .position(|i| *i == SidebarItem::Project("p1".to_string()))
            .expect("project row");
        app
    }

    #[test]
    fn space_completes_a_project_without_open_tasks() {
        let mut app = app(false, false);
        app.handle_key(key(KeyCode::Char(' ')));
        assert!(matches!(
            app.take_next_mutation(),
            Some(PendingMutation::CompleteProject(id, None)) if id == "p1"
        ));
    }

    #[test]
    fn open_tasks_ask_and_c_completes_all() {
        let mut app = app(true, false);
        app.handle_key(key(KeyCode::Char(' ')));
        assert!(matches!(app.input_mode, InputMode::CompleteProject));
        assert!(!app.has_pending_mutations(), "nothing until a choice");
        app.handle_key(key(KeyCode::Char('c')));
        assert!(matches!(
            app.take_next_mutation(),
            Some(PendingMutation::CompleteProject(
                _,
                Some(ProjectCompletion::CompleteAll)
            ))
        ));
    }

    #[test]
    fn t_trashes_remaining_and_esc_cancels() {
        let mut app = app(true, false);
        app.handle_key(key(KeyCode::Char(' ')));
        app.handle_key(key(KeyCode::Char('t')));
        assert!(matches!(
            app.take_next_mutation(),
            Some(PendingMutation::CompleteProject(
                _,
                Some(ProjectCompletion::TrashRemaining { .. })
            ))
        ));
        app.handle_key(key(KeyCode::Char(' ')));
        app.handle_key(key(KeyCode::Esc));
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(!app.has_pending_mutations());
    }

    #[test]
    fn space_on_a_completed_project_reopens_it() {
        let mut app = app(true, true);
        app.handle_key(key(KeyCode::Char(' ')));
        assert!(matches!(
            app.take_next_mutation(),
            Some(PendingMutation::ReopenProject(id)) if id == "p1"
        ));
    }
}
