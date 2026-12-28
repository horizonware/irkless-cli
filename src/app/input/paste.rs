//! Bracketed paste (`Event::Paste`): pasted text is inserted as text into
//! the focused input, and never replayed as keys. Without this, a paste in
//! Normal mode ran every pasted letter as a command (`dd` deletes, `x`
//! marks…), and a newline inside a form submitted it.
//!
//! [`App::handle_paste`] normalises the text, lets the same pre-dispatch
//! layers as `dispatch_key` (theme picker, help, pinned which-key panel, an
//! armed chord) swallow it, then routes it by `InputMode`. The match is
//! exhaustive on purpose: a new mode must decide whether a paste is text or
//! is dropped. Where chars are commands — confirm and choice modals, Leap,
//! Reorder, toggle and list fields inside forms — the paste is dropped.
//! Text lands at the input's cursor and the input's post-edit refresh (a
//! filter, a re-parse) runs once. Multi-line inputs keep the newlines;
//! single-line ones get the lines joined with a space. Nothing here submits
//! a form, changes `input_mode` (bar Normal → Quick Add) or queues a
//! mutation.

use edtui::actions::InsertChar;
use edtui::{EditorEventHandler, EditorMode, EditorState};

use super::pick::inline_tag_picker::filter_tags;
use super::{App, InputMode, filtered_location_indices};
use crate::app::display::text_cursor::floor_char_boundary;
use crate::app::plans::PlanField;
use crate::app::{
    AreaFormField, CollectionFormFocus, CreateEntityField, PickerStage, ProjectFormField,
    QuickAddField, TaskFormField,
};

/// Line endings to `\n` (`\r\n` and a bare `\r`, which is what terminals
/// send for Return); every other control char dropped bar `\n` and `\t`. ESC
/// in particular never reaches a buffer, where it would later be written to
/// the terminal as the start of an escape sequence.
pub(crate) fn normalise_paste(raw: &str) -> String {
    let unified = raw.replace("\r\n", "\n").replace('\r', "\n");
    unified
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

/// A paste for a single-line input: tabs become spaces and the non-blank
/// lines are joined with one space (so a copied trailing newline adds
/// nothing).
fn one_line(text: &str) -> String {
    let text = text.replace('\t', " ");
    if !text.contains('\n') {
        return text;
    }
    text.split('\n')
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Insert `text` into `buf` at byte `cursor` (clamped to a char boundary)
/// and move the cursor past it.
fn insert_at(buf: &mut String, cursor: &mut usize, text: &str) {
    let at = floor_char_boundary(buf, *cursor);
    buf.insert_str(at, text);
    *cursor = at + text.len();
}

/// Paste into an `edtui` notes editor. In Insert mode the text goes in at
/// the cursor as typing would put it (`InsertChar` per char — buffer edits,
/// not key events; edtui's own paste lands one column late there). In
/// Normal and Visual mode edtui's paste runs: Vim `p` after the cursor, or
/// over the selection. Search mode drops it.
fn paste_into_editor(state: &mut EditorState, handler: &EditorEventHandler, text: &str) {
    match state.mode {
        EditorMode::Insert => text.chars().for_each(|c| state.execute(InsertChar(c))),
        EditorMode::Normal | EditorMode::Visual => handler.on_paste_event(text.to_string(), state),
        EditorMode::Search => {}
    }
}

impl App {
    /// Handle one bracketed paste. See the module docs.
    pub(crate) fn handle_paste(&mut self, raw: &str) {
        self.with_forms_stopped(None, |app| app.insert_paste(raw));
    }

    fn insert_paste(&mut self, raw: &str) {
        // As any keypress does, clear a transient undo/redo status message.
        self.undo.feedback = None;
        let text = normalise_paste(raw);
        if text.is_empty() || self.paste_swallowed_by_overlay() {
            return;
        }
        let line = one_line(&text);
        match self.input_mode {
            InputMode::Normal => self.paste_in_normal(&text),
            InputMode::QuickAdd => self.paste_into_quick_add(&text, &line),
            InputMode::Capture => self.capture_insert_str(&line),
            InputMode::Search => {
                insert_at(&mut self.search.query, &mut self.search.cursor, &line);
                self.update_search_results();
            }
            InputMode::CreateTask => self.paste_into_task_form(&text, &line),
            InputMode::EditingNotes => {
                let info = &mut self.info;
                paste_into_editor(&mut info.notes_state, &info.notes_handler, &text);
            }
            InputMode::MoveTask => {
                self.move_modal.search.push_str(&line);
                self.update_move_filter();
            }
            InputMode::InlineTagPicker => self.paste_into_tag_picker(&line),
            InputMode::CreateArea | InputMode::CreateProject | InputMode::CreateHeader => {
                self.paste_into_create_entity(&line);
            }
            InputMode::AreaForm => self.paste_into_area_form(&text, &line),
            InputMode::ProjectForm => self.paste_into_project_form(&text, &line),
            InputMode::TagForm => {
                if let Some(field) = self.modals.tag_form.as_mut().and_then(|f| f.line_field()) {
                    field.insert_str(&line);
                }
            }
            InputMode::CollectionForm => self.paste_into_collection_form(&line),
            InputMode::DeferPrompt => {
                if let Some(prompt) = self.modals.defer_prompt.as_mut() {
                    prompt.input.push_str(&line);
                    prompt.error = None;
                }
            }
            InputMode::PlanCreate => {
                if let Some(state) = self.modals.plan_create.as_mut()
                    && state.field == PlanField::Name
                {
                    state.name.push_str(&line);
                    state.error = None;
                }
            }
            InputMode::AttachPrompt => {
                let home = dirs::home_dir();
                if let Some(prompt) = self.attach.prompt.as_mut() {
                    prompt.paste_str(&line, home.as_deref());
                }
            }
            InputMode::RepeatForm => {
                let today = chrono::Local::now().date_naive();
                if let Some(form) = self.repeat.form.as_mut() {
                    form.paste_str(&line, today);
                }
            }
            // Every char is a command (or the modal takes none): dropped.
            InputMode::EmojiPicker
            | InputMode::Reorder
            | InputMode::Leap
            | InputMode::ConfirmDelete
            | InputMode::CompleteParent
            | InputMode::CompleteProject
            | InputMode::PlanPicker
            | InputMode::TagJump
            | InputMode::AttachmentViewer => {}
        }
    }

    /// The layers `dispatch_key` consults before the mode handlers. Each
    /// swallows a paste rather than let it through to a command: the theme
    /// picker (its letters navigate), the help overlay and a pinned which-key
    /// panel (a key closes them; so does a paste), and an armed chord in
    /// Normal mode (the paste disarms it, and its first char is never taken
    /// as the chord's second key). Returns `true` when the paste is dropped.
    fn paste_swallowed_by_overlay(&mut self) -> bool {
        if self.theme_picker.visible {
            return true;
        }
        if self.show_help {
            self.show_help = false;
            return true;
        }
        if self.which_key.sticky {
            self.which_key.close_modifier();
            return true;
        }
        if self.chord.armed_prefix().is_some() {
            // A paste is never a chord key, so any chord is stale now.
            self.chord = crate::app::ChordState::default();
            self.reorder.sidebar_dimming = false;
            self.which_key.chord_armed_at = None;
            return matches!(self.input_mode, InputMode::Normal);
        }
        false
    }

    fn paste_into_tag_picker(&mut self, line: &str) {
        if let Some(picker) = self.modals.inline_tag_picker.as_mut() {
            picker.search.push_str(line);
            picker.filtered_tags = filter_tags(&self.data.tags, &picker.search);
            picker.selected_index = 0;
        }
    }

    /// Create area / project / header: the name field (Position's chars
    /// are `j`/`k` commands).
    fn paste_into_create_entity(&mut self, line: &str) {
        if let Some(form) = self.modals.create_entity.as_mut()
            && form.active_field == CreateEntityField::Name
        {
            insert_at(&mut form.name, &mut form.name_cursor, line);
        }
    }

    /// Normal mode: open Quick Add with the text in it (less any trailing
    /// line break, as in Quick Add itself), cursor at the end —
    /// where `Ctrl+N` opens it, so not in the read-mostly Trash view or on a
    /// Left Inbox Deleted row. Nothing is created until the user submits.
    fn paste_in_normal(&mut self, text: &str) {
        if text.trim().is_empty()
            || self.is_trash_view()
            || self.focused_deleted_departure().is_some()
        {
            return;
        }
        self.open_quick_add();
        self.quick_add_insert_text(text.trim_end_matches('\n'));
    }

    fn paste_into_quick_add(&mut self, text: &str, line: &str) {
        let Some(qa) = self.modals.quick_add.as_mut() else {
            return;
        };
        if qa.show_location_picker {
            qa.location_search.push_str(line);
            self.update_quick_add_location_filter();
            return;
        }
        match qa.active_field {
            // A trailing line break is dropped: it would leave the cursor on
            // an empty line, where one stray Enter submits the whole list.
            QuickAddField::Text => self.quick_add_insert_text(text.trim_end_matches('\n')),
            // The location field takes no typing (Enter opens the picker).
            QuickAddField::Location => {}
        }
    }

    /// The task form, in `handle_create_task_key`'s order: the follow-up
    /// editor, then the calendar and location sub-pickers, then the field.
    fn paste_into_task_form(&mut self, text: &str, line: &str) {
        let Some(form) = self.modals.task_form.as_mut() else {
            return;
        };
        if let Some(editor) = form.follow_up.as_mut().and_then(|s| s.editor.as_mut()) {
            // Text fields only; `insert` keeps `DueIn` to digits as typing does.
            if editor.field.is_text() {
                line.chars().for_each(|c| editor.insert(c));
            }
            return;
        }
        if form.show_calendar {
            return;
        }
        if form.show_location_picker {
            form.location_search.push_str(line);
            form.location_filtered =
                filtered_location_indices(&self.move_modal.items, &form.location_search);
            form.location_selected = 0;
            return;
        }
        match form.active_field {
            TaskFormField::Title => insert_at(&mut form.title, &mut form.title_cursor, line),
            TaskFormField::Tags => {
                insert_at(&mut form.tag_input, &mut form.tag_input_cursor, line);
                self.update_tag_filter();
            }
            TaskFormField::Notes => {
                paste_into_editor(&mut form.notes_state, &form.notes_handler, text);
            }
            TaskFormField::DeferUntil => {
                insert_at(&mut form.defer_until, &mut form.defer_cursor, line);
            }
            TaskFormField::DueBy => insert_at(&mut form.due_by, &mut form.due_cursor, line),
            // Pickers and toggles: their chars are j/k/Space commands.
            TaskFormField::Location
            | TaskFormField::Flagged
            | TaskFormField::Today
            | TaskFormField::Independent
            | TaskFormField::FollowUp
            | TaskFormField::Repeat => {}
        }
    }

    fn paste_into_area_form(&mut self, text: &str, line: &str) {
        let Some(form) = self.modals.area_form.as_mut() else {
            return;
        };
        match form.field {
            AreaFormField::Name => form.name.insert_str(line),
            AreaFormField::Notes => {
                paste_into_editor(&mut form.notes_state, &form.notes_handler, text);
            }
        }
    }

    fn paste_into_project_form(&mut self, text: &str, line: &str) {
        let Some(form) = self.modals.project_form.as_mut() else {
            return;
        };
        if form.field == ProjectFormField::Notes {
            paste_into_editor(&mut form.notes_state, &form.notes_handler, text);
        } else if let Some(field) = form.line_field() {
            // Name / Start / Due / Review; the toggles and the area list
            // have no line field and drop the paste.
            field.insert_str(line);
        }
    }

    /// The collection form: the Name field, or a rule picker's text stage
    /// (digits, and `-` in dates, as typing allows). List stages and the
    /// other foci (where `d`, `j`, `k`, Space are commands) drop it.
    fn paste_into_collection_form(&mut self, line: &str) {
        let Some(form) = self.modals.collection_form.as_mut() else {
            return;
        };
        let Some(picker) = form.picker.as_mut() else {
            if form.focus == CollectionFormFocus::Name {
                insert_at(&mut form.name, &mut form.name_cursor, line);
            }
            return;
        };
        let digits = || line.chars().filter(char::is_ascii_digit);
        let date_chars = || line.chars().filter(|c| c.is_ascii_digit() || *c == '-');
        match &mut picker.stage {
            PickerStage::ValueRelative { amount, .. } => amount.extend(digits()),
            PickerStage::ValueNumber { text } => text.extend(digits()),
            PickerStage::ValueDate { text } => text.extend(date_chars()),
            PickerStage::ValueDateRange {
                from,
                to,
                editing_to,
            } => {
                let target = if *editing_to { to } else { from };
                target.extend(date_chars());
            }
            PickerStage::Field { .. }
            | PickerStage::Operator { .. }
            | PickerStage::Compact { .. }
            | PickerStage::ValueTags { .. }
            | PickerStage::ValueEntity { .. }
            | PickerStage::ValueChoice { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests;
