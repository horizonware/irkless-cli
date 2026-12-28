//! Application state and core data types.
//!
//! `App` is the central state machine. Its fields are grouped rather than flat
//! — one field per concern — so this file stays a map of the app rather than a
//! pile of state. The pieces:
//!
//! - `mod.rs` — the `App` struct, the smaller shared types, and data loading
//! - `lifecycle` — building `App` from a profile's workspace (or bare, in tests)
//! - `state/` — the entity cache (`WorkspaceCache`), grouped UI state
//!   (`SidebarUi`, `Modals`, `FilterUi`, …), modal/prompt state, the mutation
//!   queue (`PendingMutations`) and the view vocabulary
//! - `nav/` — selection, list cursors, search, Leap, sidebar rows, Trash's
//!   Back control, view history
//! - `forms/` — collection/project/tag/task form state, Follow-up, emoji picker
//! - `display/` — glyphs, date and markdown formatting, image previews, text
//!   cursors, `ColumnLayout`
//! - feature modules — `attachments`, `drag`, `focus`, `inbox_watch`, `marks`,
//!   `plans`, `repeat`, `status_group_move`
//! - `input` — keyboard and mouse event handlers
//! - `rendering` — TUI drawing (sidebar, tasks, info pane, modals)
//! - `task_logic` — filtering, grouping, `LexoRank` ordering, drag-and-drop

use ratatui::style::Color;
use std::path::PathBuf;

use crate::core::commands::{DeleteAreaMode, DeleteProjectMode, GtdFlag, TrashEntity};
use crate::models::Collection;
pub(crate) use crate::query::trash_bands::TrashBand;
use crate::theme::Theme;

pub(crate) mod attachments;
pub(crate) mod auto_logbook;
pub(crate) mod forms;
mod state;
pub(crate) use display::image_decode::{DECODE_THREAD, Fitted};
pub(crate) use state::modal_state::*;
pub(crate) use state::ui_groups::*;
mod display;
mod drag;
pub(crate) mod feedback;
pub(crate) mod focus;
mod inbox_watch;
mod input;
mod lifecycle;
mod marks;
pub(crate) mod mutation_outcome;
pub(crate) mod nav;
mod notes_link;
pub(crate) mod plans;
mod rendering;
pub(crate) mod repeat;
mod status_group_move;
mod task_logic;
#[cfg(test)]
mod tests;

pub(crate) use attachments::AttachUi;
pub(crate) use display::layout::ColumnLayout;
pub(crate) use drag::{DragState, ReorderDrop};
pub(crate) use focus::FocusUi;
pub(crate) use forms::area_form::{AreaFormField, AreaFormState};
pub(crate) use forms::collection_form::{
    CollectionFormFocus, CollectionFormState, CollectionSaveData, PickerStage,
};
pub(crate) use forms::project_form::{ProjectFormField, ProjectFormState};
pub(crate) use forms::tag_form::{SWATCHES, TagFormField, TagFormState};
pub(crate) use forms::task_form_state::{CalendarTarget, TaskFormField, TaskFormState};
pub(crate) use inbox_watch::InboxWatchUi;
pub(crate) use input::STOPPED;
pub(crate) use marks::MarkUi;
pub(crate) use nav::keep_place::PlaceGuard;
pub(crate) use nav::trash_nav::ViewBeforeTrash;
pub(crate) use repeat::{RecurrenceWrite, RepeatUi};
pub(crate) use state::data::WorkspaceCache;
pub(crate) use state::pending::{
    PendingCreateEntity, PendingMutation, PendingMutations, PlanWrite, SlotSelect,
};
pub(crate) use state::ui_state::{
    CapturePicker, CaptureState, ConvertPick, FilterUi, InfoPaneUi, Modals, MoveModalUi, PaneRects,
    RowHit, SearchUi, SidebarUi, TaskListUi, ThemePickerUi, UndoUi, WaitElsewhere,
};
pub(crate) use state::view_types::{
    DisplayItem, ForecastInterval, ForecastMode, InfoItem, LogbookDateFilter, ReviewCategory,
    SIDEBAR_VIEW_BOTTOM_BAR, SearchResult, SidebarItem, SidebarView, TaskFilter,
};

/// Global debug flag — controls dev-only info in the UI (e.g. the LexoRank
/// order panel in the Info pane). On in debug builds, off in release.
const DEBUG: bool = cfg!(debug_assertions);

/// Progress circle characters (5 steps: 0%, 25%, 50%, 75%, 100%)
/// Using Unicode geometric shapes that work in most terminals
const PROGRESS_CIRCLES: [char; 5] = [
    '○', // U+25CB - empty (0%)
    '◔', // U+25D4 - quarter (1-25%)
    '◑', // U+25D1 - half (26-50%)
    '◕', // U+25D5 - three-quarter (51-75%)
    '●', // U+25CF - full (76-100%)
];

fn completion_to_circle(completion: f32) -> char {
    // NaN: float comparisons return false → it would fall through to "full".
    // Treat NaN as unknown/empty so a glitchy upstream value doesn't show
    // "100% done"; collapsed into the `<= 0.0` arm via the OR.
    let idx = if completion.is_nan() || completion <= 0.0 {
        0
    } else if completion <= 0.25 {
        1
    } else if completion <= 0.50 {
        2
    } else if completion <= 0.75 {
        3
    } else {
        4
    };
    PROGRESS_CIRCLES[idx]
}

/// Parse a hex color string (e.g., "#3b82f6") to ratatui Color
pub(crate) fn hex_to_color(hex: &str) -> Option<Color> {
    let hex = hex.trim_start_matches('#');
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(Color::Rgb(r, g, b))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AccountMode {
    Online,
    Offline,
    Mock,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SyncStatus {
    Offline,
    Mock,
    // Only the test constructor `App::new` starts here.
    #[cfg(test)]
    Connecting,
    Synced,
    Syncing,
    Failed,
}

/// Central application state.
///
/// Holds all entity data (tasks, projects, areas, tags), UI selection state,
/// mutation queue, and configuration. Mutated by input handlers and restored
/// from the local store on startup.
pub(crate) struct App {
    pub loop_flags: LoopFlags,
    pub selected_column: usize, // 0: Sidebar, 1: Tasks, 2: Info
    pub column_layout: ColumnLayout,

    /// Cached workspace entities — the content every view renders.
    /// See [`WorkspaceCache`].
    pub data: WorkspaceCache,

    /// Left navigation column: view, rows, cursor, collapse state.
    /// See [`SidebarUi`].
    pub sidebar: SidebarUi,
    /// Middle column: cursor position and subtask-collapse state.
    /// See [`TaskListUi`].
    pub task_list: TaskListUi,

    pub input_mode: InputMode,

    pub data_dir: Option<PathBuf>,
    pub saved_ui: SavedUi,
    pub profile: ProfileUiState,
    pub sync: SyncUi,
    pub pending_mutations: PendingMutations,
    pub show_help: bool,

    /// Per-device display preferences. See [`DisplayPrefs`].
    pub display: DisplayPrefs,

    // Theme system
    pub current_theme: &'static Theme,
    /// Theme-picker overlay. See [`ThemePickerUi`].
    pub theme_picker: ThemePickerUi,

    /// Right-hand detail pane and its notes editor. See [`InfoPaneUi`].
    pub info: InfoPaneUi,

    pub image_preview: ImagePreviewUi,

    /// Attach / delete files: project info focus and the path prompt.
    pub attach: AttachUi,
    /// The Repeat editor and its in-flight rule writes (`add-cli-repeat-rules`).
    pub repeat: RepeatUi,

    /// Incremental-search overlay. See [`SearchUi`].
    pub search: SearchUi,

    /// Every transient modal/overlay form. See [`Modals`].
    pub modals: Modals,

    /// Mouse support: pane rectangles captured during the last draw.
    /// See [`PaneRects`].
    pub rects: PaneRects,

    /// Status / flagged / overdue / text / logbook-window filters applied on
    /// top of the current view. See [`FilterUi`].
    pub filters: FilterUi,

    pub chord: ChordState,

    /// Which-key hint panel driven by [`crate::core::keymap`]. See [`WhichKeyUi`].
    pub which_key: WhichKeyUi,

    /// Move-task modal, also used as the confirm-delete destination picker.
    /// See [`MoveModalUi`].
    pub move_modal: MoveModalUi,

    pub click: ClickChord,

    /// J/K reorder + drag-and-drop state. See [`ReorderUi`].
    pub reorder: ReorderUi,

    /// Session record of tasks that have dropped out of the Inbox view.
    pub inbox_watch: InboxWatchUi,

    pub forecast: ForecastUi,

    /// Undo/redo (in-memory, per-view; mirrors the frontend system).
    /// See [`UndoUi`].
    pub undo: UndoUi,
    /// Marked tasks for bulk actions (`x` / `V`).
    pub marks: MarkUi,
    /// Keys that may be meant for an item that just went away.
    pub place_guard: PlaceGuard,
    /// Area focus (`cli-area-focus`).
    pub focus: FocusUi,
}

impl App {
    /// Move all completed (not yet logged) tasks to the logbook.
    pub(crate) fn cleanup_completed_to_logbook(&mut self) {
        let count = self
            .data
            .tasks
            .iter()
            .filter(|t| t.is_completed && !t.is_logged)
            .count()
            + self
                .data
                .projects
                .iter()
                .filter(|p| p.is_completed && !p.is_logged)
                .count();
        if count == 0 {
            return;
        }
        self.enqueue_mutation(PendingMutation::CleanupLogbook);
    }

    /// Uncomplete a task from the logbook — restoring it to its original project.
    pub(crate) fn uncomplete_from_logbook(&mut self, task_id: String) {
        self.enqueue_mutation(PendingMutation::UncompleteLogbook(task_id));
    }

    /// Replace the cached collection definitions (from store/server) and
    /// refresh the sidebar if the Collections view is showing.
    pub(crate) fn set_collections(&mut self, collections: Vec<Collection>) {
        self.data.collections = collections;
        if self.sidebar.view == SidebarView::Collections {
            self.rebuild_sidebar();
        }
    }

    /// Replace the cached plans and the capability gate (`cli-plans` D1).
    /// The Lists sidebar is rebuilt: the Today slot follows the active plan.
    pub(crate) fn set_plans(&mut self, plans: Vec<crate::models::Plan>, enabled: bool) {
        self.data.plans = plans;
        self.data.plans_enabled = enabled;
        self.remember_slot_plan();
        if self.sidebar.view == SidebarView::Lists {
            self.rebuild_sidebar();
        }
    }

    /// Set the plans capability gate at startup (plans came with the workspace).
    pub(crate) fn set_plans_enabled(&mut self, enabled: bool) {
        let plans = std::mem::take(&mut self.data.plans);
        self.set_plans(plans, enabled);
    }

    /// Look up a collection's display name by id.
    pub(crate) fn collection_name(&self, collection_id: &str) -> Option<&str> {
        self.data
            .collections
            .iter()
            .find(|c| c.id == collection_id)
            .map(|c| c.name.as_str())
    }

    pub(crate) fn enqueue_mutation(&mut self, mutation: PendingMutation) {
        self.pending_mutations.enqueue(mutation);
        self.loop_flags.dispatcher_wakeup = true;
    }

    pub(crate) fn requeue_mutation_front(&mut self, mutation: PendingMutation) {
        self.pending_mutations.requeue_front(mutation);
        self.loop_flags.dispatcher_wakeup = true;
    }

    pub(crate) fn take_next_mutation(&mut self) -> Option<PendingMutation> {
        let mutation = self.pending_mutations.take_next();
        self.loop_flags.dispatcher_wakeup = !self.pending_mutations.is_empty();
        mutation
    }

    /// Drop queued reads (quitting: they would only delay the exit).
    pub(crate) fn drop_queued_reads(&mut self) {
        self.pending_mutations.drop_reads();
        self.loop_flags.dispatcher_wakeup = !self.pending_mutations.is_empty();
    }

    /// Drop queued uploads (quitting without waiting for them).
    pub(crate) fn drop_queued_uploads(&mut self) -> Vec<std::path::PathBuf> {
        let files = self.pending_mutations.drop_uploads();
        self.loop_flags.dispatcher_wakeup = !self.pending_mutations.is_empty();
        files
    }

    pub(crate) fn has_pending_mutations(&self) -> bool {
        !self.pending_mutations.is_empty()
    }

    pub(crate) fn has_pending_reorder_drop(&self) -> bool {
        self.pending_mutations.has_reorder_drop()
    }

    /// Coarse view key for the undo/redo per-view stacks. Navigation *within*
    /// a view (moving the selection) keeps the same key; switching GTD list,
    /// project, area, or top-level view changes it.
    pub(crate) fn current_view_key(&self) -> String {
        match self.sidebar.view {
            SidebarView::Tags => "tags".to_string(),
            SidebarView::Review => "review".to_string(),
            SidebarView::Forecast => "forecast".to_string(),
            SidebarView::Collections => match self.sidebar.items.get(self.sidebar.index) {
                Some(SidebarItem::Collection(id)) => format!("collection:{id}"),
                _ => "collections".to_string(),
            },
            SidebarView::Logbook => "logbook".to_string(),
            SidebarView::Trash => "trash".to_string(),
            SidebarView::Lists => match self.sidebar.items.get(self.sidebar.index) {
                Some(SidebarItem::Project(id)) => format!("project:{id}"),
                Some(SidebarItem::Area(id)) => format!("area:{id}"),
                Some(SidebarItem::Inbox) => "list:inbox".to_string(),
                Some(SidebarItem::Today) => "list:today".to_string(),
                Some(SidebarItem::Plan(id)) => format!("plan:{id}"),
                Some(SidebarItem::Scheduled) => "list:scheduled".to_string(),
                Some(SidebarItem::Anytime) => "list:anytime".to_string(),
                Some(SidebarItem::SomedayMaybe) => "list:someday".to_string(),
                Some(SidebarItem::WaitingFor) => "list:waiting".to_string(),
                Some(SidebarItem::Delegated) => "list:delegated".to_string(),
                _ => "lists".to_string(),
            },
        }
    }
}

/// D2 "create in view X": derive the exclusive GTD status for a task placed
/// into a view — used when creating tasks and when a subtask is detached
/// back to top level (D3 re-applies the view context). Project/area/anytime
/// views yield `anytime`; unknown views default to `inbox` (unprocessed
/// capture).
pub(crate) fn status_for_create_location(
    location: Option<&SidebarItem>,
) -> crate::core::gtd::GtdStatus {
    use crate::core::gtd::GtdStatus;
    match location {
        Some(SidebarItem::Today) => GtdStatus::Today,
        Some(SidebarItem::SomedayMaybe) => GtdStatus::Someday,
        Some(SidebarItem::WaitingFor) => GtdStatus::Waiting,
        Some(SidebarItem::Delegated) => GtdStatus::Delegated,
        Some(
            SidebarItem::Anytime
            | SidebarItem::Project(_)
            // Review mode's project rows are still project rows.
            | SidebarItem::ReviewProject(_)
            | SidebarItem::Area(_),
        ) => GtdStatus::Anytime,
        _ => GtdStatus::Inbox,
    }
}

/// Entity-name lookups for the Collections filter-rule summary
/// (`core::collection_summary`), backed by the synced app state.
impl crate::core::collection_summary::NameResolver for App {
    fn area_name(&self, id: &str) -> Option<&str> {
        self.data
            .areas
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.name.as_str())
    }

    fn project_name(&self, id: &str) -> Option<&str> {
        self.data
            .projects
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.name.as_str())
    }

    fn tag_name(&self, id: &str) -> Option<&str> {
        self.data
            .tags
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.name.as_str())
    }
}
