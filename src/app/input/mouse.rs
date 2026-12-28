//! Mouse handling. `handle_mouse_event` routes by input mode, then by which
//! pane rect the pointer is over; one helper per click target keeps each
//! branch readable. Rects come from `App::rects`, refreshed every render.

use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use std::time::Instant;

use crate::core::month;

use super::super::{
    App, DisplayItem, ForecastMode, InputMode, PendingMutation, SIDEBAR_VIEW_BOTTOM_BAR,
    SidebarItem, SidebarView,
};

impl App {
    pub(crate) fn handle_mouse_event(&mut self, mouse: MouseEvent) {
        // Moves and scrolling change nothing, and come in floods.
        if matches!(mouse.kind, MouseEventKind::Down(_) | MouseEventKind::Up(_)) {
            self.with_forms_stopped(None, |app| app.dispatch_mouse(mouse));
            self.start_waiting_after_a_form();
        } else {
            self.dispatch_mouse(mouse);
        }
    }

    fn dispatch_mouse(&mut self, mouse: MouseEvent) {
        // A click or scroll cancels any pending key chord; a bare move doesn't.
        if !matches!(mouse.kind, MouseEventKind::Moved) {
            self.chord.clear();
        }
        if self.theme_picker.visible {
            self.handle_theme_picker_mouse(mouse);
            return;
        }

        if matches!(self.input_mode, InputMode::EmojiPicker) {
            self.handle_emoji_picker_mouse(mouse);
            return;
        }

        if matches!(self.input_mode, InputMode::AttachPrompt) {
            self.handle_attach_prompt_mouse(mouse);
            return;
        }

        if matches!(self.input_mode, InputMode::AttachmentViewer) {
            match mouse.kind {
                MouseEventKind::ScrollUp => self.scroll_attachment_viewer(-3),
                MouseEventKind::ScrollDown => self.scroll_attachment_viewer(3),
                _ => {}
            }
            return;
        }

        if !matches!(
            self.input_mode,
            InputMode::Normal | InputMode::MoveTask | InputMode::CreateTask
        ) {
            return;
        }

        let col = mouse.column;
        let row = mouse.row;

        // Handle move modal mouse events
        if matches!(self.input_mode, InputMode::MoveTask) {
            self.handle_move_task_mouse(mouse);
            return;
        }

        // Handle create task modal mouse events
        if matches!(self.input_mode, InputMode::CreateTask) {
            self.handle_create_task_mouse(mouse);
            self.open_requested_repeat_editor();
            return;
        }
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => self.handle_left_click(col, row),
            MouseEventKind::ScrollUp => self.handle_scroll(col, row, -1),
            MouseEventKind::ScrollDown => self.handle_scroll(col, row, 1),
            _ => {}
        }
    }

    /// Left click: the two bottom shortcut bars get first refusal, then the
    /// click is routed to whichever pane rect contains it.
    fn handle_left_click(&mut self, col: u16, row: u16) {
        if self.bottom_bar_click(col, row) {
            return;
        }
        if Self::is_in_rect(col, row, self.rects.sidebar) {
            self.sidebar_click(col, row);
        } else if self.rects.review_button.width > 0
            && Self::is_in_rect(col, row, self.rects.review_button)
        {
            // Click on "Mark Reviewed" button
            if self.holds_view_click_back() {
                return;
            }
            if self.sidebar.view == SidebarView::Review
                && let Some(SidebarItem::ReviewProject(project_id)) =
                    self.sidebar.items.get(self.sidebar.index).cloned()
            {
                self.enqueue_mutation(PendingMutation::MarkReviewed(project_id));
            }
        } else if Self::is_in_rect(col, row, self.rects.tasks) {
            self.tasks_pane_click(col, row);
        } else if Self::is_in_rect(col, row, self.rects.info) {
            // An attachment row or *Attach file…* acts; elsewhere the click
            // just focuses the pane.
            if !self.info_attachment_click(col, row) {
                self.selected_column = 2;
            }
        }
    }

    /// The sidebar and tasks bottom shortcut bars. Returns `true` when the
    /// click landed on either bar row, whether or not it hit a shortcut.
    fn bottom_bar_click(&mut self, col: u16, row: u16) -> bool {
        // Bottom bar shortcut clicks (sidebar + tasks)
        let sidebar_bottom = (self.rects.sidebar.y + self.rects.sidebar.height).saturating_sub(1);
        let tasks_bottom = (self.rects.tasks.y + self.rects.tasks.height).saturating_sub(1);

        if row == sidebar_bottom && Self::is_in_rect(col, row, self.rects.sidebar) {
            // Matches `title_bottom`: ` {key} {icon}` per view, plus one extra space between items.
            let start_x = self.rects.sidebar.x + 1;
            let rel = col.saturating_sub(start_x) as usize;
            let mut offset = 0usize;
            let n = SIDEBAR_VIEW_BOTTOM_BAR.len();
            for (i, &(key, icon)) in SIDEBAR_VIEW_BOTTOM_BAR.iter().enumerate() {
                let seg = format!(" {key} {icon}");
                let w = unicode_width::UnicodeWidthStr::width(seg.as_str());
                if rel >= offset && rel < offset + w {
                    let ch = key.chars().next().unwrap_or_default();
                    let key_event = KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE);
                    self.handle_key(key_event);
                    return true;
                }
                offset += w;
                if i + 1 < n {
                    offset += 1; // inter-item gap: not part of any shortcut
                }
            }
            true
        } else if row == tasks_bottom && Self::is_in_rect(col, row, self.rects.tasks) {
            // Tasks bottom bar: " n New  e Edit  / Find  ␣ Complete  m Move  T Theme  ? Help "
            let labels: &[(&str, KeyCode, KeyModifiers)] = &[
                ("n New  ", KeyCode::Char('n'), KeyModifiers::NONE),
                ("e Edit  ", KeyCode::Char('e'), KeyModifiers::NONE),
                ("/ Find  ", KeyCode::Char('/'), KeyModifiers::NONE),
                ("␣ Complete  ", KeyCode::Char(' '), KeyModifiers::NONE),
                ("m Move  ", KeyCode::Char('m'), KeyModifiers::NONE),
                ("T Theme  ", KeyCode::Char('T'), KeyModifiers::SHIFT),
                ("? Help ", KeyCode::Char('?'), KeyModifiers::SHIFT),
            ];
            let start_x = self.rects.tasks.x + 2;
            let rel = col.saturating_sub(start_x) as usize;
            let mut offset = 0;
            for &(text, key, modifiers) in labels {
                // ␣ is 3 bytes but 1 display cell
                let w = unicode_width::UnicodeWidthStr::width(text);
                if rel >= offset && rel < offset + w {
                    // Ensure selected_column is tasks before triggering
                    self.selected_column = 1;
                    let key_event = KeyEvent::new(key, modifiers);
                    self.handle_key(key_event);
                    return true;
                }
                offset += w;
            }
            true
        } else {
            false
        }
    }

    /// Click inside the sidebar: pick the item under the pointer (the forecast
    /// calendar is multi-line, so rows are counted item by item) and sync the
    /// view state that keyboard navigation would have synced.
    fn sidebar_click(&mut self, col: u16, row: u16) {
        self.selected_column = 0;
        let visual_row = row.saturating_sub(self.rects.sidebar.y + 1) as usize;
        let mut item_index = None;
        let mut running_row = 0usize;
        for (idx, item) in self.sidebar.items.iter().enumerate() {
            let item_height = if matches!(item, SidebarItem::ForecastCalendar) {
                // Calendar is multi-line: header + weekday + the week rows of
                // the month it shows (the navigated one, as rendered).
                2 + month::month_grid_weeks(self.forecast.calendar_month) as usize
            } else {
                1
            };
            if visual_row >= running_row && visual_row < running_row + item_height {
                item_index = Some(idx);
                break;
            }
            running_row += item_height;
        }
        if let Some(idx) = item_index {
            // Handle calendar chevron clicks
            if matches!(
                self.sidebar.items.get(idx),
                Some(SidebarItem::ForecastCalendar)
            ) {
                // Every item above the calendar is one row high, so the
                // calendar's first (header) row is at `idx`.
                let row_within_cal = visual_row.saturating_sub(idx);
                if row_within_cal == 0 {
                    // Header row — left half = prev month, right half = next month
                    let sidebar_inner_x = self.rects.sidebar.x + 1; // inside border
                    let sidebar_inner_w = self.rects.sidebar.width.saturating_sub(2);
                    let mid = sidebar_inner_x + sidebar_inner_w / 2;
                    let cur = self.forecast.calendar_month;
                    self.forecast.calendar_month = if col < mid {
                        month::prev_month_start(cur)
                    } else {
                        month::next_month_start(cur)
                    };
                    self.rebuild_sidebar();
                }
                // Other calendar rows: ignore clicks (for now)
            } else if matches!(self.sidebar.items.get(idx), Some(SidebarItem::TrashBack)) {
                self.go_back_from_trash();
            } else if !matches!(self.sidebar.items.get(idx), Some(SidebarItem::Divider)) {
                self.sidebar.index = idx;
                // Sync forecast state on click (matches keyboard navigation behaviour)
                match self.sidebar.items.get(idx) {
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
                        self.forecast.extend_weeks += 1;
                        self.rebuild_sidebar();
                    }
                    _ => {}
                }
                // Sync logbook filter on click
                if let Some(SidebarItem::LogbookFilter(filter, _, _)) = self.sidebar.items.get(idx)
                {
                    self.filters.logbook = filter.clone();
                }
                self.task_list.state.select(Some(0));
                self.update_info_items();
            }
        }
    }

    /// Click inside the tasks pane: focus it, then the forecast date strip,
    /// the completion circle, or task selection / double-click-to-edit.
    fn tasks_pane_click(&mut self, col: u16, row: u16) {
        // Focus tasks pane on any click
        self.selected_column = 1;
        // In Forecast view, check if click is on the date strip (header area)
        if self.sidebar.view == SidebarView::Forecast {
            for (date, rect) in &self.forecast.strip_rects.clone() {
                if Self::is_in_rect(col, row, *rect) {
                    // Toggle selection: clicking same date deselects
                    if self.forecast.selected_date == Some(*date) {
                        self.forecast.selected_date = None;
                    } else {
                        self.forecast.selected_date = Some(*date);
                        self.forecast.mode = ForecastMode::Interval;
                    }
                    self.task_list.state.select(Some(0));
                    return;
                }
            }
        }

        // Click on tasks pane - account for border (1 row top) and header height
        let inner_row =
            row.saturating_sub(self.rects.tasks.y + 1 + self.rects.tasks_header_height) as usize;
        let inner_col = col.saturating_sub(self.rects.tasks.x + 1) as usize;
        let items = self.get_grouped_tasks();

        // Calculate which item index this row corresponds to
        // (offset by the current scroll position)
        let offset = self.task_list.state.offset();
        let clicked_index = offset + inner_row;

        // Inert rows (a grouped list's faded context parents) take no clicks.
        if clicked_index < items.len()
            && items[clicked_index].is_selectable(self.status_grouping_active())
            && let Some(DisplayItem::Task(task)) = items.get(clicked_index)
        {
            // Check if click is on the completion circle (first ~4 chars: "  X ")
            // Headers are non-interactive — never trigger completion, and nor
            // do trashed rows (Trash view, Left Inbox Deleted group).
            if inner_col <= 4 && !task.is_header() {
                if task.is_trashed || self.holds_click_back(clicked_index) {
                    return;
                }
                self.request_completion(task.id.clone());
            } else {
                // Double-click detection: same index within 400ms
                let is_double = if let (Some(prev_time), Some(prev_idx)) =
                    (self.click.last_time, self.click.last_index)
                {
                    prev_idx == clicked_index && prev_time.elapsed().as_millis() < 400
                } else {
                    false
                };

                self.task_list.state.select(Some(clicked_index));
                self.selected_column = 1;
                self.update_info_items();

                if is_double {
                    // Open edit modal (same as pressing 'e')
                    self.click.last_time = None;
                    self.click.last_index = None;
                    let key = KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE);
                    self.handle_key(key);
                    return;
                }

                self.click.last_time = Some(Instant::now());
                self.click.last_index = Some(clicked_index);
            }
        }
    }

    /// Wheel scroll: move the selection in whichever pane is under the pointer.
    fn handle_scroll(&mut self, col: u16, row: u16, delta: i32) {
        if Self::is_in_rect(col, row, self.rects.sidebar) {
            self.selected_column = 0;
            self.move_selection(delta);
        } else if Self::is_in_rect(col, row, self.rects.tasks) {
            self.selected_column = 1;
            self.move_selection(delta);
        } else if Self::is_in_rect(col, row, self.rects.info) {
            self.selected_column = 2;
            self.move_info_selection(delta);
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::layout::Rect;

    use crate::app::{App, DisplayItem, SidebarItem, SidebarView};
    use crate::core::month;
    use crate::models::Task;

    fn click(app: &mut App, column: u16, row: u16) {
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        });
    }

    #[test]
    fn a_click_below_a_navigated_calendar_hits_the_row_drawn_there() {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.sidebar.view = SidebarView::Forecast;
        app.rects.sidebar = Rect::new(0, 0, 32, 40);
        app.rects.tasks = Rect::new(32, 0, 80, 40);
        // Navigate to a month whose grid has a different number of weeks
        // than today's, so the two possible calendar heights disagree.
        let today = chrono::Local::now().date_naive();
        let mut shown = month::next_month_start(today);
        while month::month_grid_weeks(shown) == month::month_grid_weeks(today) {
            shown = month::next_month_start(shown);
        }
        app.forecast.calendar_month = shown;
        app.rebuild_sidebar();
        let cal = app
            .sidebar
            .items
            .iter()
            .position(|i| matches!(i, SidebarItem::ForecastCalendar))
            .unwrap();
        let next = cal + 2; // past the divider under the calendar
        assert!(matches!(
            app.sidebar.items[next],
            SidebarItem::ForecastInterval(..)
        ));
        // Rows above the calendar are one high; the calendar is header +
        // weekday line + its week rows; then one divider row.
        let height = 2 + month::month_grid_weeks(shown) as usize;
        let visual_row = cal + height + 1;

        click(&mut app, 5, 1 + u16::try_from(visual_row).unwrap());

        assert_eq!(app.sidebar.index, next);
    }

    #[test]
    fn the_completion_circle_of_a_trashed_row_does_nothing() {
        // A Left Inbox Deleted row is a trashed task (`cli-inbox-departures`).
        let task = |trashed| Task {
            id: "t1".to_string(),
            title: "task".to_string(),
            is_in_inbox: true,
            is_trashed: trashed,
            ..Task::default()
        };
        let mut app = App::new(vec![], vec![], vec![task(false)], vec![], None);
        app.sidebar.items = vec![SidebarItem::Inbox];
        app.sidebar.index = 0;
        app.seed_inbox_watch();
        app.replace_tasks(vec![task(true)]);
        app.rects.sidebar = Rect::new(0, 0, 32, 40);
        app.rects.tasks = Rect::new(32, 0, 80, 40);
        let row = app
            .get_grouped_tasks()
            .iter()
            .position(|i| matches!(i, DisplayItem::Task(t) if t.is_inbox_departure))
            .expect("Deleted row listed");
        let y = 1 + app.rects.tasks_header_height + u16::try_from(row).unwrap();

        click(&mut app, 32 + 1 + 2, y);

        assert!(!app.has_pending_mutations(), "no completion queued");
    }
}
