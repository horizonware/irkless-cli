//! Selection movement shared by the key and mouse handlers: moving through
//! the sidebar or task list, jumping to a GTD view, and the sidebar
//! last-project-in-area test used for drop placement.

use super::super::{App, ForecastMode, MoveTarget, PendingMutation, SidebarItem};

impl App {
    pub(crate) fn move_selection(&mut self, delta: i32) {
        if self.selected_column == 0 {
            // Sidebar navigation - skip Spacer/Divider/ReviewHeader items
            let mut new_index = self.sidebar.index;
            if delta > 0 {
                new_index = (new_index + 1).min(self.sidebar.items.len() - 1);
                // Skip non-selectable items going down
                while new_index < self.sidebar.items.len() - 1
                    && self
                        .sidebar
                        .items
                        .get(new_index)
                        .is_some_and(SidebarItem::is_non_selectable)
                {
                    new_index += 1;
                }
            } else {
                new_index = new_index.saturating_sub(1);
                // Skip non-selectable items going up
                while new_index > 0
                    && self
                        .sidebar
                        .items
                        .get(new_index)
                        .is_some_and(SidebarItem::is_non_selectable)
                {
                    new_index = new_index.saturating_sub(1);
                }
            }
            // If we'd still land on a non-selectable item (e.g. header at index 0), stay put
            if self
                .sidebar
                .items
                .get(new_index)
                .is_some_and(SidebarItem::is_non_selectable)
            {
                return;
            }
            self.sidebar.index = new_index;
            // Sync logbook_filter state when navigating logbook sidebar
            if let Some(SidebarItem::LogbookFilter(filter, _, _)) =
                self.sidebar.items.get(new_index)
            {
                self.filters.logbook = filter.clone();
            }
            // Sync forecast state when navigating forecast sidebar
            match self.sidebar.items.get(new_index) {
                Some(SidebarItem::ForecastInterval(interval, _)) => {
                    self.forecast.interval = interval.clone();
                    self.forecast.extend_weeks = 0;
                    self.forecast.mode = ForecastMode::Interval;
                    self.forecast.selected_date = None;
                }
                Some(SidebarItem::ForecastPast) => {
                    self.forecast.mode = ForecastMode::Past;
                    self.forecast.selected_date = None;
                }
                Some(SidebarItem::ForecastFuture) => {
                    self.forecast.mode = ForecastMode::Future;
                    self.forecast.selected_date = None;
                }
                Some(SidebarItem::ForecastExtend) => {
                    // Extend by 1 week each activation
                    self.forecast.extend_weeks += 1;
                    self.rebuild_sidebar();
                }
                _ => {}
            }
            // Reset task selection when switching sidebar items
            self.task_list.state.select(Some(0));
            self.update_info_items();
        } else if self.selected_column == 1 {
            // Task navigation
            let items = self.get_grouped_tasks();
            if items.is_empty() {
                self.task_list.state.select(None);
                self.update_info_items();
                return;
            }

            let current_i = self.task_list.state.selected().unwrap_or(0);
            let mut new_i = current_i;
            // In a status-grouped list the faded context parents are inert.
            let grouped = self.status_grouping_active();

            if delta > 0 {
                // Move down
                new_i = (new_i + 1).min(items.len() - 1);
                // Skip spacers, headers and inert rows
                while let Some(item) = items.get(new_i) {
                    if item.is_selectable(grouped) {
                        break;
                    }
                    if new_i >= items.len() - 1 {
                        new_i = current_i; // Revert if we hit end and it's a spacer/header
                        break;
                    }
                    new_i += 1;
                }
            } else {
                // Move up
                new_i = new_i.saturating_sub(1);
                // Skip spacers, headers and inert rows
                while let Some(item) = items.get(new_i) {
                    if item.is_selectable(grouped) {
                        break;
                    }
                    if new_i == 0 {
                        new_i = current_i; // Revert if we hit start and it's a spacer/header
                        break;
                    }
                    new_i = new_i.saturating_sub(1);
                }
            }

            self.task_list.state.select(Some(new_i));
            self.update_info_items();
        } else if self.selected_column == 2 {
            // Info navigation
            self.move_info_selection(delta);
            // Mark that we need to update image preview
            self.enqueue_mutation(PendingMutation::ImagePreview);
        }
    }

    /// Navigate to a specific GTD view and focus the task column
    pub(crate) fn goto_gtd_view(&mut self, target: &SidebarItem) {
        // Find the index of the target sidebar item
        if let Some(idx) = self.sidebar.items.iter().position(|item| {
            std::mem::discriminant(item) == std::mem::discriminant(target)
                    // The Today slot: a plan in it answers for Today.
                    || (*target == SidebarItem::Today && matches!(item, SidebarItem::Plan(_)))
        }) {
            self.sidebar.index = idx;
            self.selected_column = 1; // Focus task column
            self.task_list.state.select(Some(0)); // Select first task
            self.update_info_items();
        }
    }

    /// Whether the sidebar row at `item_i` is the last project inside its area
    /// (used for drop placement in the Move modal).
    pub(crate) fn is_last_project_in_area(&self, item_i: usize) -> bool {
        if let MoveTarget::Project(_, _, area_name) = &self.move_modal.items[item_i] {
            if let Some(next_i) = ((item_i + 1)..self.move_modal.items.len()).next() {
                match &self.move_modal.items[next_i] {
                    MoveTarget::Project(_, _, next_area) => {
                        return area_name != next_area;
                    }
                    MoveTarget::Area(_, _) | MoveTarget::NoProject | MoveTarget::Inbox => {
                        return true;
                    }
                }
            }
            true // Last item overall
        } else {
            false
        }
    }
}
