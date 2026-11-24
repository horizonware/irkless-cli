//! Selection, filtering, and reorder helpers for `App`.

use crate::app::{App, TaskFilter};

impl App {
    pub(crate) fn reset_task_selection(&mut self) {
        self.task_list.state.select(Some(0));
        self.update_info_items();
    }

    pub(crate) fn set_task_filter(&mut self, filter: TaskFilter) {
        self.filters.status = filter;
        self.task_list.state.select(Some(0));
        self.update_info_items();
        self.save_workspace();
    }

    pub(crate) fn reorder_task(&mut self, delta: i32) {
        if self.selected_column == 1 && self.refuse_if_marked() {
            return;
        }
        if self.selected_column == 1 {
            if self.reorder.drag.is_some() || self.enter_task_drag_mode() {
                self.drag_move(delta);
            }
        } else if self.selected_column == 0
            && (self.reorder.drag.is_some() || self.enter_sidebar_drag_mode())
        {
            self.sidebar_drag_move(delta);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::{App, TaskFilter};
    use crate::models::Task;

    fn task(id: &str) -> Task {
        Task {
            id: id.to_string(),
            title: id.to_string(),
            is_in_inbox: true,
            ..Task::default()
        }
    }

    #[test]
    fn set_task_filter_updates_filter_and_resets_selection() {
        let mut app = App::new(
            vec![],
            vec![],
            vec![task("t1"), task("t2"), task("t3")],
            vec![],
            None,
        );
        app.task_list.state.select(Some(2));

        app.set_task_filter(TaskFilter::Available);

        assert!(matches!(app.filters.status, TaskFilter::Available));
        assert_eq!(app.task_list.state.selected(), Some(0));
    }

    #[test]
    fn reset_task_selection_jumps_to_top() {
        let mut app = App::new(vec![], vec![], vec![task("t1"), task("t2")], vec![], None);
        app.task_list.state.select(Some(1));

        app.reset_task_selection();

        assert_eq!(app.task_list.state.selected(), Some(0));
    }
}
