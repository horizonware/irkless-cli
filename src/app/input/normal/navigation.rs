//! Movement and pane focus: cursor movement (`j` `k` `g` `G`), leap (`;`),
//! the forecast date strip (`H` `L`; elsewhere they nest / detach, see
//! `nesting`) and pane focus/resize (`h` `l` `<` `>` arrows, `Tab`).

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::{App, ForecastMode, PendingMutation, SidebarItem, SidebarView};
use crate::core::month;

impl App {
    /// Cursor movement within the focused pane, plus the forecast date strip.
    ///
    /// Returns `true` when the key was consumed.
    pub(super) fn handle_move_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('H') => {
                if self.chord.c {
                    self.chord.c = false;
                    self.open_create_header_modal();
                } else if self.sidebar.view == SidebarView::Forecast {
                    // Shift+H: move date strip selection left (earlier date)
                    use chrono::{Duration, Local};
                    let today = Local::now().date_naive();
                    let strip_start = today - Duration::days(2);
                    if let Some(current) = self.forecast.selected_date {
                        let new_date = current - Duration::days(1);
                        if new_date >= strip_start {
                            self.forecast.selected_date = Some(new_date);
                        }
                    } else {
                        self.forecast.selected_date = Some(today);
                    }
                    self.forecast.mode = ForecastMode::Interval;
                    self.task_list.state.select(Some(0));
                } else if !self.is_trash_view() {
                    // Shift+H: detach the focused subtask (`cli-subtasks`).
                    self.detach_focused_task();
                }
            }
            // The `g` chord. Its `x` / `p` arms come ahead of bare `x` (mark)
            // and `p` (add to plan), which only run with no chord armed.
            KeyCode::Char('g') => self.handle_g_chord_key(key),
            KeyCode::Char('x' | 'p') if self.chord.g => self.handle_g_chord_key(key),
            KeyCode::Char('G') => {
                self.chord.g = false;
                // G: go to bottom
                if self.selected_column == 0 {
                    self.sidebar.index = self.sidebar.items.len().saturating_sub(1);
                    // Skip spacers/dividers at bottom
                    while self.sidebar.index > 0
                        && matches!(
                            self.sidebar.items.get(self.sidebar.index),
                            Some(SidebarItem::Divider)
                        )
                    {
                        self.sidebar.index -= 1;
                    }
                    self.task_list.state.select(Some(0));
                    self.update_info_items();
                } else if self.selected_column == 1 {
                    let items = self.get_grouped_tasks();
                    let grouped = self.status_grouping_active();
                    let mut idx = items.len().saturating_sub(1);
                    while idx > 0 && !items.get(idx).is_some_and(|i| i.is_selectable(grouped)) {
                        idx -= 1;
                    }
                    self.task_list.state.select(Some(idx));
                    self.update_info_items();
                }
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.chord.g = false;
                self.chord.m = false;
                self.chord.z = false;
                self.move_selection(1);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.chord.g = false;
                self.chord.m = false;
                self.chord.z = false;
                self.move_selection(-1);
            }
            KeyCode::Char('L') => {
                // Shift+L: move date strip selection right (later date)
                if self.sidebar.view == SidebarView::Forecast {
                    use chrono::{Duration, Local};
                    let today = Local::now().date_naive();
                    let strip_start = today - Duration::days(2);
                    let strip_end = strip_start + Duration::days(13);
                    if let Some(current) = self.forecast.selected_date {
                        let new_date = current + Duration::days(1);
                        if new_date <= strip_end {
                            self.forecast.selected_date = Some(new_date);
                        }
                    } else {
                        // Start from today
                        self.forecast.selected_date = Some(today);
                    }
                    self.forecast.mode = ForecastMode::Interval;
                    self.task_list.state.select(Some(0));
                } else if !self.is_trash_view() {
                    // Shift+L: nest under the task above (`cli-subtasks`).
                    self.nest_focused_task();
                }
            }
            KeyCode::Char(';') => self.enter_leap_mode(),
            _ => return false,
        }
        true
    }

    /// Pane focus and pane-edge resizing.
    ///
    /// Returns `true` when the key was consumed.
    pub(super) fn handle_pane_key(&mut self, key: KeyEvent) -> bool {
        let handled = self.handle_pane_key_inner(key);
        // The project info pane is only the subject while it has focus.
        if self.selected_column != 2 {
            self.attach.project_focus = None;
        }
        handled
    }

    /// One pane to the left; from a project's info pane (entered with `Enter`
    /// in the sidebar) that is back to the sidebar, not the task list.
    fn step_pane_left(&mut self) {
        self.selected_column = if self.project_info_focus().is_some() {
            0
        } else {
            self.selected_column.saturating_sub(1)
        };
    }

    fn handle_pane_key_inner(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('h') => {
                self.step_pane_left();
                self.save_workspace();
                // Trigger image preview update when entering info panel
                if self.selected_column == 2 {
                    self.enqueue_mutation(PendingMutation::ImagePreview);
                }
            }
            KeyCode::Char('<') => {
                // Edge semantics: `<` moves the focused pane's inner edge left.
                // Sidebar focused → sidebar shrinks; info focused → info grows.
                if self.move_focused_edge_left() {
                    self.save_workspace();
                }
            }
            KeyCode::Char('>') => {
                // Edge semantics: `>` moves the focused pane's inner edge right.
                // Sidebar focused → sidebar grows; info focused → info shrinks.
                if self.move_focused_edge_right() {
                    self.save_workspace();
                }
            }
            KeyCode::Left => {
                // In Forecast sidebar: navigate calendar month backward
                if self.sidebar.view == SidebarView::Forecast && self.selected_column == 0 {
                    self.forecast.calendar_month =
                        month::prev_month_start(self.forecast.calendar_month);
                    self.rebuild_sidebar();
                } else {
                    self.step_pane_left();
                    self.save_workspace();
                    if self.selected_column == 2 {
                        self.enqueue_mutation(PendingMutation::ImagePreview);
                    }
                }
            }
            KeyCode::Char('l') => {
                self.selected_column = (self.selected_column + 1).min(2);
                self.save_workspace();
                // Trigger image preview update when entering info panel
                if self.selected_column == 2 {
                    self.enqueue_mutation(PendingMutation::ImagePreview);
                }
            }
            KeyCode::Right => {
                // In Forecast sidebar: navigate calendar month forward
                if self.sidebar.view == SidebarView::Forecast && self.selected_column == 0 {
                    self.forecast.calendar_month =
                        month::next_month_start(self.forecast.calendar_month);
                    self.rebuild_sidebar();
                } else {
                    self.selected_column = (self.selected_column + 1).min(2);
                    self.save_workspace();
                    if self.selected_column == 2 {
                        self.enqueue_mutation(PendingMutation::ImagePreview);
                    }
                }
            }
            KeyCode::Tab => {
                self.selected_column = (self.selected_column + 1) % 3;
                // Trigger image preview update when entering info panel
                if self.selected_column == 2 {
                    self.enqueue_mutation(PendingMutation::ImagePreview);
                }
            }
            _ => return false,
        }
        true
    }

    /// The `g` chord: `g g` (top), `g x` (open the notes link), `g p` (swap
    /// Today ⇄ last plan); a lone `g` arms it.
    fn handle_g_chord_key(&mut self, key: KeyEvent) {
        match key.code {
            // `g x`: open the first link in the focused task's notes (vim's
            // open-URL chord).
            KeyCode::Char('x') if self.chord.g => {
                self.chord.g = false;
                self.open_notes_link();
            }
            // `g p`: swap Today ⇄ the last plan (`plans-slot-toggle`). Inert in
            // the read-mostly Trash view, like the other plan keys, but still
            // claimed so the chord clears.
            KeyCode::Char('p') if self.chord.g => {
                self.chord.g = false;
                if !self.is_trash_view() {
                    self.toggle_today_slot();
                }
            }
            KeyCode::Char('g') => {
                if self.chord.g {
                    // gg: go to top
                    self.chord.g = false;
                    if self.selected_column == 0 {
                        self.sidebar.index = 0;
                        // Skip spacers/dividers at top
                        while self.sidebar.index < self.sidebar.items.len()
                            && matches!(
                                self.sidebar.items.get(self.sidebar.index),
                                Some(SidebarItem::Divider)
                            )
                        {
                            self.sidebar.index += 1;
                        }
                        self.task_list.state.select(Some(0));
                        self.update_info_items();
                    } else if self.selected_column == 1 {
                        let items = self.get_grouped_tasks();
                        let grouped = self.status_grouping_active();
                        let mut idx = 0;
                        while idx < items.len() && !items[idx].is_selectable(grouped) {
                            idx += 1;
                        }
                        self.task_list.state.select(Some(idx));
                        self.update_info_items();
                    }
                } else {
                    self.chord.clear();
                    self.chord.g = true;
                }
            }
            _ => {}
        }
    }
}
