//! Grouped transient UI state for [`App`](crate::app::App).
//!
//! `App` is the crate's central state machine and its flat field list is the
//! main pressure point against the god-struct budget in
//! `.claude/rules/rust-standards.md`. Each struct here collects one cohesive
//! slice of *view* state — the search overlay, the move modal, the info pane,
//! and so on — so `App` carries a single field per concern instead of five or
//! six. These are plain data holders: behaviour stays on `App` (or on the
//! feature module that owns the concern), and nothing here reaches into the
//! store, the sync layer, or Ratatui.

use edtui::{EditorEventHandler, EditorState};
use ratatui::layout::Rect;
use ratatui::widgets::ListState;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use crate::app::forms::emoji_picker::EmojiPickerState;
use crate::app::forms::sent::{NotesEdit, SentForm};
use crate::app::{
    CollectionFormState, ConfirmDeleteState, CreateEntityState, InfoItem, InlineTagPickerState,
    InputMode, LeapState, LogbookDateFilter, MoveTarget, QuickAddState, SearchResult, SidebarItem,
    SidebarView, TaskFilter, TaskFormRects, TaskFormState,
};
use crate::core::capture::{ActiveSigil, CaptureTarget, ParsedCapture, Span};
use crate::theme::Theme;

/// Incremental-search overlay state. Live while `InputMode::Search`; the
/// results list survives the mode exit so `n`/`N` can keep stepping through it.
#[derive(Default)]
pub(crate) struct SearchUi {
    pub query: String,
    /// Byte cursor into `query`.
    pub cursor: usize,
    pub results: Vec<SearchResult>,
    /// Index into `results` of the highlighted match.
    pub selected: usize,
}

/// The "move task" modal — a filterable list of destinations.
///
/// It doubles as the destination picker for the confirm-delete flow: when
/// `for_delete_project` / `for_delete_area` is set, committing a selection
/// rolls into a queued project/area delete instead of moving a single task.
#[derive(Default)]
pub(crate) struct MoveModalUi {
    pub search: String,
    pub items: Vec<MoveTarget>,
    /// Indices into `items` surviving the current `search`.
    pub filtered: Vec<usize>,
    /// Index into `filtered` of the highlighted destination.
    pub selected: usize,
    /// Stored for mouse hit detection.
    pub popup_rect: Rect,
    /// The task it was opened to move, whatever is selected later. Marked
    /// tasks go first.
    pub for_task: Option<String>,
    /// Set while the modal is picking a move-target for a project delete.
    pub for_delete_project: Option<String>,
    /// Set while the modal is picking a move-target for an area delete.
    pub for_delete_area: Option<String>,
    /// Set while the modal is picking a task ⇄ project conversion's
    /// destination (`C` `C`).
    pub for_convert: Option<ConvertPick>,
}

impl MoveModalUi {
    /// Drop what it was opened for.
    pub(crate) fn forget_what_for(&mut self) {
        self.for_task = None;
        self.for_delete_project = None;
        self.for_delete_area = None;
        self.for_convert = None;
    }
}

/// What the move picker is choosing a destination for, in a conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConvertPick {
    /// Task id → a new project in the picked area.
    Promote(String),
    /// Project id → a new task in the picked list.
    Demote(String),
}

/// Theme-picker overlay state. `pre_picker` holds the theme that was active
/// when the picker opened, so cancelling restores it after the live preview.
#[derive(Default)]
pub(crate) struct ThemePickerUi {
    pub visible: bool,
    /// Index into `theme::ALL_THEMES` of the highlighted theme.
    pub index: usize,
    pub pre_picker: Option<&'static Theme>,
}

/// The right-hand info pane: the detail rows for the current selection plus
/// the embedded notes editor and its scroll offset.
#[derive(Default)]
pub(crate) struct InfoPaneUi {
    pub items: Vec<InfoItem>,
    pub state: ListState,
    pub notes_state: EditorState,
    /// What the notes editor is open for, and the text it was opened with.
    pub editing: Option<NotesEdit>,
    pub notes_handler: EditorEventHandler,
    /// Scroll offset of the rendered notes block, in rows.
    pub notes_scroll: u16,
    /// Largest scroll the last draw allowed (`None` before the first draw):
    /// past it, moving down leaves the notes for the rows below.
    pub notes_max_scroll: Option<u16>,
}

impl InfoPaneUi {
    /// The text in the notes editor.
    pub(crate) fn notes_text(&self) -> String {
        self.notes_state.lines.flatten(&Some('\n')).iter().collect()
    }
}

/// Screen rectangles captured during the last draw, kept for mouse hit
/// detection. Everything here is written by the renderer and read by the
/// mouse handlers — never the other way round.
#[derive(Default)]
pub(crate) struct PaneRects {
    pub sidebar: Rect,
    pub tasks: Rect,
    pub info: Rect,
    /// Height of the area/project header drawn above the task list.
    pub tasks_header_height: u16,
    pub inline_tag_picker: Rect,
    pub review_button: Rect,
    /// The info pane's attachment block (header, one row per attachment,
    /// *Attach file…*), as last drawn.
    pub info_attachments: RowHit,
    /// The project whose pane drew `info_attachments`; `None` for a task.
    pub info_attachments_project: Option<String>,
    /// The attach picker's entry list (rows = indices into its matches).
    pub attach_list: RowHit,
}

/// One drawn row per line of a list, top row = line `first`. Lets a click be
/// mapped back to the line under it without re-running the layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RowHit {
    pub area: Rect,
    pub first: usize,
}

impl RowHit {
    /// The line drawn at `(col, row)`, if the point is inside `area`.
    pub(crate) fn line_at(&self, col: u16, row: u16) -> Option<usize> {
        let a = self.area;
        let inside = col >= a.x && col < a.x + a.width && row >= a.y && row < a.y + a.height;
        inside.then(|| self.first + usize::from(row - a.y))
    }
}

/// The filters layered over whatever list the current view produces:
/// completion status, the flagged/overdue toggles, the free-text filter, and
/// the Logbook's date window. Persisted parts are restored by
/// `config::load_workspace`, so this has no `Default` — build it from the
/// restored workspace state.
pub(crate) struct FilterUi {
    pub status: TaskFilter,
    pub flagged: bool,
    pub overdue: bool,
    pub input: String,
    pub logbook: LogbookDateFilter,
    /// Show logged tasks inline in a project view (Logbook is a separate view).
    pub show_logged_in_project: bool,
    /// GTD status grouping (`v`, persisted): Active / Upcoming / Someday in
    /// the project, area, review and collection views.
    pub status_grouped: bool,
}

/// How long an undo or redo has been waiting for another process to finish
/// sending. That process may be stopped, and then never finishes; the window's
/// other changes are waiting behind the undo. One in this process always ends.
#[derive(Debug, Default)]
pub(crate) struct WaitElsewhere {
    /// The first and the last time it was put off.
    put_off: Option<(Instant, Instant)>,
}

impl WaitElsewhere {
    /// A request of the other process ends by then, whatever the server does.
    pub(crate) const LIMIT: Duration = crate::sync::REQUEST_TIMEOUT.saturating_add(MARGIN);

    /// The limit once the user wants to quit.
    pub(crate) const QUIT_LIMIT: Duration = Duration::from_secs(5);

    #[cfg(test)]
    pub(crate) fn since(ago: Duration) -> Self {
        let now = Instant::now();
        Self {
            put_off: Some((now.checked_sub(ago).unwrap(), now)),
        }
    }

    pub(crate) fn note(&mut self, now: Instant) {
        let first = self.first(now).unwrap_or(now);
        self.put_off = Some((first, now));
    }

    /// Since when it goes on. An earlier wait is over if it wasn't tried
    /// again for a while.
    fn first(&self, now: Instant) -> Option<Instant> {
        self.put_off
            .filter(|(_, last)| now.saturating_duration_since(*last) < MARGIN)
            .map(|(first, _)| first)
    }

    /// Whether it may go on.
    pub(crate) fn is_allowed(&self, now: Instant, quitting: bool) -> bool {
        let limit = if quitting {
            Self::QUIT_LIMIT
        } else {
            Self::LIMIT
        };
        self.first(now)
            .is_none_or(|first| now.saturating_duration_since(first) < limit)
    }
}

/// What a wait may take beyond the request; tries further apart than this
/// don't belong to one wait.
const MARGIN: Duration = Duration::from_secs(15);

/// Undo/redo state: the per-view snapshot stacks plus the retry cooldown and
/// status-line feedback. Whether a push is running is the store's
/// business (`PushGate`), not undo state.
pub(crate) struct UndoUi {
    pub history: crate::undo::UndoHistory,
    /// Short cooldown after a blocked undo/redo so it retries once the
    /// in-flight push clears (reuses the reorder-cooldown pattern).
    pub cooldown_until: Option<std::time::Instant>,
    pub elsewhere: WaitElsewhere,
    /// Transient status-line message ("Undo: …" / "Nothing to undo").
    pub feedback: Option<String>,
}

/// The left navigation column: which top-level view it is showing, the
/// flattened row list that view produced, the cursor into it, and per-area
/// collapse state. `items` is a *derived* cache — rebuild it with
/// `App::rebuild_sidebar` rather than patching it in place.
pub(crate) struct SidebarUi {
    pub view: SidebarView,
    /// Flattened list of all sidebar rows for the current `view`.
    pub items: Vec<SidebarItem>,
    /// Flat index into `items` for navigation.
    pub index: usize,
    /// Collapsed areas hide their projects.
    pub collapsed_areas: HashSet<String>,
    /// The view Trash was entered from (the Trash Back row / `Esc`).
    pub before_trash: Option<crate::app::ViewBeforeTrash>,
    /// The last plan the Today slot held, for the `g p` swap (per device,
    /// persisted in `workspace.json`, never synced).
    pub last_slot_plan: Option<String>,
    /// `[` / `]` history of settled views (in-memory, per session).
    pub history: crate::app::nav::view_history::ViewHistory,
}

/// The middle column's list state: where the cursor is, and which subtask
/// groups are folded away. The rows themselves are derived per-frame by
/// `task_logic`, so nothing here caches them.
#[derive(Default)]
pub(crate) struct TaskListUi {
    pub state: ListState,
    /// Parent task ids whose children are hidden. Enter toggles; in-memory
    /// only (resets on restart).
    pub collapsed_subtask_parents: HashSet<String>,
    /// Logged parents whose read-only subtask manifest is open in the
    /// Logbook (closed by default). Enter toggles; in-memory only.
    pub open_logbook_manifests: HashSet<String>,
}

/// The single-line capture overlay's state.
///
/// The line is the single source of truth: accepting a `#`/`@` suggestion
/// rewrites the text rather than storing a selection beside it, so what the
/// summary shows is always what the line says. `parsed` is recomputed on every
/// keystroke — one short line, a pure function, no I/O.
pub(crate) struct CaptureState {
    pub line: String,
    /// Byte offset of the cursor within `line`.
    pub cursor: usize,
    /// Where a task with no `@` goes: the location the current view implies.
    pub default_location: Option<SidebarItem>,
    /// `@`-addressable destinations, in the order the parser indexes them.
    pub targets: Vec<CaptureTarget>,
    /// What each entry in `targets` resolves to, index-aligned with it.
    pub target_items: Vec<SidebarItem>,
    /// Tag names, in the order the parser indexes them.
    pub tag_names: Vec<String>,
    pub parsed: ParsedCapture,
    /// The open `#`/`@` sub-picker, if the cursor is inside such a token.
    pub picker: Option<CapturePicker>,
    /// Next-sibling binding (`cli-subtasks`): `(focused subtask id, parent
    /// title)` when `n` was pressed on a subtask whose parent can host one.
    pub sibling_of: Option<(String, String)>,
}

/// The sub-picker filtering suggestions for the token under the cursor.
pub(crate) struct CapturePicker {
    pub sigil: ActiveSigil,
    /// The token being completed, so acceptance can replace it wholesale.
    pub span: Span,
    /// Labels that match what has been typed so far.
    pub matches: Vec<String>,
    pub selected: usize,
}

/// Every transient modal/overlay form, in one place.
///
/// Each field pairs with the [`InputMode`](crate::app::InputMode) variant that owns
/// it, and at most one is `Some` at a time — `input_mode` is the authority on
/// which. Grouping them keeps that invariant discoverable instead of spread
/// across ten sibling `Option` fields on `App`.
#[derive(Default)]
pub(crate) struct Modals {
    /// Create/edit task form.
    pub task_form: Option<TaskFormState>,
    /// Hit-test rectangles for the task form's fields, captured while drawing.
    pub task_form_rects: TaskFormRects,
    /// Quick Add modal.
    pub quick_add: Option<QuickAddState>,
    /// Single-line capture overlay (`n`).
    pub capture: Option<CaptureState>,
    /// Create area/project modal.
    pub create_entity: Option<CreateEntityState>,
    /// Area edit form (`InputMode::AreaForm`).
    pub area_form: Option<crate::app::AreaFormState>,
    /// Project edit form (`InputMode::ProjectForm`).
    pub project_form: Option<crate::app::ProjectFormState>,
    /// Tag create / edit form (`InputMode::TagForm`).
    pub tag_form: Option<crate::app::TagFormState>,
    /// Collection create/edit modal (Collections view).
    pub collection_form: Option<CollectionFormState>,
    /// Confirm-delete modal for a Project or Area. Populated when the user
    /// hits Bksp on a Project or Area row in the sidebar; cleared on Esc or
    /// commit.
    pub confirm_delete: Option<ConfirmDeleteState>,
    /// Parent completion choice: the parent being completed while it has
    /// open subtasks. `None` outside `InputMode::CompleteParent`.
    pub complete_parent: Option<String>,
    /// Project completion choice: the project being completed while it has
    /// open tasks. `None` outside `InputMode::CompleteProject`.
    pub complete_project: Option<String>,
    /// Defer prompt of a move into Upcoming. `None` outside
    /// `InputMode::DeferPrompt`.
    pub defer_prompt: Option<crate::app::DeferPromptState>,
    /// `InputMode::PlanPicker`.
    pub plan_picker: Option<crate::app::plans::PlanPickerState>,
    /// `InputMode::PlanCreate`.
    pub plan_create: Option<crate::app::plans::PlanCreateState>,
    /// The `g t` picker of a task's tags (`InputMode::TagJump`).
    pub tag_jump: Option<crate::app::nav::tag_jump::TagJumpState>,
    /// Inline tag picker, opened from within another form.
    pub inline_tag_picker: Option<InlineTagPickerState>,
    pub emoji_picker: Option<EmojiPickerState>,
    /// Mode to restore when the emoji picker closes.
    pub emoji_return_mode: Option<InputMode>,
    /// Active leap-jump (vim-sneak style `;xx`). `None` outside `InputMode::Leap`.
    pub leap: Option<LeapState>,
    /// The plan whose view showed when a form for new tasks was opened: they
    /// join it, whatever fills the slot later. `None`: none was opened.
    pub new_tasks_plan: Option<Option<String>>,
    /// Saved forms whose save isn't done yet.
    pub sent_forms: Vec<SentForm>,
    /// Forms to open again: what they were for is gone.
    pub forms_to_give_back: Vec<SentForm>,
}

#[cfg(test)]
mod tests {
    use ratatui::layout::Rect;

    use super::{Duration, Instant, RowHit, WaitElsewhere};

    #[test]
    fn row_hit_maps_rows_to_lines_inside_its_area_only() {
        let hit = RowHit {
            area: Rect::new(2, 3, 5, 2),
            first: 4,
        };
        assert_eq!(hit.line_at(2, 3), Some(4));
        assert_eq!(hit.line_at(6, 4), Some(5));
        assert_eq!(hit.line_at(7, 3), None);
        assert_eq!(hit.line_at(2, 5), None);
        assert_eq!(hit.line_at(1, 3), None);
        assert_eq!(RowHit::default().line_at(0, 0), None);
    }

    #[test]
    fn a_wait_for_another_process_has_an_end() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let mut wait = WaitElsewhere::default();
        assert!(wait.is_allowed(at(0), true));
        for secs in 0..WaitElsewhere::LIMIT.as_secs() {
            assert!(wait.is_allowed(at(secs), false));
            wait.note(at(secs));
        }
        let end = WaitElsewhere::LIMIT.as_secs();
        assert!(!wait.is_allowed(at(end), false));
        assert!(wait.is_allowed(at(end + 60), false), "another wait");
        wait.note(at(end + 60));
        assert!(wait.is_allowed(at(end + 61), true));
        wait.note(at(end + 64));
        assert!(!wait.is_allowed(at(end + 65), true), "quitting");
        assert!(wait.is_allowed(at(end + 65), false));
    }
}
