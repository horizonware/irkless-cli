//! Editing and lookup: open the task form (`e`), search (`/`) and the
//! inline tag picker (`#`, plus macOS Opt-3 which produces it).

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use chrono::Utc;
use edtui::{EditorEventHandler, EditorState};

use crate::app::{
    App, CalendarTarget, DisplayItem, InlineTagPickerState, InputMode, SidebarItem, SidebarView,
    TaskFormField, TaskFormState,
};

impl App {
    /// Editing and lookup keys: `e`, `/`, and the tag picker (`#` / Opt-3).
    ///
    /// Returns `true` when the key was consumed.
    pub(super) fn handle_edit_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('e') => {
                // Edit the selected Collection (sidebar column, Collections view).
                if self.selected_column == 0 && self.sidebar.view == SidebarView::Collections {
                    if let Some(SidebarItem::Collection(id)) =
                        self.sidebar.items.get(self.sidebar.index).cloned()
                    {
                        self.open_collection_edit_form(&id);
                    }
                    return true;
                }
                // Edit the selected project (sidebar or Review) or the area.
                if self.selected_column == 0 {
                    match self.sidebar.items.get(self.sidebar.index).cloned() {
                        Some(SidebarItem::Project(id) | SidebarItem::ReviewProject(id)) => {
                            self.open_project_form(&id);
                            return true;
                        }
                        Some(SidebarItem::Area(id)) => {
                            self.open_area_form(&id);
                            return true;
                        }
                        Some(SidebarItem::Tag(id)) if self.sidebar.view == SidebarView::Tags => {
                            self.open_tag_form(&id);
                            return true;
                        }
                        _ => {}
                    }
                }
                // Edit the currently selected task
                if self.selected_column == 1 && self.refuse_if_marked() {
                    return true;
                }
                if self.selected_column == 1
                    && let Some(i) = self.task_list.state.selected()
                {
                    let items = self.get_grouped_tasks();
                    if let Some(DisplayItem::Task(task)) = items.get(i) {
                        self.build_location_items();
                        self.input_mode = InputMode::CreateTask;
                        let today = Utc::now().date_naive();

                        // Extract date portion from ISO datetime strings
                        let defer_until = task
                            .start_date
                            .as_ref()
                            .and_then(|d| d.get(..10))
                            .unwrap_or_default()
                            .to_string();
                        let due_by = task
                            .due_date
                            .as_ref()
                            .and_then(|d| d.get(..10))
                            .unwrap_or_default()
                            .to_string();

                        // Build notes EditorState from existing notes
                        let notes_state = match &task.notes {
                            Some(n) if !n.is_empty() => {
                                EditorState::new(edtui::Lines::from(n.as_str()))
                            }
                            _ => EditorState::default(),
                        };

                        // Derive location from task's project/area/flags
                        let location = if let Some(ref pid) = task.project_id {
                            Some(SidebarItem::Project(pid.clone()))
                        } else if let Some(ref aid) = task.area_id {
                            Some(SidebarItem::Area(aid.clone()))
                        } else if task.is_in_inbox {
                            Some(SidebarItem::Inbox)
                        } else if task.is_in_someday_maybe {
                            Some(SidebarItem::SomedayMaybe)
                        } else if task.is_waiting_for {
                            Some(SidebarItem::WaitingFor)
                        } else if task.is_delegated {
                            Some(SidebarItem::Delegated)
                        } else {
                            Some(SidebarItem::Inbox)
                        };

                        let title_len = task.title.len();
                        let defer_len = defer_until.len();
                        let due_len = due_by.len();
                        self.modals.task_form = Some(TaskFormState {
                            active_field: TaskFormField::Title,
                            title: task.title.clone(),
                            title_cursor: title_len,
                            tag_input: String::new(),
                            tag_input_cursor: 0,
                            selected_tags: task.tags.clone(),
                            filtered_tags: self.data.tags.clone(),
                            tag_select_index: 0,
                            notes_state,
                            notes_handler: EditorEventHandler::default(),
                            defer_until,
                            defer_cursor: defer_len,
                            due_by,
                            due_cursor: due_len,
                            is_flagged: task.is_flagged,
                            is_today: task.is_in_today,
                            location,
                            gtd: None,
                            calendar_date: today,
                            show_calendar: false,
                            calendar_target: CalendarTarget::Defer,
                            show_location_picker: false,
                            location_search: String::new(),
                            location_filtered: (0..self.move_modal.items.len()).collect(),
                            location_selected: 0,
                            editing_task_id: Some(task.id.clone()),
                            sibling_of: None,
                            // Top-level tasks only (a subtask's completion
                            // always follows the mirror of its parent).
                            completion_independent: task
                                .parent_id
                                .is_none()
                                .then(|| task.is_completion_independent()),
                            follow_up: (!task.is_header()).then(|| {
                                crate::app::forms::follow_up::FollowUpState::for_task(Some(task))
                            }),
                            repeat_row: crate::app::repeat::RepeatRow {
                                offered: !task.is_header() && task.parent_id.is_none(),
                                requested: false,
                            },
                        });
                    }
                }
            }
            KeyCode::Char('/') => {
                self.input_mode = InputMode::Search;
                self.search.query.clear();
                self.search.cursor = 0;
                self.search.results.clear();
                self.search.selected = 0;
            }
            // macOS Opt-3 emits '3' with ALT rather than '#', so both open the picker.
            KeyCode::Char('#') => self.open_inline_tag_picker(),
            KeyCode::Char('3') if key.modifiers.contains(KeyModifiers::ALT) => {
                self.open_inline_tag_picker();
            }
            _ => return false,
        }
        true
    }

    /// Open the inline tag picker on the selected task, if one is selected.
    fn open_inline_tag_picker(&mut self) {
        if self.selected_column == 1
            && let Some(ids) = self.action_targets()
        {
            // Marked rows: the tags they all carry; each change toggles
            // uniformly (`add-cli-multi-select`).
            let common: Vec<crate::models::Tag> = self
                .data
                .tags
                .iter()
                .filter(|tag| {
                    ids.iter().all(|id| {
                        self.data
                            .tasks
                            .iter()
                            .any(|t| t.id == *id && t.tags.iter().any(|x| x.id == tag.id))
                    })
                })
                .cloned()
                .collect();
            self.modals.inline_tag_picker = Some(InlineTagPickerState {
                task_id: ids[0].clone(),
                search: String::new(),
                filtered_tags: self.data.tags.clone(),
                selected_index: 0,
                current_tags: common.clone(),
                bulk: Some((ids, common)),
            });
            self.input_mode = InputMode::InlineTagPicker;
            return;
        }
        if self.selected_column == 1
            && let Some(i) = self.task_list.state.selected()
        {
            let items = self.get_grouped_tasks();
            if let Some(DisplayItem::Task(task)) = items.get(i) {
                self.modals.inline_tag_picker = Some(InlineTagPickerState {
                    task_id: task.id.clone(),
                    search: String::new(),
                    filtered_tags: self.data.tags.clone(),
                    selected_index: 0,
                    current_tags: task.tags.clone(),
                    bulk: None,
                });
                self.input_mode = InputMode::InlineTagPicker;
            }
        }
    }
}
