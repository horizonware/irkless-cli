//! Entering and leaving the Trash view (spec *Trash Back Control*).
//!
//! Every entry into Trash from another view records that view and its
//! selected sidebar row (`ViewBeforeTrash`, persisted in `workspace.json`).
//! The Trash sidebar then heads with a `‹ <name>` row; Enter on it, `Esc` in
//! the Trash sidebar, or a click returns there. The web has a click-only
//! control — the TUI needs the key.

pub(crate) use crate::core::view_prefs::ViewBeforeTrash;

use crate::app::{App, ForecastMode, SidebarItem, SidebarView, TrashBand, display::glyphs};

impl SidebarView {
    /// The sidebar title of a view ("Lists", "Tags", …).
    pub(crate) const fn title(&self) -> &'static str {
        match self {
            Self::Lists => "Lists",
            Self::Tags => "Tags",
            Self::Review => "Review",
            Self::Collections => "Collections",
            Self::Logbook => "Logbook",
            Self::Forecast => "Forecast",
            Self::Trash => "Trash",
        }
    }
}

/// The GTD boxes, for resolving a `gtd:` key back to its row.
const GTD_ITEMS: [SidebarItem; 7] = [
    SidebarItem::Inbox,
    SidebarItem::Today,
    SidebarItem::Scheduled,
    SidebarItem::Anytime,
    SidebarItem::SomedayMaybe,
    SidebarItem::WaitingFor,
    SidebarItem::Delegated,
];

/// A stable, serialisable key for a selectable sidebar row
/// (`project:<id>`, `gtd:Today`, `logbook:ThisWeek`, …). Layout rows and the
/// Trash rows themselves have none.
pub(crate) fn sidebar_item_key(item: &SidebarItem) -> Option<String> {
    Some(match item {
        SidebarItem::Inbox
        | SidebarItem::Today
        | SidebarItem::Scheduled
        | SidebarItem::Anytime
        | SidebarItem::SomedayMaybe
        | SidebarItem::WaitingFor
        | SidebarItem::Delegated => format!("gtd:{item:?}"),
        // The Today slot keeps one key whichever plan (or Today) fills it.
        SidebarItem::Plan(_) => "gtd:Today".to_string(),
        SidebarItem::Area(id) => format!("area:{id}"),
        SidebarItem::Project(id) => format!("project:{id}"),
        SidebarItem::Tag(id) => format!("tag:{id}"),
        SidebarItem::Collection(id) => format!("collection:{id}"),
        SidebarItem::ReviewProject(id) => format!("review:{id}"),
        SidebarItem::LogbookFilter(filter, ..) => format!("logbook:{filter:?}"),
        SidebarItem::ForecastPast => "forecast:past".to_string(),
        SidebarItem::ForecastInterval(interval, _) => format!("forecast:{interval:?}"),
        SidebarItem::ForecastFuture => "forecast:future".to_string(),
        SidebarItem::Divider
        | SidebarItem::Spacer
        | SidebarItem::ReviewHeader(_)
        | SidebarItem::ForecastCalendar
        | SidebarItem::ForecastExtend
        | SidebarItem::TrashBack
        | SidebarItem::TrashBand(_)
        | SidebarItem::TrashBatch(..) => return None,
    })
}

impl App {
    /// Switch to Trash (key `7`, a search result), recording the view it was
    /// entered from — never overwritten Trash → Trash — and land on **All**.
    pub(crate) fn enter_trash_view(&mut self) {
        if self.sidebar.view != SidebarView::Trash {
            self.sidebar.before_trash = Some(ViewBeforeTrash {
                view: self.sidebar.view.clone(),
                item: self
                    .sidebar
                    .items
                    .get(self.sidebar.index)
                    .and_then(sidebar_item_key),
            });
            self.sidebar.view = SidebarView::Trash;
            self.rebuild_sidebar();
            self.save_workspace();
        }
        self.select_trash_band(TrashBand::All);
    }

    /// Select a band row; the task cursor restarts at the first row.
    pub(crate) fn select_trash_band(&mut self, band: TrashBand) {
        if let Some(i) = self.trash_band_index(band) {
            self.sidebar.index = i;
        }
        self.task_list.state.select(Some(0));
        self.update_info_items();
    }

    /// `‹ <name>` text for the Back row: the recorded row's name when it
    /// still exists, else the recorded view's title. `None` without a record.
    pub(crate) fn trash_back_label(&self) -> Option<String> {
        let back = self.sidebar.before_trash.as_ref()?;
        let item = back
            .item
            .as_deref()
            .and_then(|key| self.sidebar_key_label(key));
        Some(item.unwrap_or_else(|| back.view.title().to_string()))
    }

    fn sidebar_key_label(&self, key: &str) -> Option<String> {
        let (kind, id) = key.split_once(':')?;
        let project = |id: &str| {
            self.data
                .projects
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.name.clone())
        };
        match kind {
            "gtd" => GTD_ITEMS
                .iter()
                .find(|i| sidebar_item_key(i).as_deref() == Some(key))
                .and_then(SidebarItem::gtd_box)
                .map(|b| glyphs::gtd_box_long_label(b).to_string()),
            "project" | "review" => project(id),
            "area" => self
                .data
                .areas
                .iter()
                .find(|a| a.id == id)
                .map(|a| a.name.clone()),
            "tag" => self
                .data
                .tags
                .iter()
                .find(|t| t.id == id)
                .map(|t| t.name.clone()),
            "collection" => self.collection_name(id).map(ToString::to_string),
            _ => None,
        }
    }

    /// Return to the recorded view, selecting the recorded row when it still
    /// exists (else the view's first selectable row). `false` when there is
    /// no record, so the caller keeps its own meaning for the key.
    pub(crate) fn go_back_from_trash(&mut self) -> bool {
        if !self.is_trash_view() {
            return false;
        }
        let Some(back) = self.sidebar.before_trash.clone() else {
            return false;
        };
        self.restore_view(&back, false)
    }

    /// Show `target`'s view with its recorded row selected (Back-from-Trash
    /// and `[` / `]`). A missing row falls back to the view's first
    /// selectable row — or, with `require_row`, leaves everything as it was
    /// and returns `false` (history skips such entries). Trash is re-entered
    /// through [`App::enter_trash_view`], so its Back row stays right.
    pub(crate) fn restore_view(&mut self, target: &ViewBeforeTrash, require_row: bool) -> bool {
        if target.view == SidebarView::Trash {
            self.enter_trash_view();
            return true;
        }
        let (old_view, old_index) = (self.sidebar.view.clone(), self.sidebar.index);
        self.sidebar.view = target.view.clone();
        self.rebuild_sidebar();
        let recorded = target.item.as_deref().and_then(|key| {
            self.sidebar
                .items
                .iter()
                .position(|i| sidebar_item_key(i).as_deref() == Some(key))
        });
        if recorded.is_none() && target.item.is_some() && require_row {
            self.sidebar.view = old_view;
            self.rebuild_sidebar();
            self.sidebar.index = old_index;
            return false;
        }
        let first = self
            .sidebar
            .items
            .iter()
            .position(|i| !i.is_non_selectable());
        self.sidebar.index = recorded.or(first).unwrap_or(0);
        self.sync_sidebar_row_state();
        self.task_list.state.select(Some(0));
        self.update_info_items();
        self.save_workspace();
        true
    }

    /// Carry a selected Logbook / Forecast row into the view state it drives
    /// (the same sync `move_selection` does while navigating).
    fn sync_sidebar_row_state(&mut self) {
        match self.sidebar.items.get(self.sidebar.index).cloned() {
            Some(SidebarItem::LogbookFilter(filter, ..)) => self.filters.logbook = filter,
            Some(SidebarItem::ForecastInterval(interval, _)) => {
                self.forecast.interval = interval;
                self.forecast.extend_weeks = 0;
                self.forecast.mode = ForecastMode::Interval;
                self.forecast.selected_date = None;
            }
            Some(SidebarItem::ForecastPast) => {
                self.forecast.mode = ForecastMode::Past;
                self.forecast.selected_date = None;
            }
            Some(SidebarItem::ForecastFuture) => {
                self.forecast.mode = ForecastMode::Future;
                self.forecast.selected_date = None;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use super::*;
    use crate::models::{Project, Task};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn app() -> App {
        let project = Project {
            id: "p1".to_string(),
            name: "Kitchen".to_string(),
            ..Default::default()
        };
        let trashed = Task {
            id: "t1".to_string(),
            title: "gone".to_string(),
            is_trashed: true,
            trashed_batch_id: Some("b1".to_string()),
            ..Task::default()
        };
        App::new(vec![], vec![project], vec![trashed], vec![], None)
    }

    fn select_project(app: &mut App, id: &str) {
        app.sidebar.index = app
            .sidebar
            .items
            .iter()
            .position(|i| matches!(i, SidebarItem::Project(p) if p == id))
            .expect("project row");
    }

    #[test]
    fn entering_trash_records_the_view_and_lands_on_all() {
        let mut app = app();
        select_project(&mut app, "p1");
        app.handle_key(key(KeyCode::Char('7')));

        assert_eq!(app.sidebar.view, SidebarView::Trash);
        assert_eq!(
            app.sidebar.before_trash,
            Some(ViewBeforeTrash {
                view: SidebarView::Lists,
                item: Some("project:p1".to_string()),
            })
        );
        assert_eq!(app.sidebar.items[0], SidebarItem::TrashBack);
        assert_eq!(app.trash_back_label().as_deref(), Some("Kitchen"));
        assert_eq!(
            app.sidebar.items[app.sidebar.index],
            SidebarItem::TrashBand(TrashBand::All)
        );

        // Trash → Trash never overwrites the record.
        app.handle_key(key(KeyCode::Char('7')));
        assert_eq!(
            app.sidebar.before_trash.as_ref().map(|b| b.view.clone()),
            Some(SidebarView::Lists)
        );
    }

    #[test]
    fn esc_in_the_trash_sidebar_returns_to_the_project() {
        let mut app = app();
        select_project(&mut app, "p1");
        app.handle_key(key(KeyCode::Char('7')));
        app.selected_column = 0;
        app.handle_key(key(KeyCode::Esc));

        assert_eq!(app.sidebar.view, SidebarView::Lists);
        assert_eq!(
            app.sidebar.items[app.sidebar.index],
            SidebarItem::Project("p1".to_string())
        );
    }

    #[test]
    fn enter_on_the_back_row_returns_too() {
        let mut app = app();
        app.handle_key(key(KeyCode::Char('t')));
        app.handle_key(key(KeyCode::Char('7')));
        app.selected_column = 0;
        app.sidebar.index = 0;
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.sidebar.view, SidebarView::Lists);
        assert_eq!(app.sidebar.items[app.sidebar.index], SidebarItem::Today);
    }

    #[test]
    fn without_a_record_there_is_no_back_row_and_esc_stays_put() {
        let mut app = app();
        app.sidebar.view = SidebarView::Trash;
        app.rebuild_sidebar();
        assert!(!app.sidebar.items.contains(&SidebarItem::TrashBack));
        app.selected_column = 0;
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.sidebar.view, SidebarView::Trash);
    }

    #[test]
    fn a_vanished_project_falls_back_to_the_first_row() {
        let mut app = app();
        select_project(&mut app, "p1");
        app.handle_key(key(KeyCode::Char('7')));
        app.data.projects.clear();
        assert_eq!(app.trash_back_label().as_deref(), Some("Lists"));

        assert!(app.go_back_from_trash());
        assert_eq!(app.sidebar.view, SidebarView::Lists);
        assert_eq!(app.sidebar.index, 0);
        assert_eq!(app.sidebar.items[0], SidebarItem::Inbox);
    }

    #[test]
    fn back_restores_a_logbook_filter() {
        let mut app = app();
        app.handle_key(key(KeyCode::Char('6')));
        app.selected_column = 0;
        app.sidebar.index = 0; // This Week
        app.filters.logbook = crate::app::LogbookDateFilter::ThisWeek;
        app.handle_key(key(KeyCode::Char('7')));
        app.filters.logbook = crate::app::LogbookDateFilter::All;
        assert!(app.go_back_from_trash());
        assert_eq!(app.sidebar.view, SidebarView::Logbook);
        assert_eq!(app.filters.logbook, crate::app::LogbookDateFilter::ThisWeek);
    }

    #[test]
    fn the_record_survives_a_workspace_round_trip() {
        let back = ViewBeforeTrash {
            view: SidebarView::Review,
            item: Some("review:p1".to_string()),
        };
        let state = crate::config::WorkspaceState {
            view_before_trash: Some(back.clone()),
            ..Default::default()
        };
        let json = serde_json::to_string(&state).unwrap();
        let loaded: crate::config::WorkspaceState = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.view_before_trash, Some(back));

        // An older workspace.json without the field still loads.
        let old: crate::config::WorkspaceState =
            serde_json::from_str(r#"{"sidebar_view":"trash"}"#).unwrap();
        assert!(old.view_before_trash.is_none());
    }
}
