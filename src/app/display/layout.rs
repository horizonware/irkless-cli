//! Column widths for the three-pane layout.
//!
//! Widths are persisted as integer percentages and nudged by the `<` / `>`
//! resize keys. Only the two side columns are addressable — the middle (tasks)
//! column is the residual and absorbs whatever the sides release — and no
//! resize may drive a column below its configured minimum.

use crate::app::App;
use crate::core::view_prefs;

/// Identifier for one of the two resizable side columns. The middle (tasks)
/// column is intentionally not resizable — it absorbs whatever the side
/// columns release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PaneSide {
    Sidebar,
    Info,
}

/// Persisted column widths for the three-pane layout (sidebar | tasks | info).
///
/// Widths are stored as integer percentages of the terminal width; the tasks
/// column takes whatever is left (`100 - sidebar_pct - info_pct`). The
/// resize keybindings (`<` / `>`) act on the focused side column and never
/// drive any column below the configured minimums.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ColumnLayout {
    pub sidebar_pct: u8,
    pub info_pct: u8,
}

impl ColumnLayout {
    pub(crate) const DEFAULT_SIDEBAR_PCT: u8 = view_prefs::DEFAULT_SIDEBAR_PCT;
    pub(crate) const DEFAULT_INFO_PCT: u8 = view_prefs::DEFAULT_INFO_PCT;
    pub(crate) const MIN_SIDE_PCT: u8 = 10;
    pub(crate) const MAX_SIDE_PCT: u8 = 50;
    pub(crate) const MIN_TASKS_PCT: u8 = 20;
    pub(crate) const RESIZE_STEP: u8 = 2;

    pub(crate) const fn tasks_pct(&self) -> u8 {
        100u8
            .saturating_sub(self.sidebar_pct)
            .saturating_sub(self.info_pct)
    }

    /// Clamp on load so a hand-edited or out-of-range workspace.json can't
    /// produce a degenerate layout. Both sides are pulled into
    /// `[MIN_SIDE_PCT, MAX_SIDE_PCT]`; if the result would leave the tasks
    /// column below `MIN_TASKS_PCT`, side widths are scaled down to fit.
    pub(crate) fn sanitize(&mut self) {
        self.sidebar_pct = self
            .sidebar_pct
            .clamp(Self::MIN_SIDE_PCT, Self::MAX_SIDE_PCT);
        self.info_pct = self.info_pct.clamp(Self::MIN_SIDE_PCT, Self::MAX_SIDE_PCT);
        let max_sides = 100u8.saturating_sub(Self::MIN_TASKS_PCT);
        let sum = self.sidebar_pct.saturating_add(self.info_pct);
        if sum > max_sides {
            // Proportionally trim both sides down until tasks meets its floor.
            let overflow = sum - max_sides;
            let take_left = overflow / 2;
            let take_right = overflow - take_left;
            self.sidebar_pct = self
                .sidebar_pct
                .saturating_sub(take_left)
                .max(Self::MIN_SIDE_PCT);
            self.info_pct = self
                .info_pct
                .saturating_sub(take_right)
                .max(Self::MIN_SIDE_PCT);
        }
    }

    fn pct_for(&self, side: PaneSide) -> u8 {
        match side {
            PaneSide::Sidebar => self.sidebar_pct,
            PaneSide::Info => self.info_pct,
        }
    }

    fn set_pct(&mut self, side: PaneSide, value: u8) {
        match side {
            PaneSide::Sidebar => self.sidebar_pct = value,
            PaneSide::Info => self.info_pct = value,
        }
    }

    /// Grow the given side by `RESIZE_STEP`, stealing space from the tasks
    /// column. Returns `true` if the layout actually changed.
    pub(crate) fn grow(&mut self, side: PaneSide) -> bool {
        let current = self.pct_for(side);
        let proposed = current.saturating_add(Self::RESIZE_STEP);
        let capped = proposed.min(Self::MAX_SIDE_PCT);
        // Don't let tasks drop below its minimum.
        let other = self.pct_for(other_side(side));
        let max_allowed = 100u8
            .saturating_sub(other)
            .saturating_sub(Self::MIN_TASKS_PCT);
        let new_value = capped.min(max_allowed);
        if new_value == current {
            return false;
        }
        self.set_pct(side, new_value);
        true
    }

    /// Shrink the given side by `RESIZE_STEP`, returning space to the tasks
    /// column. Returns `true` if the layout actually changed.
    pub(crate) fn shrink(&mut self, side: PaneSide) -> bool {
        let current = self.pct_for(side);
        let new_value = current
            .saturating_sub(Self::RESIZE_STEP)
            .max(Self::MIN_SIDE_PCT);
        if new_value == current {
            return false;
        }
        self.set_pct(side, new_value);
        true
    }
}

const fn other_side(side: PaneSide) -> PaneSide {
    match side {
        PaneSide::Sidebar => PaneSide::Info,
        PaneSide::Info => PaneSide::Sidebar,
    }
}

impl Default for ColumnLayout {
    fn default() -> Self {
        Self {
            sidebar_pct: Self::DEFAULT_SIDEBAR_PCT,
            info_pct: Self::DEFAULT_INFO_PCT,
        }
    }
}

impl App {
    /// Which side column the resize keys (`<` / `>`) should act on. Returns
    /// `None` when the tasks column is focused — the middle column is the
    /// residual and is not directly resizable.
    pub(crate) const fn focused_side_for_resize(&self) -> Option<PaneSide> {
        match self.selected_column {
            0 => Some(PaneSide::Sidebar),
            2 => Some(PaneSide::Info),
            _ => None,
        }
    }

    /// Move the focused side pane's inner edge one step leftward. Sidebar
    /// shrinks (its right edge slides left); info grows (its left edge slides
    /// left). Returns `true` if the layout changed.
    pub(crate) fn move_focused_edge_left(&mut self) -> bool {
        match self.focused_side_for_resize() {
            Some(PaneSide::Sidebar) => self.column_layout.shrink(PaneSide::Sidebar),
            Some(PaneSide::Info) => self.column_layout.grow(PaneSide::Info),
            None => false,
        }
    }

    /// Move the focused side pane's inner edge one step rightward. Sidebar
    /// grows; info shrinks. Returns `true` if the layout changed.
    pub(crate) fn move_focused_edge_right(&mut self) -> bool {
        match self.focused_side_for_resize() {
            Some(PaneSide::Sidebar) => self.column_layout.grow(PaneSide::Sidebar),
            Some(PaneSide::Info) => self.column_layout.shrink(PaneSide::Info),
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{ProfileUiState, SyncStatus};
    use crate::core::workspace::WorkspaceData;

    #[test]
    fn column_layout_defaults_sum_under_100() {
        let layout = ColumnLayout::default();
        assert_eq!(layout.sidebar_pct, ColumnLayout::DEFAULT_SIDEBAR_PCT);
        assert_eq!(layout.info_pct, ColumnLayout::DEFAULT_INFO_PCT);
        assert_eq!(
            layout.tasks_pct(),
            100 - layout.sidebar_pct - layout.info_pct
        );
        assert!(layout.tasks_pct() >= ColumnLayout::MIN_TASKS_PCT);
    }

    #[test]
    fn column_layout_grow_and_shrink_steal_from_tasks() {
        let mut layout = ColumnLayout::default();
        let start_tasks = layout.tasks_pct();
        assert!(layout.grow(PaneSide::Sidebar));
        assert_eq!(
            layout.sidebar_pct,
            ColumnLayout::DEFAULT_SIDEBAR_PCT + ColumnLayout::RESIZE_STEP
        );
        assert_eq!(layout.tasks_pct(), start_tasks - ColumnLayout::RESIZE_STEP);

        assert!(layout.shrink(PaneSide::Sidebar));
        assert_eq!(layout.sidebar_pct, ColumnLayout::DEFAULT_SIDEBAR_PCT);
        assert_eq!(layout.tasks_pct(), start_tasks);
    }

    #[test]
    fn column_layout_shrink_clamps_at_min_and_returns_false() {
        let mut layout = ColumnLayout {
            sidebar_pct: ColumnLayout::MIN_SIDE_PCT,
            info_pct: ColumnLayout::DEFAULT_INFO_PCT,
        };
        assert!(!layout.shrink(PaneSide::Sidebar));
        assert_eq!(layout.sidebar_pct, ColumnLayout::MIN_SIDE_PCT);
    }

    #[test]
    fn column_layout_grow_respects_min_tasks_floor() {
        // Start with both sides already large enough that growing further
        // would push tasks below its minimum.
        let mut layout = ColumnLayout {
            sidebar_pct: 40,
            info_pct: 40,
        };
        // tasks = 20 = MIN_TASKS_PCT; any further growth must be refused.
        assert_eq!(layout.tasks_pct(), ColumnLayout::MIN_TASKS_PCT);
        assert!(!layout.grow(PaneSide::Sidebar));
        assert!(!layout.grow(PaneSide::Info));
        assert_eq!(layout.sidebar_pct, 40);
        assert_eq!(layout.info_pct, 40);
    }

    #[test]
    fn column_layout_grow_clamps_at_max_side_pct() {
        let mut layout = ColumnLayout {
            sidebar_pct: ColumnLayout::MAX_SIDE_PCT,
            info_pct: ColumnLayout::MIN_SIDE_PCT,
        };
        assert!(!layout.grow(PaneSide::Sidebar));
        assert_eq!(layout.sidebar_pct, ColumnLayout::MAX_SIDE_PCT);
    }

    #[test]
    fn column_layout_sanitize_pulls_out_of_range_into_bounds() {
        let mut layout = ColumnLayout {
            sidebar_pct: 5, // below MIN
            info_pct: 90,   // above MAX, and forces tasks negative
        };
        layout.sanitize();
        assert!(layout.sidebar_pct >= ColumnLayout::MIN_SIDE_PCT);
        assert!(layout.info_pct <= ColumnLayout::MAX_SIDE_PCT);
        assert!(layout.tasks_pct() >= ColumnLayout::MIN_TASKS_PCT);
    }

    #[test]
    fn column_layout_sanitize_trims_when_sides_crowd_tasks() {
        let mut layout = ColumnLayout {
            sidebar_pct: 45,
            info_pct: 45, // sum=90 leaves tasks=10, below MIN_TASKS_PCT
        };
        layout.sanitize();
        assert!(layout.tasks_pct() >= ColumnLayout::MIN_TASKS_PCT);
    }

    #[test]
    fn move_edge_left_shrinks_sidebar_when_sidebar_focused() {
        let workspace = WorkspaceData {
            areas: Vec::new(),
            projects: Vec::new(),
            tasks: Vec::new(),
            tags: Vec::new(),
            plans: Vec::new(),
        };
        let mut app =
            App::new_with_profile(workspace, None, ProfileUiState::mock(), SyncStatus::Mock);
        app.selected_column = 0;
        let before = app.column_layout.sidebar_pct;
        assert!(app.move_focused_edge_left());
        assert_eq!(
            app.column_layout.sidebar_pct,
            before - ColumnLayout::RESIZE_STEP
        );
    }

    #[test]
    fn move_edge_left_grows_info_when_info_focused() {
        let workspace = WorkspaceData {
            areas: Vec::new(),
            projects: Vec::new(),
            tasks: Vec::new(),
            tags: Vec::new(),
            plans: Vec::new(),
        };
        let mut app =
            App::new_with_profile(workspace, None, ProfileUiState::mock(), SyncStatus::Mock);
        app.selected_column = 2;
        let before = app.column_layout.info_pct;
        assert!(app.move_focused_edge_left());
        assert_eq!(
            app.column_layout.info_pct,
            before + ColumnLayout::RESIZE_STEP
        );
    }

    #[test]
    fn move_edge_right_grows_sidebar_when_sidebar_focused() {
        let workspace = WorkspaceData {
            areas: Vec::new(),
            projects: Vec::new(),
            tasks: Vec::new(),
            tags: Vec::new(),
            plans: Vec::new(),
        };
        let mut app =
            App::new_with_profile(workspace, None, ProfileUiState::mock(), SyncStatus::Mock);
        app.selected_column = 0;
        let before = app.column_layout.sidebar_pct;
        assert!(app.move_focused_edge_right());
        assert_eq!(
            app.column_layout.sidebar_pct,
            before + ColumnLayout::RESIZE_STEP
        );
    }

    #[test]
    fn move_edge_right_shrinks_info_when_info_focused() {
        let workspace = WorkspaceData {
            areas: Vec::new(),
            projects: Vec::new(),
            tasks: Vec::new(),
            tags: Vec::new(),
            plans: Vec::new(),
        };
        let mut app =
            App::new_with_profile(workspace, None, ProfileUiState::mock(), SyncStatus::Mock);
        app.selected_column = 2;
        let before = app.column_layout.info_pct;
        assert!(app.move_focused_edge_right());
        assert_eq!(
            app.column_layout.info_pct,
            before - ColumnLayout::RESIZE_STEP
        );
    }

    #[test]
    fn move_edge_noop_when_tasks_focused() {
        let workspace = WorkspaceData {
            areas: Vec::new(),
            projects: Vec::new(),
            tasks: Vec::new(),
            tags: Vec::new(),
            plans: Vec::new(),
        };
        let mut app =
            App::new_with_profile(workspace, None, ProfileUiState::mock(), SyncStatus::Mock);
        app.selected_column = 1;
        let before = app.column_layout;
        assert!(!app.move_focused_edge_left());
        assert!(!app.move_focused_edge_right());
        assert_eq!(app.column_layout.sidebar_pct, before.sidebar_pct);
        assert_eq!(app.column_layout.info_pct, before.info_pct);
    }
}
