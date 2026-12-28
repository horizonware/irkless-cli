//! Single-line task capture (`InputMode::Capture`), opened with `n`.
//!
//! One text field does the work of the whole task form: the line is parsed by
//! [`crate::core::capture`] on every keystroke, and what the summary shows is
//! what Enter commits. This module owns only the *editing* — typing, the
//! `#`/`@` sub-picker, and turning the final [`ParsedCapture`] into the
//! `TaskFormState` the existing `CreateTask` mutation already accepts. The
//! grammar itself lives in `core`, with no terminal in sight.
//!
//! Nothing is created until Enter: a new `#tag` is minted here, at commit
//! time, so an abandoned capture leaves no orphan behind.

use chrono::Utc;
use edtui::{EditorEventHandler, EditorState};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{
    App, CalendarTarget, CapturePicker, CaptureState, InputMode, PendingMutation, SidebarItem,
    TaskFormField, TaskFormState,
};
use crate::core::capture::{self, ActiveSigil, CaptureTarget, ParsedCapture, TagRef, TargetKind};
use crate::core::commands::{TagRefusal, validate_tag};
use crate::core::gtd::GtdStatus;
use crate::models::Tag;

/// How many suggestions the sub-picker offers at once.
const PICKER_LIMIT: usize = 8;

impl App {
    /// Open single-line capture, defaulting to the location the current view
    /// implies. `@@` files to the Inbox from anywhere, so there is no reason
    /// for `n` to be pinned to it the way the old modal was.
    pub(crate) fn open_capture(&mut self) {
        self.remember_plan_for_new_tasks();
        let (targets, target_items) = self.capture_targets();
        let tag_names: Vec<String> = self.data.tags.iter().map(|tag| tag.name.clone()).collect();
        let mut state = CaptureState {
            line: String::new(),
            cursor: 0,
            default_location: self.get_current_create_location(),
            targets,
            target_items,
            tag_names,
            parsed: ParsedCapture::default(),
            picker: None,
            sibling_of: self.focused_sibling_binding(),
        };
        state.parsed = capture::parse(
            &state.line,
            Utc::now().date_naive(),
            &state.tag_names,
            &state.targets,
        );
        self.modals.capture = Some(state);
        self.input_mode = InputMode::Capture;
    }

    /// `n` on a focused subtask captures its next sibling (`cli-subtasks`
    /// *Next Sibling Capture*) — unless the parent is logged, a header or
    /// recurring, when capture stays an ordinary top-level task.
    fn focused_sibling_binding(&self) -> Option<(String, String)> {
        if self.selected_column != 1 {
            return None;
        }
        let i = self.task_list.state.selected()?;
        let crate::app::DisplayItem::Task(focused) = self.get_grouped_tasks().get(i)?.clone()
        else {
            return None;
        };
        if !self.renders_as_child(&focused) || focused.is_context_parent {
            return None;
        }
        let parent = self
            .data
            .tasks
            .iter()
            .find(|t| Some(t.id.as_str()) == focused.parent_id.as_deref())?;
        crate::core::subtasks::can_host_sibling(parent)
            .then(|| (focused.id.clone(), parent.title.clone()))
    }

    /// Every destination an `@` can name: the Inbox, the user's areas and
    /// projects, then the GTD boxes. Index-aligned with the `SidebarItem` each
    /// one resolves to, which is what the commit uses.
    fn capture_targets(&self) -> (Vec<CaptureTarget>, Vec<SidebarItem>) {
        let mut targets = vec![CaptureTarget::new("Inbox", TargetKind::Location)];
        let mut items = vec![SidebarItem::Inbox];
        for area in self.sorted_areas() {
            targets.push(CaptureTarget::new(&area.name, TargetKind::Location));
            items.push(SidebarItem::Area(area.id.clone()));
        }
        // A finished project is not a destination (web `capture-destination`).
        for project in self
            .data
            .projects
            .iter()
            .filter(|p| crate::core::project_state::is_capture_target(p))
        {
            targets.push(CaptureTarget::new(&project.name, TargetKind::Location));
            items.push(SidebarItem::Project(project.id.clone()));
        }
        // GTD boxes last, so a project named "Today" still wins its own name.
        for (label, aliases, item) in [
            ("Today", &["td"][..], SidebarItem::Today),
            (
                "Someday/Maybe",
                &["someday", "maybe"][..],
                SidebarItem::SomedayMaybe,
            ),
            ("Waiting For", &["waiting"][..], SidebarItem::WaitingFor),
            ("Delegated", &[][..], SidebarItem::Delegated),
        ] {
            targets.push(CaptureTarget::aliased(label, TargetKind::GtdBox, aliases));
            items.push(item);
        }
        (targets, items)
    }

    /// Keys while the capture line is open.
    pub(in crate::app::input) fn handle_capture_key(&mut self, key: KeyEvent) {
        let picker_open = self
            .modals
            .capture
            .as_ref()
            .is_some_and(|state| state.picker.is_some());
        match key.code {
            KeyCode::Esc => {
                if picker_open {
                    if let Some(state) = self.modals.capture.as_mut() {
                        state.picker = None;
                    }
                } else {
                    self.close_capture();
                }
            }
            KeyCode::Enter | KeyCode::Tab if picker_open => self.accept_capture_suggestion(),
            KeyCode::Enter => self.commit_capture(),
            KeyCode::Up if picker_open => self.move_capture_selection(-1),
            KeyCode::Down if picker_open => self.move_capture_selection(1),
            KeyCode::Left => self.move_capture_cursor(-1),
            KeyCode::Right => self.move_capture_cursor(1),
            KeyCode::Home => self.set_capture_cursor(0),
            KeyCode::End => {
                let end = self
                    .modals
                    .capture
                    .as_ref()
                    .map_or(0, |state| state.line.len());
                self.set_capture_cursor(end);
            }
            KeyCode::Backspace => self.capture_backspace(),
            KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.capture_insert(literal_char(ch, key.modifiers));
            }
            _ => {}
        }
    }

    fn close_capture(&mut self) {
        self.modals.capture = None;
        self.input_mode = InputMode::Normal;
    }

    // -- editing ------------------------------------------------------------

    fn capture_insert(&mut self, ch: char) {
        if let Some(state) = self.modals.capture.as_mut() {
            let at = state.cursor.min(state.line.len());
            state.line.insert(at, ch);
            state.cursor = at + ch.len_utf8();
        }
        self.refresh_capture();
    }

    /// Insert pasted text at the cursor, re-parsing (and refreshing the
    /// `@` / `#` picker) once (`app::input::paste`).
    pub(in crate::app::input) fn capture_insert_str(&mut self, text: &str) {
        if let Some(state) = self.modals.capture.as_mut() {
            let at =
                crate::app::display::text_cursor::floor_char_boundary(&state.line, state.cursor);
            state.line.insert_str(at, text);
            state.cursor = at + text.len();
        }
        self.refresh_capture();
    }

    fn capture_backspace(&mut self) {
        if let Some(state) = self.modals.capture.as_mut() {
            let Some(previous) = state.line[..state.cursor]
                .char_indices()
                .next_back()
                .map(|(index, _)| index)
            else {
                return;
            };
            state.line.remove(previous);
            state.cursor = previous;
        }
        self.refresh_capture();
    }

    fn move_capture_cursor(&mut self, delta: i32) {
        let Some(state) = self.modals.capture.as_ref() else {
            return;
        };
        let cursor = if delta < 0 {
            state.line[..state.cursor]
                .char_indices()
                .next_back()
                .map_or(0, |(index, _)| index)
        } else {
            state.line[state.cursor..]
                .chars()
                .next()
                .map_or(state.cursor, |ch| state.cursor + ch.len_utf8())
        };
        self.set_capture_cursor(cursor);
    }

    fn set_capture_cursor(&mut self, cursor: usize) {
        if let Some(state) = self.modals.capture.as_mut() {
            state.cursor = cursor.min(state.line.len());
        }
        self.refresh_capture();
    }

    fn move_capture_selection(&mut self, delta: i32) {
        let Some(picker) = self
            .modals
            .capture
            .as_mut()
            .and_then(|state| state.picker.as_mut())
        else {
            return;
        };
        if picker.matches.is_empty() {
            return;
        }
        let count = picker.matches.len();
        let step = if delta < 0 { count - 1 } else { 1 };
        picker.selected = (picker.selected + step) % count;
    }

    /// Re-parse the line and rebuild the sub-picker. Cheap enough to run on
    /// every keystroke: one short string and two in-memory name lists.
    fn refresh_capture(&mut self) {
        let today = Utc::now().date_naive();
        let Some(state) = self.modals.capture.as_mut() else {
            return;
        };
        state.parsed = capture::parse(&state.line, today, &state.tag_names, &state.targets);
        state.picker = build_picker(state);
    }

    /// Replace the token under the cursor with the highlighted suggestion.
    fn accept_capture_suggestion(&mut self) {
        if let Some(state) = self.modals.capture.as_mut() {
            let Some(picker) = state.picker.as_ref() else {
                return;
            };
            let Some(label) = picker.matches.get(picker.selected) else {
                return;
            };
            let replacement = capture::token_text(picker.sigil, label);
            let (start, end) = (picker.span.start, picker.span.end);
            if start > state.line.len() || end > state.line.len() {
                return;
            }
            state.line.replace_range(start..end, &replacement);
            // Land past a trailing space so the next word starts cleanly.
            state.cursor = start + replacement.len();
            if !state.line[state.cursor..].starts_with(' ') {
                state.line.insert(state.cursor, ' ');
            }
            state.cursor += 1;
        }
        self.refresh_capture();
    }

    // -- commit -------------------------------------------------------------

    /// Turn the parsed line into a task. A line with no title (empty, or pure
    /// control syntax) closes without creating anything.
    fn commit_capture(&mut self) {
        if let Some(refusal) = self.refused_capture_tag() {
            self.undo.feedback = Some(format!("Tag: {}", refusal.message()));
            return;
        }
        let Some(state) = self.modals.capture.take() else {
            self.input_mode = InputMode::Normal;
            return;
        };
        self.input_mode = InputMode::Normal;
        if !state.parsed.has_title() {
            return;
        }
        self.build_location_items();
        let form = self.capture_form(&state);
        self.enqueue_mutation(PendingMutation::CreateTask(form));
    }

    /// Why a new tag on the line can't be made.
    fn refused_capture_tag(&self) -> Option<TagRefusal> {
        let state = self.modals.capture.as_ref()?;
        state.parsed.tags.iter().find_map(|tag| match tag {
            TagRef::New(name) => validate_tag(&[], None, name, None).err(),
            TagRef::Existing(_) => None,
        })
    }

    fn capture_form(&self, state: &CaptureState) -> TaskFormState {
        let parsed = &state.parsed;
        let location = parsed
            .location
            .and_then(|index| state.target_items.get(index))
            .cloned()
            .or_else(|| state.default_location.clone());
        let gtd = parsed
            .gtd
            .and_then(|index| state.target_items.get(index))
            .and_then(gtd_status_for);
        let mut notes_state = EditorState::default();
        if let Some(note) = parsed.note.as_ref() {
            notes_state = EditorState::new(note.as_str().into());
        }
        TaskFormState {
            active_field: TaskFormField::Title,
            title: parsed.title.clone(),
            title_cursor: parsed.title.len(),
            tag_input: String::new(),
            tag_input_cursor: 0,
            selected_tags: self.capture_tags(state),
            filtered_tags: self.data.tags.clone(),
            tag_select_index: 0,
            notes_state,
            notes_handler: EditorEventHandler::default(),
            defer_until: parsed.defer.map(capture_iso).unwrap_or_default(),
            defer_cursor: 0,
            due_by: parsed.due.map(capture_iso).unwrap_or_default(),
            due_cursor: 0,
            is_flagged: false,
            is_today: false,
            location,
            gtd,
            calendar_date: Utc::now().date_naive(),
            show_calendar: false,
            calendar_target: CalendarTarget::Defer,
            show_location_picker: false,
            location_search: String::new(),
            location_filtered: (0..self.move_modal.items.len()).collect(),
            location_selected: 0,
            editing_task_id: None,
            opened: None,
            // An explicit `@` sends the task where it names, not beside the
            // focused subtask.
            sibling_of: state
                .sibling_of
                .as_ref()
                .filter(|_| parsed.location.is_none() && parsed.gtd.is_none())
                .map(|(id, _)| id.clone()),
            completion_independent: None,
            // Q3: no follow-up on the capture line.
            follow_up: None,
            repeat_row: crate::app::repeat::RepeatRow::default(),
        }
    }

    /// Resolve the line's tags, minting a real `Tag` for each name that had no
    /// match. It is saved with the task, so Esc leaves nothing behind.
    fn capture_tags(&self, state: &CaptureState) -> Vec<Tag> {
        state
            .parsed
            .tags
            .iter()
            .filter_map(|reference| match reference {
                TagRef::Existing(index) => self.data.tags.get(*index).cloned(),
                TagRef::New(name) => Some(Tag::typed(name.clone())),
            })
            .collect()
    }
}

/// The character a keypress should actually type.
///
/// On a UK Mac layout `#` is Opt-3, and the terminal reports it as `'3'` with
/// ALT rather than as `'#'` — so a capture line typed on a Mac would grow a
/// bare `3` and never open the tag picker. `input/normal/edit.rs` already
/// accepts Alt-3 as `#` for the standalone picker; this is the same
/// normalisation for text entry.
const fn literal_char(ch: char, modifiers: KeyModifiers) -> char {
    if ch == '3' && modifiers.contains(KeyModifiers::ALT) {
        '#'
    } else {
        ch
    }
}

/// The GTD status an `@`-named box sets. Locations return `None` — they change
/// membership, not status.
fn gtd_status_for(item: &SidebarItem) -> Option<GtdStatus> {
    match item {
        SidebarItem::Today => Some(GtdStatus::Today),
        SidebarItem::SomedayMaybe => Some(GtdStatus::Someday),
        SidebarItem::WaitingFor => Some(GtdStatus::Waiting),
        SidebarItem::Delegated => Some(GtdStatus::Delegated),
        _ => None,
    }
}

fn capture_iso(date: chrono::NaiveDate) -> String {
    crate::core::nl_date::to_iso(date)
}

/// Suggestions for the `#`/`@` token under the cursor, prefix-matched on the
/// same punctuation-insensitive key the parser uses to resolve them.
///
/// A token that *already* names something exactly gets no picker. Otherwise a
/// fully-typed `@someday` would leave the list open and Enter would complete
/// the word the user had just finished typing instead of adding the task.
fn build_picker(state: &CaptureState) -> Option<CapturePicker> {
    let token = capture::active_token(&state.line, state.cursor)?;
    let query = search_key(&token.query);
    let names: Vec<&str> = match token.sigil {
        ActiveSigil::Tag => state.tag_names.iter().map(String::as_str).collect(),
        ActiveSigil::Target => state
            .targets
            .iter()
            .map(|target| target.label.as_str())
            .collect(),
    };
    let exact = match token.sigil {
        ActiveSigil::Tag => names.iter().any(|name| search_key(name) == query),
        ActiveSigil::Target => state.targets.iter().any(|target| {
            search_key(&target.label) == query
                || target
                    .aliases
                    .iter()
                    .any(|alias| search_key(alias) == query)
        }),
    };
    if exact {
        return None;
    }
    let matches: Vec<String> = match token.sigil {
        ActiveSigil::Tag => names
            .iter()
            .filter(|name| starts_with_key(name, &query))
            .take(PICKER_LIMIT)
            .map(|name| (*name).to_string())
            .collect(),
        ActiveSigil::Target => state
            .targets
            .iter()
            .filter(|target| {
                starts_with_key(&target.label, &query)
                    || target
                        .aliases
                        .iter()
                        .any(|alias| starts_with_key(alias, &query))
            })
            .take(PICKER_LIMIT)
            .map(|target| target.label.clone())
            .collect(),
    };
    if matches.is_empty() {
        return None;
    }
    Some(CapturePicker {
        sigil: token.sigil,
        span: token.span,
        matches,
        selected: 0,
    })
}

/// The same case- and punctuation-insensitive form the parser matches on.
fn search_key(text: &str) -> String {
    text.chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn starts_with_key(candidate: &str, query: &str) -> bool {
    search_key(candidate).starts_with(query)
}

#[cfg(test)]
mod tests;
