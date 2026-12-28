//! Editing and lookup: open the task form (`e`), search (`/`) and the
//! inline tag picker (`#`, plus macOS Opt-3 which produces it).

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{
    App, DisplayItem, InlineTagPickerState, InputMode, SidebarItem, SidebarView, TaskFormState,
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
                        self.modals.task_form = Some(TaskFormState::to_edit(
                            task,
                            self.data.tags.clone(),
                            self.move_modal.items.len(),
                        ));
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
        if self.selected_column == 1 && !self.marks.is_empty() {
            let Some(ids) = self.marked_targets() else {
                return;
            };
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
                opened_tags: Vec::new(),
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
                    opened_tags: task.tags.clone(),
                    bulk: None,
                });
                self.input_mode = InputMode::InlineTagPicker;
            }
        }
    }
}
