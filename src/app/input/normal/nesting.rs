//! Direct nest / detach keys (`cli-subtasks` *Nest And Detach Keys*): `L`
//! nests the focused task under the nearest preceding top-level row, `H`
//! detaches a focused subtask. Normal mode, task column, outside Forecast
//! (where `H`/`L` step the date strip) and outside Trash. Both commit
//! through the reorder mutation, so each is one undo step.

use crate::app::{App, DisplayItem, PendingMutation, ReorderDrop, status_for_create_location};
use crate::core::rank::{Slot, service};
use crate::core::subtasks::{NestRefusal, can_nest};
use crate::models::Task;

impl App {
    /// The focused task row, if the task column is active.
    fn focused_task_row(&self) -> Option<(usize, Vec<DisplayItem>)> {
        if self.selected_column != 1 {
            return None;
        }
        let i = self.task_list.state.selected()?;
        let items = self.get_grouped_tasks();
        matches!(items.get(i), Some(DisplayItem::Task(_))).then_some((i, items))
    }

    /// `L`: make the focused task the last subtask of the nearest top-level
    /// row above it. Nesting clears its six status flags and gives it the
    /// parent's project/area; its defer date is kept.
    pub(super) fn nest_focused_task(&mut self) {
        if self.refuse_if_marked() {
            return;
        }
        let Some((i, items)) = self.focused_task_row() else {
            return;
        };
        let Some(DisplayItem::Task(task)) = items.get(i) else {
            return;
        };
        let target = items[..i].iter().rev().find_map(|item| match item {
            DisplayItem::Task(t) if !self.renders_as_child(t) => Some(t.id.clone()),
            _ => None,
        });
        let Some(target) = target else {
            self.undo.feedback = Some("Nothing above to nest under".to_string());
            return;
        };
        if task.parent_id.as_deref() == Some(target.as_str()) {
            self.undo.feedback = Some(NestRefusal::TooDeep.message().to_string());
            return;
        }
        if let Err(refusal) = can_nest(&self.data.tasks, &task.id, &target) {
            self.undo.feedback = Some(refusal.message().to_string());
            return;
        }
        if !self.ranks_ready() {
            return;
        }
        let order = service::rank_for_slot(
            &self.data.task_rank_rows(),
            &Slot::NestAppend {
                parent_id: target.clone(),
            },
            std::slice::from_ref(&task.id),
        );
        let parent: Option<&Task> = self.data.tasks.iter().find(|t| t.id == target);
        let (project_id, area_id) = (
            parent.and_then(|p| p.project_id.clone()),
            parent.and_then(|p| p.area_id.clone()),
        );
        self.enqueue_mutation(PendingMutation::ReorderDrop(ReorderDrop::Task {
            task_id: task.id.clone(),
            new_order: order,
            new_project_id: project_id,
            new_area_id: area_id,
            new_parent: Some(Some(target)),
            restore_status: None,
            carried: vec![],
        }));
    }

    /// `H`: detach the focused subtask. It takes the status a task created in
    /// this view would get, keeps its container, and sits directly after its
    /// former parent's block.
    pub(super) fn detach_focused_task(&mut self) {
        if self.refuse_if_marked() {
            return;
        }
        let Some((i, items)) = self.focused_task_row() else {
            return;
        };
        let Some(DisplayItem::Task(task)) = items.get(i) else {
            return;
        };
        let Some(parent_id) = task.parent_id.clone() else {
            self.undo.feedback = Some("Not a subtask".to_string());
            return;
        };
        if !self.ranks_ready() {
            return;
        }
        let rows = self.data.task_rank_rows();
        let slot = if rows.iter().any(|r| r.id == parent_id) {
            Slot::Root {
                before_id: Some(parent_id),
                after_id: None,
            }
        } else {
            Slot::tail()
        };
        let order = service::rank_for_slot(&rows, &slot, std::slice::from_ref(&task.id));
        let status = status_for_create_location(self.get_current_sidebar_item());
        self.enqueue_mutation(PendingMutation::ReorderDrop(ReorderDrop::Task {
            task_id: task.id.clone(),
            new_order: order,
            new_project_id: task.project_id.clone(),
            new_area_id: task.area_id.clone(),
            new_parent: Some(None),
            restore_status: Some(status),
            carried: vec![],
        }));
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, DisplayItem, PendingMutation, ReorderDrop, SidebarItem, SidebarView};
    use crate::core::commands::{TaskReorderPatch, reorder_task};
    use crate::models::Task;

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT)
    }

    /// Apply the queued reorder drop as the mutation handler would.
    fn apply_drop(app: &mut App, m: PendingMutation) {
        let PendingMutation::ReorderDrop(ReorderDrop::Task {
            task_id,
            new_order,
            new_project_id,
            new_area_id,
            new_parent,
            restore_status,
            carried,
        }) = m
        else {
            panic!("expected a task reorder drop");
        };
        let patch = TaskReorderPatch {
            order: new_order,
            project_id: new_project_id,
            area_id: new_area_id,
            parent: new_parent,
            restore_status,
            carried,
        };
        reorder_task(
            &mut app.data.tasks,
            &task_id,
            patch,
            "2026-09-14T12:00:00Z",
            None,
        );
    }

    fn t(id: &str, parent: Option<&str>, order: &str) -> Task {
        Task {
            id: id.to_string(),
            title: id.to_string(),
            parent_id: parent.map(str::to_string),
            project_id: Some("p1".to_string()),
            order: Some(order.to_string()),
            ..Task::default()
        }
    }

    fn project_app(tasks: Vec<Task>, focus: &str) -> App {
        let project = crate::models::Project {
            id: "p1".to_string(),
            name: "P".to_string(),
            ..Default::default()
        };
        let mut app = App::new(vec![], vec![project], tasks, vec![], None);
        app.sidebar.items = vec![SidebarItem::Project("p1".into())];
        app.sidebar.index = 0;
        app.selected_column = 1;
        let row = app
            .get_grouped_tasks()
            .iter()
            .position(|i| matches!(i, DisplayItem::Task(t) if t.id == focus))
            .expect("focus row");
        app.task_list.state.select(Some(row));
        app
    }

    fn task(app: &App, id: &str) -> Task {
        app.data.tasks.iter().find(|t| t.id == id).unwrap().clone()
    }

    #[test]
    fn shift_l_nests_under_the_top_level_row_above() {
        let mut app = project_app(
            vec![
                t("a", None, "0|a"),
                Task {
                    is_anytime: true,
                    start_date: Some("2099-01-01".into()),
                    ..t("b", None, "0|b")
                },
            ],
            "b",
        );
        app.handle_normal_key(key('L'));
        let m = app.take_next_mutation().expect("queued");
        apply_drop(&mut app, m);
        let b = task(&app, "b");
        assert_eq!(b.parent_id.as_deref(), Some("a"));
        assert!(!b.is_anytime, "flags cleared");
        assert_eq!(b.start_date.as_deref(), Some("2099-01-01"), "defer kept");
        assert_eq!(b.project_id.as_deref(), Some("p1"));
    }

    #[test]
    fn shift_h_detaches_after_the_former_block_with_the_view_status() {
        let mut app = project_app(
            vec![
                t("p", None, "0|h"),
                t("c1", Some("p"), "0|hi"),
                t("c2", Some("p"), "0|hj"),
                t("r", None, "0|k"),
            ],
            "c1",
        );
        app.handle_normal_key(key('H'));
        let m = app.take_next_mutation().expect("queued");
        let PendingMutation::ReorderDrop(ReorderDrop::Task { ref new_order, .. }) = m else {
            panic!("reorder drop");
        };
        assert!(new_order.as_str() > "0|hj" && new_order.as_str() < "0|k");
        apply_drop(&mut app, m);
        let c1 = task(&app, "c1");
        assert!(c1.parent_id.is_none());
        assert!(c1.is_anytime, "project view creates Anytime");
        assert_eq!(c1.project_id.as_deref(), Some("p1"), "stays in the project");
    }

    #[test]
    fn shift_l_on_a_subtask_under_its_own_parent_is_refused() {
        let mut app = project_app(vec![t("p", None, "0|h"), t("c", Some("p"), "0|hi")], "c");
        app.handle_normal_key(key('L'));
        assert!(!app.has_pending_mutations());
        assert_eq!(
            app.undo.feedback.as_deref(),
            Some("Subtasks nest one level deep")
        );
    }

    #[test]
    fn shift_h_and_l_keep_moving_the_forecast_strip() {
        let mut app = project_app(vec![t("a", None, "0|a"), t("b", None, "0|b")], "b");
        app.sidebar.view = SidebarView::Forecast;
        app.handle_normal_key(key('L'));
        assert!(!app.has_pending_mutations());
        assert!(app.forecast.selected_date.is_some(), "strip moved");
    }

    #[test]
    fn c_then_shift_h_still_opens_the_header_modal() {
        let mut app = project_app(vec![t("a", None, "0|a"), t("b", Some("a"), "0|b")], "b");
        app.handle_normal_key(KeyEvent::new(KeyCode::Char('C'), KeyModifiers::SHIFT));
        app.handle_normal_key(key('H'));
        assert!(!app.has_pending_mutations(), "chord, not a detach");
        assert!(matches!(
            app.input_mode,
            crate::app::InputMode::CreateHeader
        ));
    }
}
