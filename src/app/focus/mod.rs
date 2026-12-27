//! Area focus (`cli-area-focus`): App-side state and glue. The pure scope
//! predicate lives in `core::focus`; this module owns the `FocusUi` group,
//! the `z f` toggle, which views the scope applies to, and the display-list
//! post-filter. Persisted in `workspace.json` (per profile, never synced).

use super::{App, DisplayItem, SidebarItem, SidebarView};
use crate::core::focus;
use crate::models::Task;

/// Focus state on `App`. `lifted` is the per-view override (`A`, Show all):
/// it ends at the next navigation.
#[derive(Default)]
pub(crate) struct FocusUi {
    pub area_id: Option<String>,
    pub lifted: bool,
}

/// Where the user is: the sidebar view and its current row. A change of
/// either is a navigation.
pub(crate) type NavKey = (SidebarView, Option<SidebarItem>);

/// Task views the focus narrows: every GTD list, plans, Forecast and
/// Logbook. Inbox, Area, Project, Tag, Collection, Review and Trash views
/// stay unscoped.
const fn is_scoped_item(item: &SidebarItem) -> bool {
    matches!(
        item,
        SidebarItem::Today
            | SidebarItem::Scheduled
            | SidebarItem::Anytime
            | SidebarItem::SomedayMaybe
            | SidebarItem::WaitingFor
            | SidebarItem::Delegated
            | SidebarItem::Plan(_)
            | SidebarItem::ForecastPast
            | SidebarItem::ForecastInterval(_, _)
            | SidebarItem::ForecastExtend
            | SidebarItem::ForecastFuture
            | SidebarItem::ForecastCalendar
            | SidebarItem::LogbookFilter(_, _, _)
            | SidebarItem::Tag(_)
    )
}

/// Section headers that disappear when a scope empties their section.
/// A smaller rank nests outside a larger one.
const fn header_rank(item: &DisplayItem) -> Option<u8> {
    match item {
        DisplayItem::AreaHeader(_)
        | DisplayItem::DateHeader(_)
        | DisplayItem::StatusGroupHeader(_) => Some(0),
        DisplayItem::ProjectHeader(_) => Some(1),
        _ => None,
    }
}

const fn is_row(item: &DisplayItem) -> bool {
    matches!(
        item,
        DisplayItem::Task(_)
            | DisplayItem::TrashedProject(_)
            | DisplayItem::LoggedProject(_)
            | DisplayItem::SomedayProject(_)
            // A date group of repeats only still shows (web).
            | DisplayItem::Ghost(_)
    )
}

/// Drop headers whose section holds no row.
fn prune_empty_headers(items: Vec<DisplayItem>) -> Vec<DisplayItem> {
    let keep: Vec<bool> = (0..items.len())
        .map(|i| {
            let Some(rank) = header_rank(&items[i]) else {
                return true;
            };
            for later in &items[i + 1..] {
                if is_row(later) {
                    return true;
                }
                if header_rank(later).is_some_and(|r| r <= rank) {
                    return false;
                }
            }
            false
        })
        .collect();
    items
        .into_iter()
        .zip(keep)
        .filter_map(|(item, keep)| keep.then_some(item))
        .collect()
}

impl App {
    /// The focus area id, only while that area still exists.
    pub(crate) fn focus_area(&self) -> Option<&str> {
        self.focus
            .area_id
            .as_deref()
            .filter(|id| self.data.areas.iter().any(|a| a.id == *id))
    }

    pub(crate) fn focus_area_name(&self) -> Option<&str> {
        let id = self.focus_area()?;
        self.data
            .areas
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.name.as_str())
    }

    /// The focus area while the *current view* is narrowed by it: focused,
    /// the view is a scoped one and the scope is not lifted.
    pub(crate) fn focus_scope(&self) -> Option<&str> {
        if self.focus.lifted || self.sidebar.view == SidebarView::Trash {
            return None;
        }
        let item = self.get_current_sidebar_item()?;
        if is_scoped_item(item) {
            self.focus_area()
        } else {
            None
        }
    }

    pub(crate) fn task_in_focus_area(&self, task: &Task, area: &str) -> bool {
        focus::task_in_focus(task, &self.data.tasks, &self.data.projects, area)
    }

    /// Narrow a freshly built display list to the focus scope.
    pub(super) fn apply_focus_scope(&self, items: Vec<DisplayItem>) -> Vec<DisplayItem> {
        let Some(area) = self.focus_scope() else {
            return items;
        };
        let before = items.len();
        let kept: Vec<DisplayItem> = items
            .into_iter()
            .filter(|item| match item {
                DisplayItem::Task(t) | DisplayItem::Ghost(t) => self.task_in_focus_area(t, area),
                DisplayItem::LoggedProject(p) | DisplayItem::SomedayProject(p) => {
                    focus::project_in_focus(p, area)
                }
                _ => true,
            })
            .collect();
        if kept.len() == before {
            kept
        } else {
            prune_empty_headers(kept)
        }
    }

    /// The area a new task takes by default (`Focus` spec: New Tasks Take
    /// The Focus Area): only from a view the focus narrows.
    pub(crate) fn focus_creation_area(&self) -> Option<String> {
        self.focus_scope().map(ToString::to_string)
    }

    /// `z f`: focus the area under the sidebar cursor, or clear focus.
    pub(crate) fn toggle_focus(&mut self) {
        if self.focus.area_id.is_some() {
            self.focus.area_id = None;
        } else if self.selected_column == 0
            && self.sidebar.view == SidebarView::Lists
            && let Some(SidebarItem::Area(id)) = self.get_current_sidebar_item().cloned()
        {
            self.focus.area_id = Some(id);
        } else {
            return;
        }
        self.focus.lifted = false;
        self.rebuild_sidebar();
        self.select_area_or_first();
        self.save_workspace();
    }

    /// After focus changes the cursor index may point anywhere: park it on
    /// the focus heading, or the first selectable row.
    fn select_area_or_first(&mut self) {
        let target = self.focus.area_id.as_ref().and_then(|id| {
            self.sidebar
                .items
                .iter()
                .position(|i| matches!(i, SidebarItem::Area(a) if a == id))
        });
        if let Some(index) = target {
            self.sidebar.index = index;
            self.update_info_items();
        }
    }

    /// `A` (Show all): lift the scope on the current view until navigation.
    pub(crate) fn lift_focus_scope(&mut self) {
        if self.focus.area_id.is_some() {
            self.focus.lifted = true;
        }
    }

    pub(crate) fn nav_key(&self) -> NavKey {
        (
            self.sidebar.view.clone(),
            self.get_current_sidebar_item().cloned(),
        )
    }

    /// End the override when the user has moved somewhere else.
    pub(crate) fn note_navigation(&mut self, before: &NavKey) {
        if self.focus.lifted && self.nav_key() != *before {
            self.focus.lifted = false;
        }
    }

    /// Clear focus when its area is gone (deleted elsewhere, or after a
    /// sync). Returns whether it changed.
    pub(crate) fn drop_stale_focus(&mut self) -> bool {
        if self.focus.area_id.is_some() && self.focus_area().is_none() {
            self.focus.area_id = None;
            self.focus.lifted = false;
            self.save_workspace();
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests;
