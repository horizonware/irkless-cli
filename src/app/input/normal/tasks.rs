//! Actions on the selected task(s): flag, delete, move, mark chords,
//! complete, open, reorder and mark-reviewed.

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use edtui::{EditorEventHandler, EditorState};

use crate::core::subtasks::{is_subtask, subtasks_of};

use crate::core::commands::BulkAction;

use crate::app::forms::sent::NotesEdit;
use crate::app::{
    App, ConfirmDeleteState, DeleteTarget, DisplayItem, GtdFlag, InfoItem, InputMode,
    PendingMutation, SearchResult, SidebarItem, SidebarView,
};

impl App {
    /// Actions on the selected task: flag, delete, move, mark, complete, reorder.
    ///
    /// Returns `true` when the key was consumed.
    pub(super) fn handle_task_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Backspace => self.delete_focused_item(),
            // Marks (`add-cli-multi-select`): `x` toggles, `V` starts/ends a range.
            KeyCode::Char('x') if self.selected_column == 1 => self.toggle_mark(),
            KeyCode::Char('V') if self.selected_column == 1 => self.toggle_range_mark(),
            KeyCode::Char('f') if self.selected_column == 1 && !self.marks.is_empty() => {
                self.enqueue_bulk(BulkAction::Flag);
            }
            KeyCode::Char('f') => {
                // Toggle flag on selected task
                if self.selected_column == 1
                    && let Some(i) = self.task_list.state.selected()
                {
                    let items = self.get_grouped_tasks();
                    if let Some(DisplayItem::Task(task)) = items.get(i) {
                        self.enqueue_mutation(PendingMutation::ToggleFlag(task.id.clone()));
                    }
                }
            }
            KeyCode::Char('M') => {
                // Shift-M: Move Task modal
                if self.selected_column == 1
                    && let Some(i) = self.task_list.state.selected()
                {
                    let items = self.get_grouped_tasks();
                    if let Some(DisplayItem::Task(_)) = items.get(i) {
                        self.open_move_modal();
                    }
                }
            }
            KeyCode::Char('m') => {
                // Mark prefix: wait for second key (md, ms, mt, mw, mi)
                if self.selected_column == 1 && self.task_list.state.selected().is_some() {
                    self.chord.clear();
                    self.chord.m = true;
                }
            }
            KeyCode::Char('z') => {
                // Fold prefix: wait for second key (za)
                self.chord.clear();
                self.chord.z = true;
            }
            KeyCode::Char('*') => {
                // Direct shortcut for mark today (Shift-8)
                self.dispatch_mark(GtdFlag::Today);
            }
            // Shift-R on a task row: the Repeat editor (`add-cli-repeat-rules`).
            KeyCode::Char('R')
                if self.selected_column == 1
                    && self.focused_task_id().is_some()
                    // Review keeps `R` = mark the project reviewed.
                    && self.sidebar.view != SidebarView::Review =>
            {
                self.open_repeat_editor();
            }
            KeyCode::Char('R') => {
                // Shift-R: Mark current project as reviewed (only in Review view)
                if self.sidebar.view == SidebarView::Review
                    && let Some(SidebarItem::ReviewProject(project_id)) =
                        self.sidebar.items.get(self.sidebar.index).cloned()
                {
                    self.enqueue_mutation(PendingMutation::MarkReviewed(project_id));
                }
            }
            KeyCode::Char(' ') => {
                // Complete / reopen the project focused in the sidebar.
                if self.selected_column == 0
                    && let Some(SidebarItem::Project(id) | SidebarItem::ReviewProject(id)) =
                        self.sidebar.items.get(self.sidebar.index).cloned()
                {
                    self.request_project_completion(id);
                }
                if self.selected_column == 1 && !self.marks.is_empty() {
                    self.request_bulk_completion();
                } else if self.selected_column == 1
                    && let Some(i) = self.task_list.state.selected()
                {
                    let items = self.get_grouped_tasks();
                    if let Some(DisplayItem::Task(task)) = items.get(i) {
                        // Headers are non-interactive — skip the toggle entirely.
                        if task.is_header() {
                            // no-op
                        } else if self.sidebar.view == SidebarView::Logbook {
                            // Uncomplete from logbook: clear completion + logged state
                            self.uncomplete_from_logbook(task.id.clone());
                        } else {
                            self.request_completion(task.id.clone());
                        }
                    } else if let Some(DisplayItem::LoggedProject(project)) = items.get(i) {
                        self.request_project_completion(project.id.clone());
                    }
                }
            }
            KeyCode::Enter => {
                if self.selected_column == 0 {
                    // Enter on an area in the sidebar toggles fold (same as za)
                    if let Some(SidebarItem::Area(area_id)) =
                        self.sidebar.items.get(self.sidebar.index).cloned()
                    {
                        if self.sidebar.collapsed_areas.contains(&area_id) {
                            self.sidebar.collapsed_areas.remove(&area_id);
                        } else {
                            self.sidebar.collapsed_areas.insert(area_id);
                        }
                        self.rebuild_sidebar();
                        self.save_workspace();
                    } else if let Some(id) = self.sidebar_project_id() {
                        // Enter on a project: into its info pane (attachments).
                        self.enter_project_info(&id);
                    }
                } else if self.selected_column == 1 {
                    // Enter on a parent task toggles its subtask group fold —
                    // in the Logbook, its read-only subtask manifest.
                    if let Some(i) = self.task_list.state.selected() {
                        let items = self.get_grouped_tasks();
                        if let Some(DisplayItem::SomedayProject(project)) = items.get(i) {
                            // A Someday project row opens that project's view.
                            self.navigate_to_search_result(SearchResult::Project(project.clone()));
                        } else if let Some(DisplayItem::Task(task)) = items.get(i)
                            && !is_subtask(task)
                            && !subtasks_of(&self.data.tasks, &task.id).is_empty()
                        {
                            let id = task.id.clone();
                            let folds = if self.sidebar.view == SidebarView::Logbook {
                                &mut self.task_list.open_logbook_manifests
                            } else {
                                &mut self.task_list.collapsed_subtask_parents
                            };
                            if !folds.remove(&id) {
                                folds.insert(id);
                            }
                        } else if let Some(DisplayItem::LoggedProject(project)) = items.get(i) {
                            // A logged project opens its read-only task list.
                            let folds = &mut self.task_list.open_logbook_manifests;
                            if !folds.remove(&project.id) {
                                folds.insert(project.id.clone());
                            }
                        }
                    }
                } else if self.selected_column == 2
                    && let Some(i) = self.info.state.selected()
                    && matches!(self.info.items.get(i), Some(InfoItem::AttachFile))
                {
                    self.open_attach_prompt();
                } else if self.open_selected_attachment() {
                    // An attachment row: opened, or refused with a reason.
                } else if self.selected_column == 2
                    && let Some(i) = self.info.state.selected()
                    && matches!(self.info.items.get(i), Some(InfoItem::Notes))
                {
                    self.open_notes_editor();
                }
            }
            // Info pane: save the attachment under the cursor to a folder.
            KeyCode::Char('D') => return self.open_save_prompt(),
            KeyCode::Char('J') => self.reorder_task(1),
            KeyCode::Char('K') => self.reorder_task(-1),
            _ => return false,
        }
        true
    }

    /// The notes editor on the selected task's notes.
    fn open_notes_editor(&mut self) {
        let row = self.task_list.state.selected();
        let mut items = self.get_grouped_tasks();
        let Some(DisplayItem::Task(task)) = row.and_then(|i| items.get_mut(i)) else {
            return;
        };
        let notes = task.notes.take().unwrap_or_default();
        self.info.notes_state = EditorState::new(edtui::Lines::from(notes.as_str()));
        self.info.notes_handler = EditorEventHandler::default();
        self.info.editing = Some(NotesEdit {
            task_id: std::mem::take(&mut task.id),
            title: std::mem::take(&mut task.title),
            opened: self.info.notes_text(),
            text: String::new(),
        });
        self.input_mode = InputMode::EditingNotes;
    }

    /// `Backspace`: move the focused task to Trash outright (status-line
    /// confirmation, no modal), or ask before trashing a sidebar Project /
    /// hard-deleting an Area. Inside the Trash view it is a permanent delete
    /// behind the confirm modal — see [`Self::delete_focused_trash_item`].
    pub(super) fn delete_focused_item(&mut self) {
        if self.is_trash_view() {
            self.delete_focused_trash_item();
            return;
        }
        // Info pane: `Bksp` on an attachment row asks to delete the file.
        if self.request_attachment_delete() {
            return;
        }
        if self.selected_column == 1 && !self.marks.is_empty() {
            self.enqueue_bulk(BulkAction::Trash {
                batch_id: uuid::Uuid::new_v4().to_string(),
            });
        } else if self.selected_column == 1 {
            // Task column: straight to Trash — undoable, no modal. A header
            // is a positional divider with no meaningful restore, so it is
            // deleted outright instead (still undoable, still no modal).
            if let Some(i) = self.task_list.state.selected() {
                let items = self.get_grouped_tasks();
                if let Some(DisplayItem::Task(task)) = items.get(i) {
                    let mutation = if task.is_header() {
                        PendingMutation::DeleteHeader(task.id.clone())
                    } else {
                        PendingMutation::TrashTask(task.id.clone())
                    };
                    self.enqueue_mutation(mutation);
                }
            }
        } else if self.selected_column == 0 {
            // Sidebar column: Project/Area → confirm modal.
            let target = match self.sidebar.items.get(self.sidebar.index).cloned() {
                Some(SidebarItem::Tag(id)) if self.sidebar.view == SidebarView::Tags => {
                    return self.open_tag_delete_confirm(id);
                }
                Some(SidebarItem::Project(id)) => DeleteTarget::Project(id),
                Some(SidebarItem::Area(id)) => DeleteTarget::Area(id),
                // GTD boxes / Tags / etc. aren't deletable
                _ => return,
            };
            self.modals.confirm_delete = Some(ConfirmDeleteState {
                target,
                selected: 0,
            });
            self.input_mode = InputMode::ConfirmDelete;
        }
    }

    /// The focused Trash row, if the task column is active.
    fn focused_trash_entity(&self) -> Option<crate::core::commands::TrashEntity> {
        if self.selected_column != 1 {
            return None;
        }
        let i = self.task_list.state.selected()?;
        match self.get_grouped_tasks().get(i)? {
            DisplayItem::Task(t) => Some(crate::core::commands::TrashEntity::Task(t.id.clone())),
            DisplayItem::TrashedProject(p) => {
                Some(crate::core::commands::TrashEntity::Project(p.id.clone()))
            }
            _ => None,
        }
    }

    /// `Backspace` in Trash: permanent delete of the focused row, confirmed.
    fn delete_focused_trash_item(&mut self) {
        let target = match self.focused_trash_entity() {
            Some(crate::core::commands::TrashEntity::Task(id)) => DeleteTarget::TrashedTask(id),
            Some(crate::core::commands::TrashEntity::Project(id)) => {
                DeleteTarget::TrashedProject(id)
            }
            None => return,
        };
        self.modals.confirm_delete = Some(ConfirmDeleteState {
            target,
            selected: 0,
        });
        self.input_mode = InputMode::ConfirmDelete;
    }

    /// `u` in Trash: restore the focused row, or the whole batch when a batch
    /// entry is selected in the sidebar.
    pub(super) fn restore_focused_trash_item(&mut self) {
        if self.selected_column == 0 {
            if let Some(SidebarItem::TrashBatch(batch_id, ..)) =
                self.sidebar.items.get(self.sidebar.index).cloned()
            {
                self.enqueue_mutation(PendingMutation::RestoreBatch(batch_id));
            }
            return;
        }
        if let Some(target) = self.focused_trash_entity() {
            self.enqueue_mutation(PendingMutation::Restore(vec![target]));
        }
    }

    /// The trashed task under the cursor in the Inbox's Left Inbox Deleted
    /// group (`cli-inbox-departures`), if any.
    pub(in crate::app) fn focused_deleted_departure(&self) -> Option<String> {
        if self.selected_column != 1 || !self.is_inbox_view() {
            return None;
        }
        let i = self.task_list.state.selected()?;
        match self.get_grouped_tasks().get(i)? {
            DisplayItem::Task(t) if t.is_inbox_departure && t.is_trashed => Some(t.id.clone()),
            _ => None,
        }
    }

    /// `u` on a Deleted row: restore it through the Trash view's path.
    pub(super) fn restore_deleted_departure(&mut self) {
        if let Some(id) = self.focused_deleted_departure() {
            self.enqueue_mutation(PendingMutation::Restore(vec![
                crate::core::commands::TrashEntity::Task(id),
            ]));
        }
    }

    /// `X` in Trash: Empty Trash behind a count-bearing confirm.
    pub(super) fn confirm_empty_trash(&mut self) {
        let ids = self.trashed_ids();
        if ids.is_empty() {
            self.undo.feedback = Some("Trash is already empty".to_string());
            return;
        }
        self.modals.confirm_delete = Some(ConfirmDeleteState {
            target: DeleteTarget::EmptyTrash(ids),
            selected: 0,
        });
        self.input_mode = InputMode::ConfirmDelete;
    }
}
