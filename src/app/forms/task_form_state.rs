//! State of the task create/edit form: which field has focus, the text
//! fields and their cursors, tags, notes editor, dates, location picker and
//! the optional follow-up editor.

use chrono::{NaiveDate, Utc};
use edtui::{EditorEventHandler, EditorState};

use crate::app::{SidebarItem, forms::follow_up, repeat};
use crate::core::commands::{TagRefusal, TaskEditLocation, TaskEditPatch, tag_named, validate_tag};
use crate::core::gtd::GtdStatus;
use crate::models::{Tag, Task};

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
    /// What it held when it was opened to edit a task.
    pub opened: Option<Box<TaskEditPatch>>,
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

impl TaskFormState {
    /// Put a new tag with the typed name on the task, unless it has one of
    /// that name. It is saved with the form.
    pub(crate) fn add_typed_tag(&mut self) -> Result<(), TagRefusal> {
        let name = self.tag_input.trim();
        validate_tag(&[], None, name, None)?;
        if tag_named(&self.selected_tags, name).is_none() {
            self.selected_tags.push(Tag::typed(name.to_string()));
        }
        Ok(())
    }

    /// The form to edit `task`, given every tag and how many locations there
    /// are to pick from.
    pub(crate) fn to_edit(task: &Task, tags: Vec<Tag>, locations: usize) -> Self {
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
            Some(n) if !n.is_empty() => EditorState::new(edtui::Lines::from(n.as_str())),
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
        let mut form = TaskFormState {
            active_field: TaskFormField::Title,
            title: task.title.clone(),
            title_cursor: title_len,
            tag_input: String::new(),
            tag_input_cursor: 0,
            selected_tags: task.tags.clone(),
            filtered_tags: tags,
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
            location_filtered: (0..locations).collect(),
            location_selected: 0,
            editing_task_id: Some(task.id.clone()),
            opened: None,
            sibling_of: None,
            // Top-level tasks only (a subtask's completion
            // always follows the mirror of its parent).
            completion_independent: task
                .parent_id
                .is_none()
                .then(|| task.is_completion_independent()),
            follow_up: (!task.is_header()).then(|| follow_up::FollowUpState::for_task(Some(task))),
            repeat_row: repeat::RepeatRow {
                offered: !task.is_header() && task.parent_id.is_none(),
                requested: false,
            },
        };
        form.opened = Some(Box::new(form.to_patch()));
        form
    }

    /// What it would write now.
    pub(crate) fn to_patch(&self) -> TaskEditPatch {
        let form = self;
        let notes_text: String = form.notes_state.lines.flatten(&Some('\n')).iter().collect();
        TaskEditPatch {
            title: form.title.clone(),
            notes: if notes_text.is_empty() {
                None
            } else {
                Some(notes_text)
            },
            start_date: if form.defer_until.is_empty() {
                None
            } else {
                Some(format!("{}T00:00:00Z", form.defer_until))
            },
            due_date: if form.due_by.is_empty() {
                None
            } else {
                Some(format!("{}T00:00:00Z", form.due_by))
            },
            is_flagged: form.is_flagged,
            is_in_today: form.is_today,
            location: match &form.location {
                Some(SidebarItem::Project(id)) => TaskEditLocation::Project(id.clone()),
                Some(SidebarItem::Area(id)) => TaskEditLocation::Area(id.clone()),
                Some(SidebarItem::SomedayMaybe) => TaskEditLocation::SomedayMaybe,
                Some(SidebarItem::WaitingFor) => TaskEditLocation::WaitingFor,
                Some(SidebarItem::Delegated) => TaskEditLocation::Delegated,
                Some(SidebarItem::Inbox) | None => TaskEditLocation::Inbox,
                _ => TaskEditLocation::Inbox,
            },
            tags: form.selected_tags.clone(),
            completion_independent: form.completion_independent,
            on_complete: form
                .follow_up
                .as_ref()
                .map(follow_up::FollowUpState::result),
        }
    }
}
