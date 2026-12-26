//! The persisted view vocabulary: which sidebar view, Logbook and task
//! filters, where Trash was entered from, and the default column widths.
//!
//! Lives below both `config` (which saves it in `workspace.json`) and `app`
//! (which renders it), so neither depends on the other for these types.
//! Presentation (`icon_and_title`, `title`, `filter_label`) stays in `app` as
//! inherent impls.

use serde::{Deserialize, Serialize};

/// Default sidebar column width, % of the terminal.
pub(crate) const DEFAULT_SIDEBAR_PCT: u8 = 20;
/// Default info column width, % of the terminal.
pub(crate) const DEFAULT_INFO_PCT: u8 = 25;

/// Which sidebar navigation mode is active (bottom bar: number + glyph per view).
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SidebarView {
    Lists,       // GTD lists + Areas/Projects
    Tags,        // All tags hierarchical list
    Review,      // Project review mode
    Forecast,    // Date-based task forecast
    Collections, // Saved smart collections (read-only)
    Logbook,     // Completed tasks archive
    Trash,       // Soft-deleted tasks and projects awaiting purge
}

/// Date filter for the Logbook sidebar.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LogbookDateFilter {
    ThisWeek,
    ThisMonth,
    LastMonth,
    YearSoFar,
    LastYear,
    Older,
    All,
}

/// How a task row shows its due date (web `dueDateDisplay`, per device).
/// `Relative`: the weekday for the next six days, else the condensed day.
/// `Absolute`: always the condensed day.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DueDateDisplay {
    #[default]
    Relative,
    Absolute,
}

/// Task status filter (cross-cutting, applies on top of sidebar view)
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TaskFilter {
    All,
    Available,
    Remaining,
    OtherPeople,
    Completed,
}

/// The view Trash was entered from, and its selected sidebar row as a
/// serialisable key (see `app::trash_nav::sidebar_item_key`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ViewBeforeTrash {
    pub view: SidebarView,
    #[serde(default)]
    pub item: Option<String>,
}
