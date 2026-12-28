//! The vocabulary of what the panes show: sidebar views and rows, the
//! display rows of the task list, info-pane rows, search results, and the
//! forecast / logbook / review / filter selectors.

use crate::core::gtd::GtdBox;
pub(crate) use crate::core::view_prefs::{LogbookDateFilter, SidebarView, TaskFilter};
use crate::models::{Area, Project, Tag, Task};
use crate::query::trash_bands::TrashBand;

impl SidebarView {
    /// Nerd Font MDI icon (first) and human-readable name for the status row above the bottom border.
    pub(crate) const fn icon_and_title(&self) -> (&'static str, &'static str) {
        match self {
            Self::Lists => ("\u{F0279}", "Lists"),
            Self::Tags => ("\u{F04F9}", "Tags"),
            Self::Review => ("\u{F0176}", "Review"),
            Self::Forecast => ("\u{F00F0}", "Forecast"),
            Self::Collections => ("\u{F0232}", "Collections"),
            Self::Logbook => ("\u{F00BD}", "Logbook"),
            Self::Trash => ("\u{F01B4}", "Trash"),
        }
    }
}

/// Bottom border view shortcuts: `(number_key, nerd_font_icon)` in left-to-right order.
pub(crate) const SIDEBAR_VIEW_BOTTOM_BAR: &[(&str, &str)] = &[
    ("1", "\u{F0279}"),
    ("2", "\u{F04F9}"),
    ("3", "\u{F0176}"),
    ("4", "\u{F00F0}"),
    ("5", "\u{F0232}"),
    ("6", "\u{F00BD}"),
    ("7", "\u{F01B4}"),
];

/// Time interval presets for the Forecast sidebar.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum ForecastInterval {
    Next14Days,
    Next30Days,
    ThisWeek,
    NextWeek,
    ThisMonth,
    NextMonth,
    ToEndOfYear,
}

/// Which special Forecast mode is active (Past overdue or Future beyond range).
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum ForecastMode {
    Interval, // Normal interval view
    Past,     // All overdue tasks
    Future,   // All tasks beyond current interval
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum ReviewCategory {
    NeverReviewed,
    Overdue,
    DueSoon,
    ThisWeek,
    Upcoming,
}

impl TaskFilter {
    /// Returns (icon, label) for display in the Tasks pane title.
    pub(in crate::app) const fn filter_label(&self) -> (&str, &str) {
        match self {
            Self::All => ("\u{F0134}", "All Tasks"),
            Self::Available => ("\u{F0134}", "Actionable"),
            Self::Remaining => ("\u{F0AB8}", "Remaining"),
            Self::OtherPeople => ("\u{F0849}", "Other People"),
            Self::Completed => ("\u{F012C}", "Completed"),
        }
    }
}

/// Search result item for the search popup
#[derive(Clone)]
pub(crate) enum SearchResult {
    View(SidebarItem),
    Task(Box<Task>),
    Project(Box<Project>),
    Area(Box<Area>),
    Tag(Box<Tag>),
    /// Trashed rows: marked `Trashed`, always ranked below every live result.
    TrashedTask(Box<Task>),
    TrashedProject(Box<Project>),
}

/// Items that appear in the left sidebar panel.
///
/// GTD list items (Inbox, Today, etc.) are static entries. Area and Project items
/// reference entities by ID. Divider/Spacer/ReviewHeader are non-selectable layout items.
#[derive(Debug, PartialEq, Eq, Clone)]
pub(crate) enum SidebarItem {
    // GTD boxes (matching web UI order)
    Inbox,
    Today,
    Scheduled,
    Anytime,
    SomedayMaybe,
    WaitingFor,
    Delegated,
    /// The active plan in the Today slot (`cli-plans`); plan id.
    Plan(String),

    Divider,                                         // Faint horizontal rule
    Spacer,                                          // Empty line for visual spacing
    Area(String),                                    // Area ID (UUID)
    Project(String),                                 // Project ID (UUID)
    Tag(String),                                     // Tag ID (UUID)
    Collection(String),                              // Collection ID (UUID)
    ReviewHeader(ReviewCategory),                    // Category header in review view
    ReviewProject(String),                           // Project ID in review view
    LogbookFilter(LogbookDateFilter, String, usize), // (filter, label, count)
    /// Trash view: `‹ <view>` — back to the view Trash was entered from.
    TrashBack,
    /// Trash view: rows trashed within a time band (`All` = every row).
    TrashBand(TrashBand),
    /// Trash view: one gesture's rows — `(batch_id, label, count)`.
    TrashBatch(String, String, usize),
    ForecastPast,
    ForecastCalendar, // Static calendar widget (non-selectable)
    ForecastInterval(ForecastInterval, String), // (interval, label)
    ForecastExtend,
    ForecastFuture,
}

impl SidebarItem {
    /// Returns true if this item is non-selectable (divider, spacer, or review header).
    pub(crate) const fn is_non_selectable(&self) -> bool {
        matches!(
            self,
            Self::Divider | Self::Spacer | Self::ReviewHeader(_) | Self::ForecastCalendar
        )
    }

    /// The same row, if with another label or count; the Today slot is one
    /// row, whichever plan fills it.
    pub(crate) fn is_same_row(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::LogbookFilter(a, ..), Self::LogbookFilter(b, ..)) => a == b,
            (Self::TrashBatch(a, ..), Self::TrashBatch(b, ..)) => a == b,
            (Self::ForecastInterval(a, _), Self::ForecastInterval(b, _)) => a == b,
            (Self::Today | Self::Plan(_), Self::Today | Self::Plan(_)) => true,
            _ => self == other,
        }
    }

    pub(crate) const fn gtd_box(&self) -> Option<GtdBox> {
        match self {
            Self::Inbox => Some(GtdBox::Inbox),
            Self::Today => Some(GtdBox::Today),
            Self::Scheduled => Some(GtdBox::Scheduled),
            Self::Anytime => Some(GtdBox::Anytime),
            Self::SomedayMaybe => Some(GtdBox::SomedayMaybe),
            Self::WaitingFor => Some(GtdBox::WaitingFor),
            Self::Delegated => Some(GtdBox::Delegated),
            _ => None,
        }
    }
}

/// Items in the task list (centre pane) — includes headers, tasks, and spacers.
#[derive(Clone, Debug)]
pub(crate) enum DisplayItem {
    AreaHeader(String),    // Area name (uppercase, bold)
    ProjectHeader(String), // Project name (underlined with line extending right)
    DateHeader(String),    // Date group header (Upcoming view)
    Hint(String),          // Faded informational line (non-selectable)
    /// Status group header in a grouped list (Upcoming / Someday only;
    /// non-selectable). `cli-gtd-status-grouping`.
    StatusGroupHeader(crate::core::status_groups::StatusGroupId),
    Task(Box<Task>),
    /// A trashed project listed as a selectable row (Trash view only).
    TrashedProject(Box<Project>),
    /// A logged project listed as a selectable row (Logbook view only).
    LoggedProject(Box<Project>),
    /// A Someday project listed as a selectable row (Someday view's Projects
    /// group only). Enter opens the project's own view.
    SomedayProject(Box<Project>),
    /// A projected repeat (`cli-forecast-ghosts`, Forecast only): the open
    /// occurrence a series would create, faded and display-only. Never
    /// selectable, never acted on, never counted; not a stored task.
    Ghost(Box<Task>),
    Spacer,
}

/// Items in the info pane (right pane) — notes or attachments for the selected task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum InfoItem {
    Notes,
    Attachment(usize), // Index in the parent's attachments
    /// The *Attach file…* row under the attachments.
    AttachFile,
}

#[cfg(test)]
mod tests {
    use super::TaskFilter;

    #[test]
    fn the_available_filter_reads_actionable() {
        // IR-17: web renamed the label (fe 1.12.1); the id stays `available`.
        assert_eq!(TaskFilter::Available.filter_label().1, "Actionable");
    }
}
