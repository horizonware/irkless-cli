//! Input handling: keyboard events, mouse events, and navigation helpers.
//!
//! Top-level dispatchers (`handle_key`, `handle_mouse_event`) and the shared
//! helpers / utility methods live here. Per-`InputMode` key handlers (and the
//! mouse handler for the Move modal) are split into submodules so the file
//! stays scannable; each submodule extends `App` with `pub(super) fn`s
//! (`pub(in crate::app::input)` one folder down):
//!
//! - `normal/` — Normal mode, by concern
//! - `create/` — capture, task form, quick add, create prompts
//! - `form_keys/` — collection / project / tag / Follow-up / Repeat / notes
//! - `actions/` — bulk, completion, delete, convert, move, reorder, defer, plans
//! - `pick/` — search, Leap, inline tag picker, theme / emoji pickers
//! - `paste` — bracketed paste: text into the focused input, never keys
//! - `mouse`, `selection` — mouse routing and shared selection movement

mod actions;
mod create;
mod form_keys;
mod mouse;
mod normal;
mod paste;
mod pick;
mod selection;
mod stopped;
pub(crate) use stopped::STOPPED;

use super::{App, GtdFlag, InputMode, MoveTarget, PendingMutation, SidebarItem, TaskFormField};
use crate::core::keymap::{Mod as KeyMod, Mode as KeyMode};
use crate::theme;
use std::time::Instant;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;

const fn next_task_form_field(field: TaskFormField) -> TaskFormField {
    match field {
        TaskFormField::Title => TaskFormField::Tags,
        TaskFormField::Tags => TaskFormField::Notes,
        TaskFormField::Notes => TaskFormField::Location,
        TaskFormField::Location => TaskFormField::DeferUntil,
        TaskFormField::DeferUntil => TaskFormField::DueBy,
        TaskFormField::DueBy => TaskFormField::Flagged,
        TaskFormField::Flagged => TaskFormField::Today,
        TaskFormField::Today => TaskFormField::Independent,
        TaskFormField::Independent => TaskFormField::FollowUp,
        TaskFormField::FollowUp => TaskFormField::Repeat,
        TaskFormField::Repeat => TaskFormField::Title,
    }
}

const fn previous_task_form_field(field: TaskFormField) -> TaskFormField {
    match field {
        TaskFormField::Title => TaskFormField::Repeat,
        TaskFormField::Repeat => TaskFormField::FollowUp,
        TaskFormField::FollowUp => TaskFormField::Independent,
        TaskFormField::Independent => TaskFormField::Today,
        TaskFormField::Tags => TaskFormField::Title,
        TaskFormField::Notes => TaskFormField::Tags,
        TaskFormField::Location => TaskFormField::Notes,
        TaskFormField::DeferUntil => TaskFormField::Location,
        TaskFormField::DueBy => TaskFormField::DeferUntil,
        TaskFormField::Flagged => TaskFormField::DueBy,
        TaskFormField::Today => TaskFormField::Flagged,
    }
}

fn move_target_search_text(target: &MoveTarget) -> String {
    match target {
        MoveTarget::Inbox => "inbox".to_string(),
        MoveTarget::NoProject => "no project".to_string(),
        MoveTarget::Area(_, name) => name.to_lowercase(),
        MoveTarget::Project(_, name, area) => {
            let mut text = name.to_lowercase();
            if let Some(area) = area {
                text.push_str(&area.to_lowercase());
            }
            text
        }
    }
}

fn filtered_location_indices(move_items: &[MoveTarget], query: &str) -> Vec<usize> {
    let query = query.to_lowercase();
    if query.is_empty() {
        return (0..move_items.len()).collect();
    }

    move_items
        .iter()
        .enumerate()
        .filter(|(_, item)| move_target_search_text(item).contains(&query))
        .map(|(i, _)| i)
        .collect()
}

impl App {
    pub(crate) const fn is_in_rect(col: u16, row: u16, rect: Rect) -> bool {
        col >= rect.x && col < rect.x + rect.width && row >= rect.y && row < rect.y + rect.height
    }

    fn handle_global_key(&mut self, key: KeyEvent) -> bool {
        if self.show_help {
            self.show_help = false;
            return true;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('r') {
            self.loop_flags.needs_clear = true;
            return true;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('l') {
            if matches!(self.input_mode, InputMode::Normal) {
                self.cleanup_completed_to_logbook();
            }
            return true;
        }
        if matches!(self.input_mode, InputMode::Normal)
            && key.modifiers.contains(KeyModifiers::CONTROL)
        {
            if key.code == KeyCode::Char('z') {
                self.enqueue_mutation(PendingMutation::Undo);
                return true;
            }
            if key.code == KeyCode::Char('y') {
                self.enqueue_mutation(PendingMutation::Redo);
                return true;
            }
        }
        // Pin the which-key modifier panel. The always-available counterpart to
        // holding Ctrl, which only produces an event on terminals that speak the
        // kitty keyboard protocol.
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('k') {
            if self.which_key.modifier.is_some() {
                self.which_key.close_modifier();
            } else {
                self.which_key.modifier = Some(KeyMod::Ctrl);
                self.which_key.sticky = true;
            }
            return true;
        }
        if matches!(self.input_mode, InputMode::Normal) && key.code == KeyCode::Char('?') {
            self.show_help = true;
            return true;
        }
        if matches!(self.input_mode, InputMode::Normal)
            && key.code == KeyCode::Char('T')
            && !self.chord.c
        {
            self.theme_picker.pre_picker = Some(self.current_theme);
            self.theme_picker.index = theme::ALL_THEMES
                .iter()
                .position(|t| t.id == self.current_theme.id)
                .unwrap_or(0);
            self.theme_picker.visible = true;
            return true;
        }
        false
    }

    /// The current mode as the keymap registry names it. Several `InputMode`
    /// variants share one key handler and collapse to a single registry mode.
    pub(crate) fn keymap_mode(&self) -> KeyMode {
        let follow_up_open = self
            .modals
            .task_form
            .as_ref()
            .and_then(|f| f.follow_up.as_ref())
            .is_some_and(|s| s.editor.is_some());
        match self.input_mode {
            InputMode::CreateTask if follow_up_open => KeyMode::FollowUpEditor,
            InputMode::Normal => KeyMode::Normal,
            InputMode::EditingNotes => KeyMode::EditingNotes,
            InputMode::Search => KeyMode::Search,
            InputMode::CreateTask => KeyMode::CreateTask,
            InputMode::Capture => KeyMode::Capture,
            InputMode::MoveTask => KeyMode::MoveTask,
            InputMode::EmojiPicker => KeyMode::EmojiPicker,
            InputMode::QuickAdd => KeyMode::QuickAdd,
            InputMode::InlineTagPicker => KeyMode::InlineTagPicker,
            InputMode::Reorder => KeyMode::Reorder,
            InputMode::CreateArea | InputMode::CreateProject | InputMode::CreateHeader => {
                KeyMode::CreateEntity
            }
            InputMode::AreaForm => KeyMode::AreaForm,
            InputMode::ProjectForm => KeyMode::ProjectForm,
            InputMode::TagForm => KeyMode::TagForm,
            InputMode::CollectionForm => KeyMode::CollectionForm,
            InputMode::Leap => KeyMode::Leap,
            InputMode::ConfirmDelete => KeyMode::ConfirmDelete,
            InputMode::CompleteParent => KeyMode::CompleteParent,
            InputMode::CompleteProject => KeyMode::CompleteProject,
            InputMode::DeferPrompt => KeyMode::DeferPrompt,
            InputMode::AttachPrompt => KeyMode::AttachPrompt,
            InputMode::RepeatForm => KeyMode::RepeatForm,
            InputMode::AttachmentViewer => KeyMode::AttachmentViewer,
            InputMode::PlanPicker => KeyMode::PlanPicker,
            InputMode::PlanCreate => KeyMode::PlanCreate,
            InputMode::TagJump => KeyMode::TagJump,
        }
    }

    /// Dispatch a key, then keep the which-key panel in step with the result.
    ///
    /// Chord flags are armed and cleared in a dozen places; rather than stamp a
    /// timestamp at each one, the pending prefix is compared either side of the
    /// dispatch and the reveal clock restarted whenever it changed.
    pub(crate) fn handle_key(&mut self, key: KeyEvent) {
        let prefix_before = self.chord.armed_prefix();
        let was_pinned = self.which_key.sticky;
        let mark_context = self.mark_context();
        let nav_before = self.nav_key();

        self.with_forms_stopped(Some(&key), |app| app.dispatch_key(key));
        self.start_waiting_after_a_form();
        if self.nav_key() != nav_before {
            self.place_guard.end_for_another_list();
        }
        self.note_navigation(&nav_before);
        self.refresh_marks_after_key(&mark_context);

        let prefix_after = self.chord.armed_prefix();
        if prefix_after != prefix_before {
            self.which_key.chord_armed_at = prefix_after.map(|_| Instant::now());
        }
        // A pinned modifier panel survives exactly one dispatch — its own
        // `Ctrl+K`. Any other key that got this far dismisses it.
        if was_pinned && self.which_key.sticky {
            self.which_key.close_modifier();
        }
    }

    fn dispatch_key(&mut self, key: KeyEvent) {
        // Any keypress clears a transient undo/redo status message.
        self.undo.feedback = None;
        if self.holds_key_back(key) {
            return;
        }
        // A key taken here never reaches a chord's second-key check, so it
        // cancels any pending prefix (else a stale `g` would turn a later `t`
        // into `g t`). No global key is a chord's second key.
        if self.handle_theme_picker_key(key) || self.handle_global_key(key) {
            self.chord.clear();
            return;
        }
        if self.handle_emoji_picker_key(key) {
            return;
        }

        match self.input_mode {
            InputMode::Normal => self.handle_normal_key(key),
            InputMode::MoveTask => self.handle_move_task_key(key),
            InputMode::InlineTagPicker => self.handle_inline_tag_picker_key(key),
            InputMode::Reorder => self.handle_reorder_key(key),
            InputMode::Leap => self.handle_leap_key(key),
            InputMode::ConfirmDelete => self.handle_confirm_delete_key(key),
            InputMode::CompleteParent => self.handle_complete_parent_key(key),
            InputMode::CompleteProject => self.handle_complete_project_key(key),
            InputMode::DeferPrompt => self.handle_defer_prompt_key(key),
            InputMode::AttachPrompt => self.handle_attach_prompt_key(key),
            InputMode::RepeatForm => self.handle_repeat_form_key(key),
            InputMode::AttachmentViewer => self.handle_attachment_viewer_key(key),
            InputMode::PlanPicker => self.handle_plan_picker_key(key),
            InputMode::PlanCreate => self.handle_plan_create_key(key),
            InputMode::TagJump => self.handle_tag_jump_key(key),
            InputMode::EditingNotes => self.handle_editing_notes_key(key),
            InputMode::Search => self.handle_search_key(key),
            InputMode::CreateTask => self.handle_create_task_key(key),
            InputMode::Capture => self.handle_capture_key(key),
            InputMode::QuickAdd => self.handle_quick_add_key(key),
            InputMode::CreateArea | InputMode::CreateProject | InputMode::CreateHeader => {
                self.handle_create_entity_key(key);
            }
            InputMode::AreaForm => self.handle_area_form_key(key),
            InputMode::ProjectForm => self.handle_project_form_key(key),
            InputMode::TagForm => self.handle_tag_form_key(key),
            InputMode::CollectionForm => self.handle_collection_form_key(key),
            InputMode::EmojiPicker => {}
        }
    }

    /// Commit the user's choice from the `ConfirmDelete` modal. Options:
    /// * 0 — Move contents (opens the Move modal as a sub-picker)
    /// * 1 — Cascade delete (project → Trash with its tasks; area → hard delete)
    /// * 2 — Cancel (close modal, no changes)
    ///
    /// Permanent targets (inside Trash) have two options: 0 = delete
    /// permanently, anything else = cancel.
    pub(crate) fn confirm_delete_commit(&mut self) {
        let st = if let Some(s) = self.modals.confirm_delete.as_ref() {
            s.clone()
        } else {
            self.input_mode = InputMode::Normal;
            return;
        };

        if st.target.is_permanent() {
            if st.selected == 0 {
                match &st.target {
                    super::DeleteTarget::TrashedTask(id) => {
                        self.enqueue_mutation(PendingMutation::PermanentDelete(
                            super::TrashEntity::Task(id.clone()),
                        ));
                    }
                    super::DeleteTarget::TrashedProject(id) => {
                        self.enqueue_mutation(PendingMutation::PermanentDelete(
                            super::TrashEntity::Project(id.clone()),
                        ));
                    }
                    super::DeleteTarget::EmptyTrash(asked) => {
                        let there = self.trashed_ids();
                        if there.iter().any(|id| !asked.contains(id)) {
                            // More than the user said yes to: ask again.
                            self.modals.confirm_delete = Some(super::ConfirmDeleteState {
                                target: super::DeleteTarget::EmptyTrash(there),
                                selected: 1,
                            });
                            self.undo.feedback = Some(
                                "More was moved to the Trash meanwhile. Delete all of it?"
                                    .to_string(),
                            );
                            return;
                        }
                        self.enqueue_mutation(PendingMutation::EmptyTrash);
                    }
                    super::DeleteTarget::Attachment { parent, id, .. } => {
                        self.enqueue_mutation(PendingMutation::DeleteAttachment(
                            parent.clone(),
                            id.clone(),
                        ));
                    }
                    super::DeleteTarget::Tag(id) => {
                        self.enqueue_mutation(PendingMutation::DeleteTag(id.clone()));
                    }
                    super::DeleteTarget::Project(_) | super::DeleteTarget::Area(_) => {}
                }
            }
            self.modals.confirm_delete = None;
            self.input_mode = InputMode::Normal;
            return;
        }

        match st.selected {
            0 => {
                // Move-contents sub-flow: open the existing Move modal.
                self.build_location_items();
                match &st.target {
                    super::DeleteTarget::Project(pid) => {
                        // Exclude the doomed project from the target list so
                        // the user can't pick "move into myself".
                        let pid_s = pid.clone();
                        self.move_modal.items.retain(
                            |t| !matches!(t, super::MoveTarget::Project(id, _, _) if *id == pid_s),
                        );
                        self.move_modal.filtered = (0..self.move_modal.items.len()).collect();
                        self.move_modal.for_delete_project = Some(pid.clone());
                    }
                    super::DeleteTarget::Area(aid) => {
                        // Only Areas (and "No Area") make sense when moving
                        // projects across areas; projects can't be parents.
                        let aid_s = aid.clone();
                        self.move_modal.items.retain(|t| {
                            matches!(t,
                            super::MoveTarget::Area(id, _) if *id != aid_s)
                                || matches!(t, super::MoveTarget::NoProject)
                        });
                        self.move_modal.filtered = (0..self.move_modal.items.len()).collect();
                        self.move_modal.for_delete_area = Some(aid.clone());
                    }
                    super::DeleteTarget::TrashedTask(_)
                    | super::DeleteTarget::TrashedProject(_)
                    | super::DeleteTarget::EmptyTrash(_)
                    | super::DeleteTarget::Attachment { .. }
                    | super::DeleteTarget::Tag(_) => unreachable!("handled above"),
                }
                self.move_modal.search.clear();
                self.move_modal.selected = 0;
                self.input_mode = InputMode::MoveTask;
                // keep confirm_delete set so Esc from Move modal returns here
            }
            1 => {
                // Cascade: project → Trash with its tasks (one batch); area →
                // hard delete (areas are never trashed, D6).
                match &st.target {
                    super::DeleteTarget::Project(pid) => {
                        self.enqueue_mutation(PendingMutation::TrashProject(
                            pid.clone(),
                            super::DeleteProjectMode::Cascade,
                        ));
                    }
                    super::DeleteTarget::Area(aid) => {
                        self.enqueue_mutation(PendingMutation::DeleteArea(
                            aid.clone(),
                            super::DeleteAreaMode::Cascade,
                        ));
                    }
                    super::DeleteTarget::TrashedTask(_)
                    | super::DeleteTarget::TrashedProject(_)
                    | super::DeleteTarget::EmptyTrash(_)
                    | super::DeleteTarget::Attachment { .. }
                    | super::DeleteTarget::Tag(_) => unreachable!("handled above"),
                }
                self.modals.confirm_delete = None;
                self.input_mode = InputMode::Normal;
            }
            _ => {
                // Cancel
                self.modals.confirm_delete = None;
                self.input_mode = InputMode::Normal;
            }
        }
    }

    /// Build hierarchical list of location targets (Inbox + areas/projects)
    pub(crate) fn build_location_items(&mut self) {
        let mut items: Vec<MoveTarget> = Vec::new();

        // Inbox always first
        items.push(MoveTarget::Inbox);

        // Option to remove from project/area
        items.push(MoveTarget::NoProject);

        // Orphaned projects (no area)
        for project in &self.data.projects {
            if project.area_id.is_none() && crate::core::project_state::is_listed(project) {
                items.push(MoveTarget::Project(
                    project.id.clone(),
                    project.name.clone(),
                    None,
                ));
            }
        }

        // Areas and their projects
        for area in &self.data.areas {
            items.push(MoveTarget::Area(area.id.clone(), area.name.clone()));

            for project in &self.data.projects {
                if project.area_id.as_ref() == Some(&area.id)
                    && crate::core::project_state::is_listed(project)
                {
                    items.push(MoveTarget::Project(
                        project.id.clone(),
                        project.name.clone(),
                        Some(area.name.clone()),
                    ));
                }
            }
        }

        self.move_modal.items = items;
        self.move_modal.filtered = (0..self.move_modal.items.len()).collect();
    }

    /// Dispatch a GTD mark command on the currently selected task.
    pub(super) fn dispatch_mark(&mut self, flag: GtdFlag) {
        if self.selected_column == 1 && !self.marks.is_empty() {
            self.enqueue_bulk(crate::core::commands::BulkAction::Gtd(flag));
        } else if self.selected_column == 1
            && let Some(task) = self.selected_task_row()
        {
            self.enqueue_mutation(PendingMutation::SetGtdFlag(task.id, flag));
        }
    }

    /// Update search results based on current query
    pub(crate) fn open_move_modal(&mut self) {
        self.build_location_items();
        self.move_modal.forget_what_for();
        self.move_modal.for_task = self.selected_task_row().map(|task| task.id);
        self.input_mode = InputMode::MoveTask;
        self.move_modal.search.clear();
        self.move_modal.selected = 0;
    }

    pub(crate) fn update_move_filter(&mut self) {
        self.move_modal.selected = 0;
        self.move_modal.filtered =
            filtered_location_indices(&self.move_modal.items, &self.move_modal.search);
    }

    pub(crate) fn update_quick_add_location_filter(&mut self) {
        if let Some(ref mut qa) = self.modals.quick_add {
            qa.location_selected = 0;
            qa.location_filtered =
                filtered_location_indices(&self.move_modal.items, &qa.location_search);
        }
    }

    pub(crate) fn move_target_to_sidebar_item(target: &MoveTarget) -> SidebarItem {
        match target {
            MoveTarget::Inbox | MoveTarget::NoProject => SidebarItem::Inbox,
            MoveTarget::Area(id, _) => SidebarItem::Area(id.clone()),
            MoveTarget::Project(id, _, _) => SidebarItem::Project(id.clone()),
        }
    }
}

// Tests for `prev_char_boundary`, `next_char_boundary`, `delete_char_before`,
// and `insert_str_at` live with the implementations in `super::text_cursor`.

#[cfg(test)]
mod tests;
