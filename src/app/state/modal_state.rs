//! Modal and prompt state types: input modes, delete/defer/leap/create/
//! quick-add/tag-picker/move state. Split out of `app/mod.rs` (LOC budget);
//! re-exported from `crate::app`.

use std::collections::HashSet;

use crate::app::SidebarItem;
use crate::core::commands::LocationTarget;
use crate::models::Tag;

#[derive(Debug)]
pub(crate) enum InputMode {
    Normal,
    EditingNotes,
    Search,
    CreateTask,
    /// Single-line task capture (`n`) — one field, parsed as it is typed.
    Capture,
    MoveTask,
    EmojiPicker,
    QuickAdd,
    InlineTagPicker,
    Reorder,
    CreateArea,
    CreateProject,
    CreateHeader,
    /// Modal creating or editing a Collection (Collections view only).
    CollectionForm,
    Leap,
    /// Modal confirming deletion of a Project or Area. Shows 3 options and
    /// routes to either a cascade delete or a content-move sub-flow.
    ConfirmDelete,
    /// Choice modal before completing a parent with open subtasks
    /// (`modals.complete_parent`): complete all, move open out, trash open.
    CompleteParent,
    /// One-line "Defer until:" prompt of a move into the Upcoming status
    /// group (`modals.defer_prompt`).
    DeferPrompt,
    /// The Today-slot picker (`cli-plans` D7).
    PlanPicker,
    /// The create-plan popover (`cli-plans` D7).
    PlanCreate,
    /// The `g t` picker of the focused task's tags (`nav::tag_jump`).
    TagJump,
    /// Project edit form (`modals.project_form`, `add-cli-project-area-edit`).
    ProjectForm,
    /// Tag create / edit form (`modals.tag_form`, `add-cli-tag-management`).
    TagForm,
    /// Area edit form (`modals.area_form`, `area-notes`): name + notes.
    AreaForm,
    /// Choice before completing a project with open tasks
    /// (`modals.complete_project`): complete all, trash remaining.
    CompleteProject,
    /// The path prompt of *Attach file…* (`attach.prompt`).
    AttachPrompt,
    /// The Repeat editor (`repeat.form`, `add-cli-repeat-rules`).
    RepeatForm,
    /// The read-only text viewer of an attachment (`attach.viewer`).
    AttachmentViewer,
}

/// The defer prompt of a move into the Upcoming status group: natural-
/// language dates as in capture; nothing is written until a date is given.
#[derive(Clone, Debug)]
pub(crate) struct DeferPromptState {
    pub task_id: String,
    pub input: String,
    /// Inline error after an empty or unreadable entry.
    pub error: Option<String>,
}

/// What the confirm-delete popup is about to delete.
#[derive(Clone, Debug)]
pub(crate) enum DeleteTarget {
    /// A live project: move to Trash (with its tasks, or after moving them out).
    Project(String),
    /// An area: hard delete (areas are never trashed, decision D6).
    Area(String),
    /// A trashed task, from inside the Trash view: permanent delete.
    TrashedTask(String),
    /// A trashed project, from inside the Trash view: permanent delete.
    TrashedProject(String),
    /// Empty Trash: every trashed row, permanently. Carries the ids asked about.
    EmptyTrash(Vec<String>),
    /// An attachment (server hard delete, not undoable) of a task / project.
    Attachment {
        parent: crate::core::attachments::AttachParent,
        id: String,
        name: String,
    },
    /// A tag (`add-cli-tag-management`): undoable; children move to the top
    /// level. Two-option confirm like the permanent targets.
    Tag(String),
}

impl DeleteTarget {
    /// Two-option confirm (delete / cancel) rather than the three-option
    /// move / delete / cancel one.
    pub(crate) const fn is_permanent(&self) -> bool {
        matches!(
            self,
            Self::TrashedTask(_)
                | Self::TrashedProject(_)
                | Self::EmptyTrash(_)
                | Self::Attachment { .. }
                | Self::Tag(_)
        )
    }

    /// Number of options the modal offers for this target.
    pub(crate) const fn option_count(&self) -> usize {
        if self.is_permanent() { 2 } else { 3 }
    }
}

/// Transient state for the confirm-delete modal.
#[derive(Clone, Debug)]
pub(crate) struct ConfirmDeleteState {
    pub target: DeleteTarget,
    /// Highlighted option. Three-option targets: 0 = Move contents,
    /// 1 = Delete everything, 2 = Cancel. Permanent targets: 0 = Delete,
    /// 1 = Cancel.
    pub selected: usize,
}

/// Where a leap match points. Used to reselect the right column/row on jump.
#[derive(Clone, Debug)]
pub(crate) enum LeapTarget {
    /// Index into the rebuilt `sidebar_items` (after any auto-expansion).
    Sidebar(usize),
    /// Index into the current `get_grouped_tasks()` result.
    Task(usize),
}

/// A single leap match: what to jump to, the label to paint, and the screen
/// cells to overlay.
#[derive(Clone, Debug)]
pub(crate) struct LeapMatch {
    pub target: LeapTarget,
    /// Label char ('a'..'z', '0'..'9'). `None` means "only match" — no label drawn.
    pub label: Option<char>,
    /// Terminal row (absolute) where the match is painted.
    pub screen_y: u16,
    /// Terminal col of the first of the 2 matched haystack cells.
    pub screen_x_match: u16,
    /// Terminal col where the label glyph should be painted (the cell
    /// immediately after the matched pair).
    pub label_cell_x: u16,
}

/// Transient state for an in-progress leap. Lives while `InputMode::Leap`.
#[derive(Clone, Debug)]
pub(crate) struct LeapState {
    /// 0, 1, or 2 chars accumulated so far.
    pub typed: String,
    /// Populated once `typed.len() == 2` and there are >= 2 matches. A single
    /// match triggers an immediate jump (no overlay needed).
    pub matches: Vec<LeapMatch>,
    /// Snapshot of `collapsed_areas` before auto-expansion, so Esc can restore.
    pub prev_collapsed: HashSet<String>,
}

/// Which field is active in the create area/project modal
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum CreateEntityField {
    Name,
    Position,
}

/// State for the create area/project modal
#[derive(Clone)]
pub(crate) struct CreateEntityState {
    pub name: String,
    pub name_cursor: usize,
    pub active_field: CreateEntityField,
    /// Options for the dropdown: (id, `display_label`)
    /// For areas: ("__top__", "At top"), then (`area_id`, "After: {name}") for each area
    /// For projects: ("__none__", "No Area"), then (`area_id`, `area_name`) for each area
    pub options: Vec<(String, String)>,
    pub selected_option: usize,
}

/// Which field is active in the Quick Add modal
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum QuickAddField {
    Text,
    Location,
}

/// State for Quick Add multi-line capture modal
#[derive(Clone)]
pub(crate) struct QuickAddState {
    pub lines: Vec<String>, // One string per line
    pub cursor_line: usize, // Current line index
    pub cursor_col: usize,  // Column within current line
    pub location: Option<SidebarItem>,
    pub active_field: QuickAddField,
    // Location picker (reuses move_items)
    pub show_location_picker: bool,
    pub location_search: String,
    pub location_filtered: Vec<usize>,
    pub location_selected: usize,
}

/// State for the inline tag picker opened with #
#[derive(Clone)]
pub(crate) struct InlineTagPickerState {
    pub task_id: String,
    pub search: String,
    pub filtered_tags: Vec<Tag>,
    pub selected_index: usize,
    pub current_tags: Vec<Tag>, // tags already on the task
    /// Those it had when the picker opened.
    pub opened_tags: Vec<Tag>,
    /// Marked tasks being tagged together, and the tags they all carried when
    /// the picker opened (`current_tags` starts as those).
    pub bulk: Option<(Vec<String>, Vec<Tag>)>,
}

/// Target location for the move-task modal.
#[derive(Clone, Debug)]
pub(crate) enum MoveTarget {
    Inbox,                                   // Inbox (for location picker)
    NoProject,                               // Remove from project/area
    Area(String, String),                    // (id, name)
    Project(String, String, Option<String>), // (id, name, area_name)
}

impl MoveTarget {
    pub(crate) fn location_target(&self) -> LocationTarget {
        match self {
            Self::Inbox => LocationTarget::Inbox,
            Self::NoProject => LocationTarget::NoProject,
            Self::Area(id, _) => LocationTarget::Area(id.clone()),
            Self::Project(id, _, _) => LocationTarget::Project(id.clone()),
        }
    }
}
