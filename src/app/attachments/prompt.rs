//! Key handling of the attach picker (`InputMode::AttachPrompt`). Letters
//! always edit the path; the list follows it. `↑`/`↓` (`Ctrl-p`/`Ctrl-n`)
//! select, `→` opens a folder, `←` goes up, `Tab` / `Shift-Tab` complete to
//! the selection and cycle it, `Enter` attaches the file the path names (or
//! the selected one; a folder opens), `Esc` cancels. Mouse: a click selects
//! an entry, a double click acts on it like `Enter` (a folder opens, a file
//! attaches), the wheel moves the selection. Saving an attachment
//! ([`super::save`]) uses the same keys; only `Enter` differs.

use std::path::{Path, PathBuf};

use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

use super::PathPromptState;
use super::browser::{
    Entry, MAX_ENTRIES, dir_path, display_dir, filter, list_dir, parent_input, split_input,
};
use super::path::check_file;
use crate::app::nav::list_nav::next_row;
use crate::app::{App, InputMode, PendingMutation};
use crate::core::attachments::{clean_input, resolve_path};

impl PathPromptState {
    /// The segment the list is filtered by: frozen while `Tab` cycles.
    fn segment(&self) -> String {
        self.cycle
            .clone()
            .unwrap_or_else(|| split_input(&self.input).1)
    }

    /// The listing entries shown, as indices into `listing.entries`.
    pub(crate) fn matches(&self) -> Vec<usize> {
        let segment = self.segment();
        if self.save.is_some() {
            return self.save_matches(&segment).unwrap_or_default();
        }
        self.listing
            .as_ref()
            .map(|l| filter(&l.entries, &segment))
            .unwrap_or_default()
    }

    pub(crate) fn selected_entry(&self) -> Option<&Entry> {
        let i = *self.matches().get(self.selected)?;
        self.listing.as_ref()?.entries.get(i)
    }

    /// Re-read the folder only when the input names a different one. An
    /// empty input lists nothing.
    pub(crate) fn refresh(&mut self, home: Option<&Path>) {
        if clean_input(&self.input).is_empty() {
            self.listing = None;
            return;
        }
        let dir = dir_path(&split_input(&self.input).0, home);
        if self.listing.as_ref().is_none_or(|l| l.dir != dir) {
            self.listing = Some(list_dir(&dir, MAX_ENTRIES));
        }
    }

    /// Replace the input after an edit: ends a `Tab` cycle and the prefill,
    /// clears the error, selects the first match.
    fn set_input(&mut self, input: String, home: Option<&Path>) {
        self.input = input;
        self.error = None;
        self.cycle = None;
        self.pristine = false;
        self.selected = 0;
        self.set_browsing(false);
        self.refresh(home);
    }

    fn descend(&mut self, name: &str, home: Option<&Path>) {
        let dir_part = split_input(&self.input).0;
        self.open_dir(format!("{dir_part}{name}/"), home);
    }

    /// Show the folder `dir_part` names; a save keeps its file name.
    fn open_dir(&mut self, dir_part: String, home: Option<&Path>) {
        let input = self.save_input_in(&dir_part, home).unwrap_or(dir_part);
        self.set_input(input, home);
    }

    /// While saving: whether the user is choosing from the folder list.
    fn set_browsing(&mut self, browsing: bool) {
        if let Some(save) = self.save.as_mut() {
            save.browsing = browsing;
        }
    }

    /// One folder up, with the folder just left selected.
    fn go_up(&mut self, home: Option<&Path>) {
        let (up, left) = parent_input(&split_input(&self.input).0, home);
        self.open_dir(up, home);
        self.select_folder(left);
    }

    fn select_folder(&mut self, left: Option<String>) {
        if let Some(left) = left
            && let Some(listing) = &self.listing
        {
            let matches = self.matches();
            if let Some(pos) = matches
                .iter()
                .position(|&i| listing.entries[i].name == left)
            {
                self.selected = pos;
            }
        }
    }

    /// `↑`/`↓`: move the selection (clamped). While cycling, the input
    /// follows it, like a menu completion.
    fn move_selection(&mut self, down: bool) {
        let count = self.matches().len();
        if count == 0 {
            return;
        }
        // While saving, the first press only shows where the selection is.
        let shown = self.highlights();
        self.set_browsing(true);
        self.selected = if !shown {
            self.selected.min(count - 1)
        } else if down {
            next_row(self.selected, count)
        } else {
            self.selected.saturating_sub(1)
        };
        self.error = None;
        if self.cycle.is_some() {
            self.complete_to_selection();
        }
    }

    /// A click on entry `index` (into [`Self::matches`]): select it, the
    /// input following while cycling, as `↑`/`↓` do.
    fn select_row(&mut self, index: usize) {
        self.selected = index;
        self.set_browsing(true);
        self.error = None;
        if self.cycle.is_some() {
            self.complete_to_selection();
        }
    }

    fn complete_to_selection(&mut self) {
        if let Some(name) = self.selected_entry().map(|e| e.name.clone()) {
            let dir_part = split_input(&self.input).0;
            self.input = format!("{dir_part}{name}");
            self.error = None;
        }
    }

    /// `Tab` / `Shift-Tab`: a single match completes fully (a folder opens);
    /// several start a cycle at the selection, and each further press moves
    /// it, wrapping.
    fn tab(&mut self, forward: bool, home: Option<&Path>) {
        let count = self.matches().len();
        if count == 0 {
            return;
        }
        if self.cycle.is_none() {
            if count == 1 {
                let Some(entry) = self.selected_entry().cloned() else {
                    return;
                };
                if entry.is_dir {
                    self.descend(&entry.name, home);
                } else {
                    let dir_part = split_input(&self.input).0;
                    self.set_input(format!("{dir_part}{}", entry.name), home);
                }
                return;
            }
            self.cycle = Some(split_input(&self.input).1);
            self.pristine = false;
        } else if forward {
            self.selected = (self.selected + 1) % count;
        } else {
            self.selected = (self.selected + count - 1) % count;
        }
        self.complete_to_selection();
    }

    /// `Backspace`: on an empty segment it drops the last folder (not `~/`
    /// or `/` themselves); otherwise it deletes a character.
    fn backspace(&mut self, home: Option<&Path>) {
        let (dir_part, segment) = split_input(&self.input);
        let climbs = segment.is_empty()
            && self.cycle.is_none()
            && !matches!(dir_part.as_str(), "" | "/" | "~/")
            && parent_input(&dir_part, home).1.is_some();
        if climbs {
            // Deleting never brings a save's file name back.
            let (up, left) = parent_input(&dir_part, home);
            self.set_input(up, home);
            self.select_folder(left);
        } else {
            let mut input = std::mem::take(&mut self.input);
            input.pop();
            self.set_input(input, home);
        }
    }

    fn type_char(&mut self, c: char, home: Option<&Path>) {
        let mut input = if self.pristine && matches!(c, '/' | '~' | '"' | '\'') {
            String::new()
        } else {
            std::mem::take(&mut self.input)
        };
        input.push(c);
        self.set_input(input, home);
    }

    /// A pasted (or dropped) path: the same rule as typing it, applied once.
    /// When the prefill is untouched and the text starts with `/`, `~` or a
    /// quote, it replaces the prefill; otherwise it appends. One `set_input`,
    /// so the folder is read once.
    /// Leading whitespace is ignored for that test (and dropped when the
    /// path replaces the prefill). An empty paste changes nothing.
    pub(crate) fn paste_str(&mut self, text: &str, home: Option<&Path>) {
        let trimmed = text.trim_start();
        if trimmed.is_empty() {
            return;
        }
        let input = if self.pristine && trimmed.starts_with(['/', '~', '"', '\'']) {
            trimmed.to_string()
        } else {
            let mut input = std::mem::take(&mut self.input);
            input.push_str(text);
            input
        };
        self.set_input(input, home);
    }
}

/// What `Enter` does with the picker as it stands.
pub(super) enum EnterAction {
    Upload(PathBuf),
    /// Open the listed folder of this name.
    Open(String),
    Refuse(&'static str),
    /// Saving: open the folder this directory part names.
    OpenPath(String),
    /// Saving: write the file here.
    Save(PathBuf),
    /// Saving: the name is taken; this input has a free one.
    Taken(String),
}

fn enter_action(prompt: &PathPromptState, home: Option<&Path>) -> EnterAction {
    if prompt.save.is_some() {
        return prompt.save_action(home);
    }
    // A path naming a file wins: typed, pasted or dropped.
    let typed = resolve_path(&prompt.input, home);
    let first_refusal = match &typed {
        Ok(path) => match check_file(path) {
            Ok(_) => return EnterAction::Upload(path.clone()),
            Err(refusal) => refusal,
        },
        Err(refusal) => return EnterAction::Refuse(refusal.message()),
    };
    selection_action(prompt, home).unwrap_or(EnterAction::Refuse(first_refusal.message()))
}

/// Acting on the selected entry: a folder opens, a file attaches.
fn selection_action(prompt: &PathPromptState, home: Option<&Path>) -> Option<EnterAction> {
    let entry = prompt.selected_entry()?;
    if entry.is_dir {
        return Some(EnterAction::Open(entry.name.clone()));
    }
    let path = dir_path(&split_input(&prompt.input).0, home).join(&entry.name);
    Some(match check_file(&path) {
        Ok(_) => EnterAction::Upload(path),
        Err(refusal) => EnterAction::Refuse(refusal.message()),
    })
}

impl App {
    pub(crate) fn handle_attach_prompt_key(&mut self, key: KeyEvent) {
        let home = dirs::home_dir();
        let home = home.as_deref();
        let Some(prompt) = self.attach.prompt.as_mut() else {
            self.input_mode = InputMode::Normal;
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                self.close_path_prompt();
            }
            KeyCode::Enter => {
                let action = enter_action(prompt, home);
                self.run_enter_action(action, home);
            }
            KeyCode::Up => prompt.move_selection(false),
            KeyCode::Down => prompt.move_selection(true),
            KeyCode::Char('p') if ctrl => prompt.move_selection(false),
            KeyCode::Char('n') if ctrl => prompt.move_selection(true),
            KeyCode::Right => {
                if let Some(name) = prompt
                    .selected_entry()
                    .filter(|e| e.is_dir && prompt.highlights())
                    .map(|e| e.name.clone())
                {
                    prompt.descend(&name, home);
                }
            }
            KeyCode::Left if !clean_input(&prompt.input).is_empty() => prompt.go_up(home),
            KeyCode::Tab => prompt.tab(true, home),
            KeyCode::BackTab => prompt.tab(false, home),
            KeyCode::Backspace => prompt.backspace(home),
            KeyCode::Char('u') if ctrl => prompt.set_input(String::new(), home),
            KeyCode::Char(c) if !ctrl => prompt.type_char(c, home),
            _ => {}
        }
    }

    /// Mouse over the picker: the wheel moves the selection, a click selects
    /// the entry under it and a double click acts on it.
    pub(crate) fn handle_attach_prompt_mouse(&mut self, mouse: MouseEvent) {
        let home = dirs::home_dir();
        let home = home.as_deref();
        let Some(prompt) = self.attach.prompt.as_mut() else {
            return;
        };
        match mouse.kind {
            MouseEventKind::ScrollUp => prompt.move_selection(false),
            MouseEventKind::ScrollDown => prompt.move_selection(true),
            MouseEventKind::Down(MouseButton::Left) => {
                let Some(index) = self
                    .rects
                    .attach_list
                    .line_at(mouse.column, mouse.row)
                    .filter(|&i| i < prompt.matches().len())
                else {
                    return;
                };
                prompt.select_row(index);
                if self.click.register(index)
                    && let Some(action) = selection_action(prompt, home)
                {
                    self.run_enter_action(action, home);
                }
            }
            _ => {}
        }
    }

    fn run_enter_action(&mut self, action: EnterAction, home: Option<&Path>) {
        let Some(prompt) = self.attach.prompt.as_mut() else {
            return;
        };
        match action {
            EnterAction::Upload(path) => {
                let parent = prompt.parent.clone();
                self.attach.prompt = None;
                self.input_mode = InputMode::Normal;
                if let Some(dir) = path.parent() {
                    self.attach.last_dir = Some(display_dir(dir, home));
                    self.save_workspace();
                }
                self.enqueue_mutation(PendingMutation::UploadAttachment(parent, path));
            }
            EnterAction::Open(name) => {
                prompt.descend(&name, home);
                // The rows now list another folder: no double click spans it.
                self.click = Default::default();
            }
            EnterAction::OpenPath(dir_part) => {
                prompt.open_dir(dir_part, home);
                self.click = Default::default();
            }
            EnterAction::Taken(input) => prompt.offer_instead(input),
            EnterAction::Save(target) => self.queue_save(target),
            EnterAction::Refuse(message) => prompt.error = Some(message.to_string()),
        }
    }
}
