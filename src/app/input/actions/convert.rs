//! Task ⇄ project conversion entry point (`C` then `C`,
//! `add-cli-task-project-conversion`): on a task in the task list it promotes,
//! on a project in the sidebar it demotes. The destination comes from the move
//! picker (`move_modal.for_convert`): areas for a promote, every move target
//! for a demote. A source the shared contract refuses opens nothing and says
//! why.

use crate::app::{App, ConvertPick, DisplayItem, InputMode, MoveTarget, SidebarItem};
use crate::core::commands::{demote_refusal, promote_refusal};

impl App {
    pub(in crate::app::input) fn start_conversion(&mut self) {
        if self.refuse_if_marked() {
            return;
        }
        let pick = match self.selected_column {
            0 => match self.sidebar.items.get(self.sidebar.index) {
                Some(SidebarItem::Project(id) | SidebarItem::ReviewProject(id)) => {
                    let Some(project) = self.data.projects.iter().find(|p| p.id == *id) else {
                        return;
                    };
                    if let Some(refusal) = demote_refusal(project, &self.data.tasks) {
                        self.undo.feedback = Some(refusal.reason().to_string());
                        return;
                    }
                    ConvertPick::Demote(id.clone())
                }
                _ => return,
            },
            1 => {
                let items = self.get_grouped_tasks();
                let Some(DisplayItem::Task(task)) =
                    self.task_list.state.selected().and_then(|i| items.get(i))
                else {
                    return;
                };
                if let Some(refusal) = promote_refusal(task) {
                    self.undo.feedback = Some(refusal.reason().to_string());
                    return;
                }
                ConvertPick::Promote(task.id.clone())
            }
            _ => return,
        };
        if !self.ranks_ready() {
            return;
        }
        self.build_location_items();
        let preselect = match &pick {
            ConvertPick::Promote(task_id) => {
                self.move_modal
                    .items
                    .retain(|t| matches!(t, MoveTarget::NoProject | MoveTarget::Area(..)));
                self.data
                    .tasks
                    .iter()
                    .find(|t| t.id == *task_id)
                    .and_then(|t| t.area_id.clone())
            }
            ConvertPick::Demote(project_id) => {
                // Not into itself.
                self.move_modal
                    .items
                    .retain(|t| !matches!(t, MoveTarget::Project(id, ..) if id == project_id));
                self.data
                    .projects
                    .iter()
                    .find(|p| p.id == *project_id)
                    .and_then(|p| p.area_id.clone())
            }
        };
        self.move_modal.filtered = (0..self.move_modal.items.len()).collect();
        self.move_modal.search.clear();
        self.move_modal.selected = preselect
            .and_then(|area| {
                self.move_modal
                    .items
                    .iter()
                    .position(|t| matches!(t, MoveTarget::Area(id, _) if *id == area))
            })
            .unwrap_or(0);
        self.move_modal.for_convert = Some(pick);
        self.input_mode = InputMode::MoveTask;
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, DisplayItem, InputMode, PendingMutation, SidebarItem};
    use crate::core::commands::LocationTarget;
    use crate::models::{Area, Project, Task};

    /// Through the full key path: the chord-clearing guard runs first.
    fn convert(app: &mut App) {
        app.handle_key(KeyEvent::new(KeyCode::Char('C'), KeyModifiers::SHIFT));
        app.handle_key(KeyEvent::new(KeyCode::Char('C'), KeyModifiers::SHIFT));
    }

    fn app(task: Task) -> App {
        let area = Area {
            id: "work".to_string(),
            name: "Work".to_string(),
            ..Area::default()
        };
        let project = Project {
            id: "site".to_string(),
            name: "Site".to_string(),
            area_id: Some("work".to_string()),
            ..Project::default()
        };
        let mut app = App::new(vec![area], vec![project], vec![task], vec![], None);
        app.rebuild_sidebar();
        app
    }

    fn focus_task(app: &mut App) {
        app.selected_column = 1;
        let idx = app
            .get_grouped_tasks()
            .iter()
            .position(|i| matches!(i, DisplayItem::Task(_)))
            .expect("a task row");
        app.task_list.state.select(Some(idx));
    }

    fn inbox_task(extra: impl FnOnce(&mut Task)) -> Task {
        let mut t = Task {
            id: "t1".to_string(),
            title: "Plan offsite".to_string(),
            is_in_inbox: true,
            area_id: Some("work".to_string()),
            ..Task::default()
        };
        extra(&mut t);
        t
    }

    #[test]
    fn cc_on_a_task_picks_an_area_then_promotes() {
        let mut app = app(inbox_task(|_| {}));
        focus_task(&mut app);
        convert(&mut app);
        assert!(matches!(app.input_mode, InputMode::MoveTask));
        assert_eq!(app.move_modal.items.len(), 2, "No area + Work only");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(
            matches!(
                app.take_next_mutation(),
                Some(PendingMutation::PromoteTask(id, Some(area))) if id == "t1" && area == "work"
            ),
            "pre-selected the task's area"
        );
        assert!(app.move_modal.for_convert.is_none());
    }

    #[test]
    fn cc_on_a_recurring_task_is_refused_with_a_reason() {
        // A listed recurring row is an instance (templates are never listed).
        let mut app = app(inbox_task(|t| t.template_id = Some("tpl".to_string())));
        focus_task(&mut app);
        convert(&mut app);
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(
            app.undo
                .feedback
                .as_deref()
                .is_some_and(|f| f.contains("Recurring"))
        );
        assert!(!app.has_pending_mutations());
    }

    #[test]
    fn cc_on_a_sidebar_project_demotes_into_the_picked_list() {
        let mut app = app(inbox_task(|_| {}));
        app.selected_column = 0;
        app.sidebar.index = app
            .sidebar
            .items
            .iter()
            .position(|i| *i == SidebarItem::Project("site".to_string()))
            .unwrap();
        convert(&mut app);
        assert!(matches!(app.input_mode, InputMode::MoveTask));
        assert!(
            !app.move_modal
                .items
                .iter()
                .any(|t| matches!(t, crate::app::MoveTarget::Project(id, ..) if id == "site")),
            "never into itself"
        );
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(
            app.take_next_mutation(),
            Some(PendingMutation::DemoteProject(id, LocationTarget::Area(area)))
                if id == "site" && area == "work"
        ));
    }

    #[test]
    fn esc_cancels_without_writing() {
        let mut app = app(inbox_task(|_| {}));
        focus_task(&mut app);
        convert(&mut app);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(app.move_modal.for_convert.is_none());
        assert!(!app.has_pending_mutations());
    }
}
