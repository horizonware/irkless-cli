//! Task-form Follow-up draft and its editor sub-modal (`cli-task-options`
//! *Follow-up Editor in the Task Form*, design D6). The draft lives on the
//! task form and is written only when the form is saved; the editor edits a
//! copy and hands it back on Enter (Esc discards the sub-edit only).

use crate::app::display::text_cursor::{
    delete_char_before, next_char_boundary, prev_char_boundary,
};
use crate::core::task_options::{CreateTaskAction, DUE_OFFSET_MAX};
use crate::models::Task;

/// The form's follow-up: on/off plus the action, kept while off so toggling
/// back on within the session restores it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FollowUpState {
    pub enabled: bool,
    pub action: CreateTaskAction,
    /// The editor sub-modal, while open.
    pub editor: Option<FollowUpEditor>,
}

impl FollowUpState {
    /// Seeded from the task being edited (`None` = a new task).
    pub(crate) fn for_task(task: Option<&Task>) -> Self {
        let action = task.and_then(Task::on_complete_action);
        Self {
            enabled: action.is_some(),
            action: action.unwrap_or_default(),
            editor: None,
        }
    }

    /// The field's one-line value: `Off` or `→ Waiting For · Chase: {title}`.
    pub(crate) fn summary(&self) -> String {
        if self.enabled {
            self.action.summary()
        } else {
            "Off".to_string()
        }
    }

    /// What saving writes: the action, or `None` to remove it.
    pub(crate) fn result(&self) -> Option<CreateTaskAction> {
        self.enabled.then(|| self.action.clone())
    }

    pub(crate) fn open_editor(&mut self) {
        self.editor = Some(FollowUpEditor::from_state(self));
    }

    /// Enter: validate and commit the editor into the draft. `Err` keeps the
    /// editor open with the message set.
    pub(crate) fn confirm_editor(&mut self) -> Result<(), &'static str> {
        let Some(editor) = self.editor.as_mut() else {
            return Ok(());
        };
        match editor.build() {
            Ok(action) => {
                self.enabled = editor.enabled;
                self.action = action;
                self.editor = None;
                Ok(())
            }
            Err(message) => {
                editor.error = Some(message);
                Err(message)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FollowUpField {
    Enabled,
    List,
    Title,
    Notes,
    InheritProject,
    InheritArea,
    InheritTags,
    Flag,
    DueIn,
}

impl FollowUpField {
    pub(crate) const ALL: [Self; 9] = [
        Self::Enabled,
        Self::List,
        Self::Title,
        Self::Notes,
        Self::InheritProject,
        Self::InheritArea,
        Self::InheritTags,
        Self::Flag,
        Self::DueIn,
    ];

    pub(crate) fn step(self, forward: bool) -> Self {
        let i = Self::ALL.iter().position(|f| *f == self).unwrap_or(0);
        let n = Self::ALL.len();
        Self::ALL[if forward {
            (i + 1) % n
        } else {
            (i + n - 1) % n
        }]
    }

    pub(crate) const fn is_text(self) -> bool {
        matches!(self, Self::Title | Self::Notes | Self::DueIn)
    }
}

/// The editor's working copy. Text fields hold what is typed; `build`
/// turns them back into an action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FollowUpEditor {
    pub field: FollowUpField,
    pub enabled: bool,
    pub action: CreateTaskAction,
    pub title: String,
    pub notes: String,
    pub due: String,
    /// Byte cursor into the active text field.
    pub cursor: usize,
    pub error: Option<&'static str>,
}

impl FollowUpEditor {
    fn from_state(state: &FollowUpState) -> Self {
        let action = state.action.clone();
        Self {
            field: FollowUpField::Enabled,
            enabled: state.enabled,
            title: action.title.clone(),
            notes: action.notes.clone().unwrap_or_default(),
            due: action
                .due_offset_days
                .map(|d| d.to_string())
                .unwrap_or_default(),
            action,
            cursor: 0,
            error: None,
        }
    }

    /// The action the fields describe, or the first invalid field. A
    /// disabled draft is kept as typed and never validated (nothing is
    /// written for it).
    pub(crate) fn build(&self) -> Result<CreateTaskAction, &'static str> {
        let due = match self.due.trim() {
            "" => None,
            text => match text.parse::<u32>() {
                Ok(days) if days <= DUE_OFFSET_MAX => Some(days),
                _ if self.enabled => return Err("Due in must be 0–365 days"),
                _ => None,
            },
        };
        let action = CreateTaskAction {
            title: self.title.clone(),
            notes: (!self.notes.is_empty()).then(|| self.notes.clone()),
            due_offset_days: due,
            ..self.action.clone()
        };
        match action.validation_error() {
            Some(message) if self.enabled => Err(message),
            _ => Ok(action),
        }
    }

    fn text_mut(&mut self) -> Option<&mut String> {
        match self.field {
            FollowUpField::Title => Some(&mut self.title),
            FollowUpField::Notes => Some(&mut self.notes),
            FollowUpField::DueIn => Some(&mut self.due),
            _ => None,
        }
    }

    pub(crate) fn text(&self) -> Option<&str> {
        match self.field {
            FollowUpField::Title => Some(&self.title),
            FollowUpField::Notes => Some(&self.notes),
            FollowUpField::DueIn => Some(&self.due),
            _ => None,
        }
    }

    pub(crate) fn move_field(&mut self, forward: bool) {
        self.field = self.field.step(forward);
        self.cursor = self.text().map_or(0, str::len);
    }

    /// Space on a switch; ←/→ on the list.
    pub(crate) fn toggle(&mut self) {
        match self.field {
            FollowUpField::Enabled => self.enabled = !self.enabled,
            FollowUpField::InheritProject => {
                self.action.inherit.project = !self.action.inherit.project;
            }
            FollowUpField::InheritArea => self.action.inherit.area = !self.action.inherit.area,
            FollowUpField::InheritTags => self.action.inherit.tags = !self.action.inherit.tags,
            FollowUpField::Flag => self.action.flagged = !self.action.flagged,
            FollowUpField::List => self.action.gtd = self.action.gtd.cycle(true),
            _ => {}
        }
        self.error = None;
    }

    pub(crate) fn left_right(&mut self, forward: bool) {
        if self.field == FollowUpField::List {
            self.action.gtd = self.action.gtd.cycle(forward);
            return;
        }
        let cursor = self.cursor;
        if let Some(text) = self.text() {
            self.cursor = if forward {
                next_char_boundary(text, cursor)
            } else {
                prev_char_boundary(text, cursor)
            };
        }
    }

    pub(crate) fn insert(&mut self, c: char) {
        if self.field == FollowUpField::DueIn && !c.is_ascii_digit() {
            return;
        }
        let cursor = self.cursor;
        if let Some(text) = self.text_mut() {
            let at = cursor.min(text.len());
            text.insert(at, c);
            self.cursor = at + c.len_utf8();
        }
        self.error = None;
    }

    pub(crate) fn backspace(&mut self) {
        let cursor = self.cursor;
        if let Some(text) = self.text_mut() {
            let at = delete_char_before(text, cursor.min(text.len()));
            self.cursor = at;
        }
        self.error = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::task_options::FollowUpList;

    #[test]
    fn a_new_task_starts_off_with_the_spec_defaults() {
        let mut state = FollowUpState::for_task(None);
        assert_eq!(state.summary(), "Off");
        state.open_editor();
        let editor = state.editor.as_mut().unwrap();
        editor.toggle();
        let action = editor.build().unwrap();
        assert_eq!(action.gtd, FollowUpList::Inbox);
        assert_eq!(action.title, "{title}");
        assert_eq!(action.notes, None);
        assert!(action.inherit.project && action.inherit.area && action.inherit.tags);
        assert!(!action.flagged);
        assert_eq!(action.due_offset_days, None);
    }

    #[test]
    fn escape_discards_the_sub_edit_and_enter_commits() {
        let mut state = FollowUpState::for_task(None);
        state.open_editor();
        state.editor.as_mut().unwrap().toggle();
        state.editor = None; // Esc
        assert!(!state.enabled && state.result().is_none());

        state.open_editor();
        let editor = state.editor.as_mut().unwrap();
        editor.toggle();
        editor.move_field(true);
        editor.left_right(true);
        state.confirm_editor().unwrap();
        assert_eq!(state.summary(), "→ Today · {title}");
        assert!(state.editor.is_none());
    }

    #[test]
    fn invalid_values_are_refused_and_named() {
        let mut state = FollowUpState::for_task(None);
        state.open_editor();
        let editor = state.editor.as_mut().unwrap();
        editor.toggle();
        editor.field = FollowUpField::Title;
        editor.cursor = editor.title.len();
        for _ in 0..7 {
            editor.backspace();
        }
        assert_eq!(state.confirm_editor(), Err("Title is required"));
        assert!(state.editor.is_some(), "stays open");

        let editor = state.editor.as_mut().unwrap();
        editor.insert('x');
        editor.field = FollowUpField::DueIn;
        for c in "400".chars() {
            editor.insert(c);
        }
        assert_eq!(state.confirm_editor(), Err("Due in must be 0–365 days"));
        let editor = state.editor.as_mut().unwrap();
        editor.backspace();
        editor.insert('a');
        assert_eq!(editor.due, "40", "digits only");
        assert!(state.confirm_editor().is_ok());
        assert_eq!(state.action.due_offset_days, Some(40));
    }

    #[test]
    fn a_disabled_draft_keeps_its_fields() {
        let mut state = FollowUpState {
            enabled: true,
            action: CreateTaskAction {
                title: "Chase".into(),
                ..CreateTaskAction::default()
            },
            editor: None,
        };
        state.open_editor();
        state.editor.as_mut().unwrap().toggle();
        state.confirm_editor().unwrap();
        assert_eq!(state.result(), None);
        assert_eq!(state.action.title, "Chase", "kept while off");
    }
}
