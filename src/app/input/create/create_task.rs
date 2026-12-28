//! Create / edit task modal handlers (`InputMode::CreateTask`). Drives the
//! task form's field navigation, the calendar overlay, the location picker
//! sub-modal, and mouse-click routing inside the popup.

use chrono::{Datelike, Duration, Local, NaiveDate};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};

use crate::app::display::text_cursor::{
    delete_char_before, next_char_boundary, prev_char_boundary,
};
use crate::app::forms::emoji_picker::EmojiPickerState;
use crate::app::input::{
    filtered_location_indices, next_task_form_field, previous_task_form_field,
};
use crate::app::nav::list_nav::next_row;
use crate::app::{
    App, CalendarTarget, InputMode, MoveTarget, PendingMutation, TaskFormField, TaskFormState,
};
use crate::core::nl_date::{self, DateInput};

impl TaskFormState {
    /// Whether `field` is on this form: the subtask completion option only
    /// while editing a top-level task; the follow-up on non-header tasks in
    /// the full form.
    pub(crate) const fn offers_field(&self, field: TaskFormField) -> bool {
        match field {
            TaskFormField::Independent => self.completion_independent.is_some(),
            TaskFormField::FollowUp => self.follow_up.is_some(),
            TaskFormField::Repeat => self.repeat_row.offered,
            _ => true,
        }
    }

    /// The field below Today in the options box.
    const fn field_after_today(&self) -> TaskFormField {
        if self.completion_independent.is_some() {
            TaskFormField::Independent
        } else {
            self.field_after_independent()
        }
    }

    /// The field below "Subtasks complete parent".
    const fn field_after_independent(&self) -> TaskFormField {
        if self.follow_up.is_some() {
            TaskFormField::FollowUp
        } else {
            self.field_after_follow_up()
        }
    }

    /// The field below the follow-up line.
    const fn field_after_follow_up(&self) -> TaskFormField {
        if self.repeat_row.offered {
            TaskFormField::Repeat
        } else {
            TaskFormField::Title
        }
    }

    /// The field above the Repeat row.
    const fn field_before_repeat(&self) -> TaskFormField {
        if self.follow_up.is_some() {
            TaskFormField::FollowUp
        } else {
            self.field_before_follow_up()
        }
    }

    /// Options-box row of the Repeat line (below the follow-up if shown).
    pub(crate) const fn repeat_row_index(&self) -> u16 {
        self.follow_up_row() + if self.follow_up.is_some() { 1 } else { 0 }
    }

    /// The field above the follow-up line.
    const fn field_before_follow_up(&self) -> TaskFormField {
        if self.completion_independent.is_some() {
            TaskFormField::Independent
        } else {
            TaskFormField::Today
        }
    }

    /// Options-box row of the follow-up line (below Independent if shown).
    pub(crate) const fn follow_up_row(&self) -> u16 {
        if self.completion_independent.is_some() {
            3
        } else {
            2
        }
    }

    fn open_follow_up_editor(&mut self) {
        if let Some(state) = self.follow_up.as_mut() {
            state.open_editor();
        }
    }

    fn toggle_completion_independent(&mut self) {
        if let Some(independent) = self.completion_independent.as_mut() {
            *independent = !*independent;
        }
    }
}

impl App {
    /// Rewrite the form's two date fields from whatever was typed
    /// (`next tuesday`, `in 3 days`, `2026-08-04`) to canonical `YYYY-MM-DD`,
    /// which is what the mutation layer formats into a timestamp and what a
    /// reopened modal shows.
    ///
    /// Returns `false` when either field holds text no rule could read: the
    /// save is refused, the modal stays open with *both* fields' text exactly
    /// as typed, and the status line names the offending field. Silently
    /// dropping a date the user typed would lose data with no signal.
    ///
    /// Both fields are interpreted before either is written, so a rejected
    /// save never leaves the good field rewritten under the user.
    fn resolve_task_form_dates(&mut self) -> bool {
        let today = Local::now().date_naive();
        let Some(form) = &mut self.modals.task_form else {
            return false;
        };
        let fields = [
            ("Defer Until", form.defer_until.clone()),
            ("Due By", form.due_by.clone()),
        ];
        let mut resolved = Vec::with_capacity(fields.len());
        for (label, text) in fields {
            match nl_date::interpret(&text, today) {
                DateInput::Empty => resolved.push(String::new()),
                DateInput::Resolved(date) => resolved.push(nl_date::to_iso(date)),
                DateInput::Unparsed => {
                    self.undo.feedback = Some(format!("{label}: can't read \"{text}\""));
                    return false;
                }
            }
        }
        let [defer, due] = resolved.try_into().expect("one entry per date field");
        form.defer_cursor = defer.len();
        form.defer_until = defer;
        form.due_cursor = due.len();
        form.due_by = due;
        true
    }

    pub(in crate::app::input) fn handle_task_form_calendar_key(
        form: &mut TaskFormState,
        key: KeyEvent,
    ) {
        match key.code {
            KeyCode::Char('h') => {
                form.calendar_date = form.calendar_date.pred_opt().unwrap_or(form.calendar_date);
            }
            KeyCode::Char('l') => {
                form.calendar_date = form.calendar_date.succ_opt().unwrap_or(form.calendar_date);
            }
            KeyCode::Char('k') => {
                form.calendar_date -= Duration::days(7);
            }
            KeyCode::Char('j') => {
                form.calendar_date += Duration::days(7);
            }
            KeyCode::Char('H') => {
                let m = form.calendar_date.month();
                let y = form.calendar_date.year();
                let (new_y, new_m) = if m == 1 { (y - 1, 12) } else { (y, m - 1) };
                form.calendar_date =
                    NaiveDate::from_ymd_opt(new_y, new_m, form.calendar_date.day().min(28))
                        .unwrap_or(form.calendar_date);
            }
            KeyCode::Char('L') => {
                let m = form.calendar_date.month();
                let y = form.calendar_date.year();
                let (new_y, new_m) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
                form.calendar_date =
                    NaiveDate::from_ymd_opt(new_y, new_m, form.calendar_date.day().min(28))
                        .unwrap_or(form.calendar_date);
            }
            KeyCode::Enter => {
                let date_str = form.calendar_date.format("%Y-%m-%d").to_string();
                let date_len = date_str.len();
                match form.calendar_target {
                    CalendarTarget::Defer => {
                        form.defer_until = date_str;
                        form.defer_cursor = date_len;
                    }
                    CalendarTarget::Due => {
                        form.due_by = date_str;
                        form.due_cursor = date_len;
                    }
                }
                form.show_calendar = false;
            }
            KeyCode::Esc => {
                form.show_calendar = false;
            }
            _ => {}
        }
    }

    pub(in crate::app::input) fn handle_task_form_location_picker_key(
        form: &mut TaskFormState,
        move_items: &[MoveTarget],
        key: KeyEvent,
    ) {
        match key.code {
            KeyCode::Esc => {
                form.show_location_picker = false;
                form.location_search.clear();
            }
            KeyCode::Enter => {
                let selected = form
                    .location_filtered
                    .get(form.location_selected)
                    .and_then(|&idx| move_items.get(idx))
                    .map(Self::move_target_to_sidebar_item);
                if selected.is_some() {
                    form.location = selected;
                    form.show_location_picker = false;
                    form.location_search.clear();
                }
            }
            KeyCode::Down => {
                form.location_selected =
                    next_row(form.location_selected, form.location_filtered.len());
            }
            KeyCode::Up => {
                form.location_selected = form.location_selected.saturating_sub(1);
            }
            KeyCode::Char(c) => {
                form.location_search.push(c);
                form.location_filtered =
                    filtered_location_indices(move_items, &form.location_search);
                form.location_selected = 0;
            }
            KeyCode::Backspace => {
                form.location_search.pop();
                form.location_filtered =
                    filtered_location_indices(move_items, &form.location_search);
                form.location_selected = 0;
            }
            KeyCode::Tab => {
                form.show_location_picker = false;
                form.location_search.clear();
                form.active_field = TaskFormField::DeferUntil;
            }
            _ => {}
        }
    }

    pub(in crate::app::input) fn handle_create_task_key(&mut self, key: KeyEvent) {
        if self.modals.task_form.is_none() {
            return;
        }
        if self.follow_up_editor_key(key)
            || self.task_form_shortcut_key(key)
            || self.task_form_notes_key(key)
            || self.task_form_edit_key(key)
            || self.task_form_cursor_key(key)
        {
            self.open_requested_repeat_editor();
            return;
        }
        self.task_form_text_key(key);
    }

    /// The Repeat row was activated: open the editor over the form, which
    /// comes back when the editor closes.
    pub(in crate::app::input) fn open_requested_repeat_editor(&mut self) {
        let Some(form) = self.modals.task_form.as_mut() else {
            return;
        };
        if !std::mem::take(&mut form.repeat_row.requested) {
            return;
        }
        if let Some(id) = form.editing_task_id.clone() {
            self.open_repeat_editor_for(&id, true);
        }
    }

    /// Save/emoji shortcuts and the two sub-pickers (calendar, location),
    /// which swallow every key while they are open.
    ///
    /// Returns `true` when the key was consumed.
    fn task_form_shortcut_key(&mut self, key: KeyEvent) -> bool {
        let Some(form) = &mut self.modals.task_form else {
            return false;
        };
        // Ctrl+S to save
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('s') {
            // Free-text dates become real dates here, at the one commit point.
            if !self.resolve_task_form_dates() {
                return true;
            }
            if self
                .modals
                .task_form
                .as_ref()
                .is_some_and(|f| f.editing_task_id.is_some())
            {
                if let Some(form) = self.modals.task_form.take() {
                    self.enqueue_mutation(PendingMutation::EditTask(form));
                }
            } else if let Some(form) = self.modals.task_form.take() {
                self.enqueue_mutation(PendingMutation::CreateTask(form));
            }
            self.input_mode = InputMode::Normal;
            return true;
        }

        // Ctrl+E to open emoji picker (for text fields)
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && key.code == KeyCode::Char('e')
            && matches!(
                form.active_field,
                TaskFormField::Title | TaskFormField::Tags | TaskFormField::Notes
            )
        {
            self.modals.emoji_return_mode = Some(InputMode::CreateTask);
            self.modals.emoji_picker = Some(EmojiPickerState::new());
            self.input_mode = InputMode::EmojiPicker;
            return true;
        }

        if form.show_calendar {
            Self::handle_task_form_calendar_key(form, key);
            return true;
        }

        if form.show_location_picker {
            Self::handle_task_form_location_picker_key(form, &self.move_modal.items, key);
            return true;
        }
        false
    }

    /// The notes field delegates to `edtui`, keeping only Tab/BackTab and the
    /// normal-mode Esc for itself.
    ///
    /// Returns `true` when the key was consumed.
    fn task_form_notes_key(&mut self, key: KeyEvent) -> bool {
        let Some(form) = &mut self.modals.task_form else {
            return false;
        };
        if form.active_field == TaskFormField::Notes {
            // Tab/BackTab always cycle fields
            if key.code == KeyCode::Tab {
                form.active_field = TaskFormField::Location;
                return true;
            }
            if key.code == KeyCode::BackTab {
                form.active_field = TaskFormField::Tags;
                return true;
            }
            // Ctrl+S already handled above
            // Esc in edtui normal mode closes modal
            if key.code == KeyCode::Esc {
                use edtui::EditorMode;
                if form.notes_state.mode == EditorMode::Normal {
                    self.modals.task_form = None;
                    self.input_mode = InputMode::Normal;
                    return true;
                }
            }
            // Delegate everything else to edtui
            let key_event = key;
            form.notes_handler
                .on_key_event(key_event, &mut form.notes_state);
            return true;
        }
        false
    }

    /// Field cycling, cancel, commit and the flag/today toggles.
    ///
    /// Returns `true` when the key was consumed.
    fn task_form_edit_key(&mut self, key: KeyEvent) -> bool {
        let today = Local::now().date_naive();
        let Some(form) = &mut self.modals.task_form else {
            return false;
        };
        match key.code {
            KeyCode::Esc => {
                self.modals.task_form = None;
                self.input_mode = InputMode::Normal;
            }
            KeyCode::Tab => {
                // 2-column cycle: Left column (Title→Tags→Notes), Right column
                // (Location→Defer→Due→Flagged→Today→Independent when offered)
                form.active_field = next_task_form_field(form.active_field);
                while !form.offers_field(form.active_field) {
                    form.active_field = next_task_form_field(form.active_field);
                }
            }
            KeyCode::BackTab => {
                form.active_field = previous_task_form_field(form.active_field);
                while !form.offers_field(form.active_field) {
                    form.active_field = previous_task_form_field(form.active_field);
                }
            }
            KeyCode::Enter => match form.active_field {
                TaskFormField::Tags => {
                    if !form.filtered_tags.is_empty()
                        && form.tag_select_index < form.filtered_tags.len()
                    {
                        let tag = form.filtered_tags[form.tag_select_index].clone();
                        if !form.selected_tags.iter().any(|t| t.id == tag.id) {
                            form.selected_tags.push(tag);
                        }
                    } else if !form.tag_input.is_empty()
                        && let Err(refusal) = form.add_typed_tag()
                    {
                        self.undo.feedback = Some(format!("Tag: {}", refusal.message()));
                        return true;
                    }
                    form.tag_input.clear();
                    form.tag_input_cursor = 0;
                    form.filtered_tags = self.data.tags.clone();
                    form.tag_select_index = 0;
                }
                TaskFormField::Location => {
                    form.show_location_picker = true;
                    form.location_search.clear();
                    form.location_filtered = (0..self.move_modal.items.len()).collect();
                    form.location_selected = 0;
                }
                // The calendar opens on whatever the field currently resolves
                // to, so "next tuesday" then Enter lands on that Tuesday.
                TaskFormField::DeferUntil => {
                    form.calendar_target = CalendarTarget::Defer;
                    form.show_calendar = true;
                    if let Some(d) = nl_date::interpret(&form.defer_until, today).date() {
                        form.calendar_date = d;
                    }
                }
                TaskFormField::DueBy => {
                    form.calendar_target = CalendarTarget::Due;
                    form.show_calendar = true;
                    if let Some(d) = nl_date::interpret(&form.due_by, today).date() {
                        form.calendar_date = d;
                    }
                }
                TaskFormField::Flagged => {
                    form.is_flagged = !form.is_flagged;
                }
                TaskFormField::Today => {
                    form.is_today = !form.is_today;
                }
                TaskFormField::Independent => form.toggle_completion_independent(),
                TaskFormField::FollowUp => form.open_follow_up_editor(),
                TaskFormField::Repeat => form.repeat_row.requested = true,
                _ => {}
            },
            KeyCode::Char(' ')
                if matches!(
                    form.active_field,
                    TaskFormField::Flagged
                        | TaskFormField::Today
                        | TaskFormField::Independent
                        | TaskFormField::FollowUp
                        | TaskFormField::Repeat
                ) =>
            {
                match form.active_field {
                    TaskFormField::Flagged => {
                        form.is_flagged = !form.is_flagged;
                    }
                    TaskFormField::Today => {
                        form.is_today = !form.is_today;
                    }
                    TaskFormField::Independent => form.toggle_completion_independent(),
                    TaskFormField::FollowUp => form.open_follow_up_editor(),
                    TaskFormField::Repeat => form.repeat_row.requested = true,
                    _ => {}
                }
            }
            _ => return false,
        }
        true
    }

    /// Cursor and list-selection movement within a field.
    ///
    /// Returns `true` when the key was consumed.
    fn task_form_cursor_key(&mut self, key: KeyEvent) -> bool {
        let Some(form) = &mut self.modals.task_form else {
            return false;
        };
        match key.code {
            KeyCode::Down => match form.active_field {
                TaskFormField::Tags => {
                    if !form.filtered_tags.is_empty() {
                        form.tag_select_index =
                            (form.tag_select_index + 1).min(form.filtered_tags.len() - 1);
                    }
                }
                TaskFormField::Flagged => {
                    form.active_field = TaskFormField::Today;
                }
                TaskFormField::Today => {
                    form.active_field = form.field_after_today();
                }
                TaskFormField::Independent => {
                    form.active_field = form.field_after_independent();
                }
                TaskFormField::FollowUp => {
                    form.active_field = form.field_after_follow_up();
                }
                TaskFormField::Repeat => {
                    form.active_field = TaskFormField::Title;
                }
                _ => {}
            },
            KeyCode::Up => match form.active_field {
                TaskFormField::Tags => {
                    form.tag_select_index = form.tag_select_index.saturating_sub(1);
                }
                TaskFormField::Independent => {
                    form.active_field = TaskFormField::Today;
                }
                TaskFormField::FollowUp => {
                    form.active_field = form.field_before_follow_up();
                }
                TaskFormField::Repeat => {
                    form.active_field = form.field_before_repeat();
                }
                TaskFormField::Today => {
                    form.active_field = TaskFormField::Flagged;
                }
                TaskFormField::Flagged => {
                    form.active_field = TaskFormField::DueBy;
                }
                _ => {}
            },
            KeyCode::Left => match form.active_field {
                TaskFormField::Title => {
                    form.title_cursor = prev_char_boundary(&form.title, form.title_cursor);
                }
                TaskFormField::Tags => {
                    form.tag_input_cursor =
                        prev_char_boundary(&form.tag_input, form.tag_input_cursor);
                }
                TaskFormField::DeferUntil => {
                    form.defer_cursor = prev_char_boundary(&form.defer_until, form.defer_cursor);
                }
                TaskFormField::DueBy => {
                    form.due_cursor = prev_char_boundary(&form.due_by, form.due_cursor);
                }
                _ => {}
            },
            KeyCode::Right => match form.active_field {
                TaskFormField::Title => {
                    form.title_cursor = next_char_boundary(&form.title, form.title_cursor);
                }
                TaskFormField::Tags => {
                    form.tag_input_cursor =
                        next_char_boundary(&form.tag_input, form.tag_input_cursor);
                }
                TaskFormField::DeferUntil => {
                    form.defer_cursor = next_char_boundary(&form.defer_until, form.defer_cursor);
                }
                TaskFormField::DueBy => {
                    form.due_cursor = next_char_boundary(&form.due_by, form.due_cursor);
                }
                _ => {}
            },
            KeyCode::Home => match form.active_field {
                TaskFormField::Title => {
                    form.title_cursor = 0;
                }
                TaskFormField::Tags => {
                    form.tag_input_cursor = 0;
                }
                TaskFormField::DeferUntil => {
                    form.defer_cursor = 0;
                }
                TaskFormField::DueBy => {
                    form.due_cursor = 0;
                }
                _ => {}
            },
            KeyCode::End => match form.active_field {
                TaskFormField::Title => {
                    form.title_cursor = form.title.len();
                }
                TaskFormField::Tags => {
                    form.tag_input_cursor = form.tag_input.len();
                }
                TaskFormField::DeferUntil => {
                    form.defer_cursor = form.defer_until.len();
                }
                TaskFormField::DueBy => {
                    form.due_cursor = form.due_by.len();
                }
                _ => {}
            },
            _ => return false,
        }
        true
    }

    /// Text entry into the focused field.
    ///
    /// Returns `true` when the key was consumed.
    fn task_form_text_key(&mut self, key: KeyEvent) -> bool {
        let Some(form) = &mut self.modals.task_form else {
            return false;
        };
        match key.code {
            KeyCode::Backspace => match form.active_field {
                TaskFormField::Title => {
                    form.title_cursor = delete_char_before(&mut form.title, form.title_cursor);
                }
                TaskFormField::Tags => {
                    if form.tag_input_cursor > 0 {
                        form.tag_input_cursor =
                            delete_char_before(&mut form.tag_input, form.tag_input_cursor);
                        self.update_tag_filter();
                    } else if form.tag_input.is_empty() && !form.selected_tags.is_empty() {
                        form.selected_tags.pop();
                    }
                }
                TaskFormField::DeferUntil => {
                    form.defer_cursor =
                        delete_char_before(&mut form.defer_until, form.defer_cursor);
                }
                TaskFormField::DueBy => {
                    form.due_cursor = delete_char_before(&mut form.due_by, form.due_cursor);
                }
                _ => {}
            },
            KeyCode::Char(c) => {
                match form.active_field {
                    TaskFormField::Title => {
                        form.title.insert(form.title_cursor, c);
                        form.title_cursor += c.len_utf8();
                    }
                    TaskFormField::Tags => {
                        form.tag_input.insert(form.tag_input_cursor, c);
                        form.tag_input_cursor += c.len_utf8();
                        self.update_tag_filter();
                    }
                    TaskFormField::DeferUntil => {
                        form.defer_until.insert(form.defer_cursor, c);
                        form.defer_cursor += c.len_utf8();
                    }
                    TaskFormField::DueBy => {
                        form.due_by.insert(form.due_cursor, c);
                        form.due_cursor += c.len_utf8();
                    }
                    // j/k navigation for non-text fields
                    TaskFormField::Flagged => {
                        if c == 'j' {
                            form.active_field = TaskFormField::Today;
                        }
                    }
                    TaskFormField::Today => {
                        if c == 'k' {
                            form.active_field = TaskFormField::Flagged;
                        } else if c == 'j' {
                            form.active_field = form.field_after_today();
                        }
                    }
                    TaskFormField::Independent => {
                        if c == 'k' {
                            form.active_field = TaskFormField::Today;
                        } else if c == 'j' {
                            form.active_field = form.field_after_independent();
                        }
                    }
                    TaskFormField::FollowUp => {
                        if c == 'k' {
                            form.active_field = form.field_before_follow_up();
                        } else if c == 'j' {
                            form.active_field = form.field_after_follow_up();
                        }
                    }
                    TaskFormField::Repeat => {
                        if c == 'k' {
                            form.active_field = form.field_before_repeat();
                        } else if c == 'j' {
                            form.active_field = TaskFormField::Title;
                        }
                    }
                    _ => {}
                }
            }
            _ => return false,
        }
        true
    }

    pub(in crate::app::input) fn handle_create_task_mouse(
        &mut self,
        mouse: ratatui::crossterm::event::MouseEvent,
    ) {
        let popup_rect = self.modals.task_form_rects.popup;
        let title_rect = self.modals.task_form_rects.title;
        let location_rect = self.modals.task_form_rects.location;
        let tags_rect = self.modals.task_form_rects.tags;
        let defer_rect = self.modals.task_form_rects.defer;
        let notes_rect = self.modals.task_form_rects.notes;
        let due_rect = self.modals.task_form_rects.due;
        let options_rect = self.modals.task_form_rects.options;
        let picker_rect = self.modals.task_form_rects.location_picker;
        let move_items_len = self.move_modal.items.len();

        // The follow-up editor is keyboard-only; the form underneath is inert.
        if self
            .modals
            .task_form
            .as_ref()
            .and_then(|f| f.follow_up.as_ref())
            .is_some_and(|s| s.editor.is_some())
        {
            return;
        }
        if let Some(ref mut form) = self.modals.task_form {
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    if form.show_location_picker
                        && Self::is_in_rect(mouse.column, mouse.row, picker_rect)
                    {
                        let list_top = picker_rect.y + 4;
                        if mouse.row >= list_top
                            && mouse.row < picker_rect.y + picker_rect.height - 1
                        {
                            let clicked = (mouse.row - list_top) as usize;
                            if clicked < form.location_filtered.len() {
                                let idx = form.location_filtered[clicked];
                                let target = &self.move_modal.items[idx];
                                form.location = Some(Self::move_target_to_sidebar_item(target));
                                form.show_location_picker = false;
                                form.location_search.clear();
                            }
                        }
                        return;
                    }

                    if Self::is_in_rect(mouse.column, mouse.row, title_rect) {
                        form.active_field = TaskFormField::Title;
                        form.show_location_picker = false;
                    } else if Self::is_in_rect(mouse.column, mouse.row, location_rect) {
                        form.active_field = TaskFormField::Location;
                        form.show_location_picker = true;
                        form.location_search.clear();
                        form.location_filtered = (0..move_items_len).collect();
                        form.location_selected = 0;
                    } else if Self::is_in_rect(mouse.column, mouse.row, tags_rect) {
                        form.active_field = TaskFormField::Tags;
                        form.show_location_picker = false;
                    } else if Self::is_in_rect(mouse.column, mouse.row, defer_rect) {
                        form.active_field = TaskFormField::DeferUntil;
                        form.show_location_picker = false;
                    } else if Self::is_in_rect(mouse.column, mouse.row, notes_rect) {
                        form.active_field = TaskFormField::Notes;
                        form.show_location_picker = false;
                    } else if Self::is_in_rect(mouse.column, mouse.row, due_rect) {
                        form.active_field = TaskFormField::DueBy;
                        form.show_location_picker = false;
                    } else if Self::is_in_rect(mouse.column, mouse.row, options_rect) {
                        form.show_location_picker = false;
                        let inner_y = mouse.row.saturating_sub(options_rect.y + 1);
                        if inner_y == 0 {
                            form.active_field = TaskFormField::Flagged;
                            form.is_flagged = !form.is_flagged;
                        } else if inner_y == 1 {
                            form.active_field = TaskFormField::Today;
                            form.is_today = !form.is_today;
                        } else if inner_y == 2 && form.completion_independent.is_some() {
                            form.active_field = TaskFormField::Independent;
                            form.toggle_completion_independent();
                        } else if inner_y == form.follow_up_row() && form.follow_up.is_some() {
                            form.active_field = TaskFormField::FollowUp;
                            form.open_follow_up_editor();
                        } else if inner_y == form.repeat_row_index() && form.repeat_row.offered {
                            form.active_field = TaskFormField::Repeat;
                            form.repeat_row.requested = true;
                        }
                    } else if !Self::is_in_rect(mouse.column, mouse.row, popup_rect) {
                        self.modals.task_form = None;
                        self.input_mode = InputMode::Normal;
                    }
                }
                MouseEventKind::ScrollUp if form.show_location_picker => {
                    form.location_selected = form.location_selected.saturating_sub(1);
                }
                MouseEventKind::ScrollDown if form.show_location_picker => {
                    form.location_selected =
                        next_row(form.location_selected, form.location_filtered.len());
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests;
