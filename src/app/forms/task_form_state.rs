//! State of the task create/edit form: which field has focus, the text
//! fields and their cursors, tags, notes editor, dates, location picker and
//! the optional follow-up editor.

use chrono::NaiveDate;
use edtui::{EditorEventHandler, EditorState};

use crate::app::{SidebarItem, forms::follow_up, repeat};
use crate::core::gtd::GtdStatus;
use crate::models::Tag;

/// Form field for task creation
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaskFormField {
    Title,
    Tags,
    Notes,
    DeferUntil,
    DueBy,
    Flagged,
    Today,
    /// "Subtasks complete parent: Mirror / Independent" — offered only while
    /// editing a top-level task (`TaskFormState::completion_independent`).
    Independent,
    /// "Follow-up" — the `onComplete` createTask action (`cli-task-options`),
    /// offered on every non-header task (`TaskFormState::follow_up`).
    FollowUp,
    /// "Repeat" — opens the Repeat editor over the form (`add-cli-repeat-rules`);
    /// offered while editing a top-level task (`TaskFormState::repeat_row`).
    Repeat,
    Location,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub(crate) enum CalendarTarget {
    Defer,
    Due,
}

/// State for task creation form
#[derive(Clone)]
pub(crate) struct TaskFormState {
    pub active_field: TaskFormField,
    pub title: String,
    pub title_cursor: usize,
    pub tag_input: String,
    pub tag_input_cursor: usize,
    pub selected_tags: Vec<Tag>,
    pub filtered_tags: Vec<Tag>,
    pub tag_select_index: usize,
    pub notes_state: EditorState,
    pub notes_handler: EditorEventHandler,
    pub defer_until: String,
    pub defer_cursor: usize,
    pub due_by: String,
    pub due_cursor: usize,
    pub is_flagged: bool,
    pub is_today: bool,
    pub location: Option<SidebarItem>,
    /// An explicit GTD status that overrides the one `location` would imply.
    ///
    /// The task form leaves this `None` and lets the location decide (with the
    /// Today checkbox winning). Single-line capture sets it when the line names
    /// a GTD box *and* a project — `@Roof @someday` has to file into `Roof`
    /// while still being Someday/Maybe, which `location` alone cannot say.
    /// Exactly one status still results, so D1 holds.
    pub gtd: Option<GtdStatus>,
    pub calendar_date: NaiveDate,
    pub show_calendar: bool,
    pub calendar_target: CalendarTarget,
    // Location picker (move-style)
    pub show_location_picker: bool,
    pub location_search: String,
    pub location_filtered: Vec<usize>,
    pub location_selected: usize,
    // Edit mode: Some(task_id) = editing, None = creating
    pub editing_task_id: Option<String>,
    /// Capture only: create as the next sibling of this subtask.
    pub sibling_of: Option<String>,
    /// The subtask completion option (`cli-subtasks` *Task Options Are
    /// Preserved*): `Some(independent)` while the form offers it — editing a
    /// top-level task — and `None` otherwise (subtasks never show it).
    pub completion_independent: Option<bool>,
    /// The follow-up draft (`cli-task-options`): `Some` while the form offers
    /// it — create (`N`) and edit (`e`) of a non-header task — and `None`
    /// on the `n` capture line.
    pub follow_up: Option<follow_up::FollowUpState>,
    /// The Repeat row (`add-cli-repeat-rules`).
    pub repeat_row: repeat::RepeatRow,
}
