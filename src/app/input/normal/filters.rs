//! Task-status filters (`a` `A` `P` `r` `o` `c`), the boolean filter
//! toggles (`F` `O`), the faded-history toggles (`S` `X`), the area folds
//! (`z a`, `z A`), the fold-all for subtask groups (`z S`) and Forecast's
//! repeats toggle (`z r`).

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::{App, DisplayItem, SidebarItem, SidebarView, TaskFilter};
use crate::core::subtasks::{is_subtask, subtasks_of};

impl App {
    /// Filter keys: `a` `A` `P` `r` `o` `c`, the `F`/`O` toggles and `S`/`X`.
    ///
    /// Returns `true` when the key was consumed.
    pub(super) fn handle_filter_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            // GTD status grouping: one remembered switch, offered in the
            // project, area, review and collection views and inert elsewhere.
            KeyCode::Char('v') => {
                if self.is_status_grouping_view() {
                    let focused = self.focused_task_id();
                    self.filters.status_grouped = !self.filters.status_grouped;
                    self.save_workspace();
                    self.select_task_row(focused.as_deref());
                }
            }
            // Task status filters
            KeyCode::Char('a') => {
                if self.chord.z {
                    self.chord.z = false;
                    // za: toggle area fold
                    if let Some(SidebarItem::Area(area_id)) =
                        self.sidebar.items.get(self.sidebar.index).cloned()
                    {
                        if self.sidebar.collapsed_areas.contains(&area_id) {
                            self.sidebar.collapsed_areas.remove(&area_id);
                        } else {
                            self.sidebar.collapsed_areas.insert(area_id);
                        }
                        self.rebuild_sidebar();
                        self.save_workspace();
                    }
                } else {
                    self.set_task_filter(TaskFilter::Available);
                }
            }
            // `z A`: fold every area, or open them all when none is open
            // (web / Mac Option-click on an area chevron, fe 2ea8c9e5).
            KeyCode::Char('A') if self.chord.z => {
                self.chord.z = false;
                self.toggle_all_area_folds();
            }
            KeyCode::Char('A') => {
                if self.chord.c {
                    self.chord.c = false;
                    self.open_create_area_modal();
                } else {
                    self.set_task_filter(TaskFilter::All);
                    // Show all also lifts the area-focus scope on this view.
                    self.lift_focus_scope();
                }
            }
            // `z f`: focus the area under the cursor / clear focus.
            KeyCode::Char('f') if self.chord.z => {
                self.chord.z = false;
                self.toggle_focus();
            }
            // Bare `P` is the plan slot key (`input/plans.rs`).
            KeyCode::Char('P') if self.chord.c => {
                self.chord.c = false;
                self.open_create_project_modal();
            }
            // `z r`: show / hide the projected repeats (`cli-forecast-ghosts`).
            // Forecast only; consumed and inert elsewhere.
            KeyCode::Char('r') if self.chord.z => {
                self.chord.z = false;
                if self.sidebar.view == SidebarView::Forecast {
                    let focused = self.focused_task_id();
                    self.forecast.show_repeats = !self.forecast.show_repeats;
                    self.save_workspace();
                    self.select_task_row(focused.as_deref());
                }
            }
            KeyCode::Char('r') => {
                self.set_task_filter(TaskFilter::Remaining);
            }
            KeyCode::Char('o') => {
                self.set_task_filter(TaskFilter::OtherPeople);
            }
            KeyCode::Char('c') => {
                self.set_task_filter(TaskFilter::Completed);
            }
            // Compound boolean filters (toggles)
            KeyCode::Char('F') => {
                self.filters.flagged = !self.filters.flagged;
                self.reset_task_selection();
            }
            KeyCode::Char('O') => {
                self.filters.overdue = !self.filters.overdue;
                self.reset_task_selection();
            }
            // `z S`: fold every subtask group in the view / open them all
            // (web toolbar Collapse / Expand all subtasks).
            KeyCode::Char('S') if self.chord.z => {
                self.chord.z = false;
                self.toggle_all_subtask_folds();
            }
            KeyCode::Char('S') => {
                // Shift-S: Toggle the faded history section of the current view
                // — logged tasks in a project, "Left Inbox" in the Inbox.
                if self.is_inbox_view() {
                    self.inbox_watch.show = !self.inbox_watch.show;
                } else if self.sidebar.view == SidebarView::Lists
                    && let Some(SidebarItem::Project(_)) =
                        self.sidebar.items.get(self.sidebar.index)
                {
                    self.filters.show_logged_in_project = !self.filters.show_logged_in_project;
                }
            }
            KeyCode::Char('X') => {
                // Shift-X: Forget the "Left Inbox" list. Tracking continues, so
                // the next task to leave the Inbox starts a fresh list.
                if self.is_inbox_view() {
                    self.inbox_watch.clear();
                }
            }
            _ => return false,
        }
        true
    }

    /// The area acted on decides (web IR-34): on a folded area every area
    /// opens; on an open area, or a project inside one, every area folds.
    /// Off any area (a GTD list, say) the old rule stands: any listed area
    /// open → fold them all, else open them all. The cursor stays on its
    /// row, or moves to the area a now-hidden project sat in.
    fn toggle_all_area_folds(&mut self) {
        if self.sidebar.view != SidebarView::Lists {
            return;
        }
        let areas: Vec<String> = self
            .sidebar
            .items
            .iter()
            .filter_map(|item| match item {
                SidebarItem::Area(id) => Some(id.clone()),
                _ => None,
            })
            .collect();
        let focused = self.sidebar.items.get(self.sidebar.index).cloned();
        let acted_on = match &focused {
            Some(SidebarItem::Area(id)) => Some(id.clone()),
            Some(SidebarItem::Project(id)) => self
                .data
                .projects
                .iter()
                .find(|p| p.id == *id)
                .and_then(|p| p.area_id.clone())
                .filter(|area| areas.contains(area)),
            _ => None,
        };
        let fold = acted_on.map_or_else(
            || {
                areas
                    .iter()
                    .any(|id| !self.sidebar.collapsed_areas.contains(id))
            },
            |id| !self.sidebar.collapsed_areas.contains(&id),
        );
        for id in areas {
            if fold {
                self.sidebar.collapsed_areas.insert(id);
            } else {
                self.sidebar.collapsed_areas.remove(&id);
            }
        }
        self.rebuild_sidebar();
        let landing = focused.and_then(|item| {
            if self.sidebar.items.contains(&item) {
                return Some(item);
            }
            let SidebarItem::Project(id) = &item else {
                return None;
            };
            let area = self.data.projects.iter().find(|p| p.id == *id)?;
            Some(SidebarItem::Area(area.area_id.clone()?))
        });
        if let Some(index) =
            landing.and_then(|item| self.sidebar.items.iter().position(|i| *i == item))
        {
            self.sidebar.index = index;
        }
        self.save_workspace();
    }
}

impl App {
    /// `z S`: fold every subtask group the view lists, or open them all. As
    /// with `z A`, the group acted on decides — a folded parent under the
    /// cursor opens every group; an open one (or one of its subtasks) folds
    /// every group. Elsewhere any open group → fold them all, else open
    /// them all. The cursor stays on its task, or moves to the parent of a
    /// subtask that folded away. The Logbook's read-only manifests are
    /// untouched.
    fn toggle_all_subtask_folds(&mut self) {
        if self.sidebar.view == SidebarView::Logbook {
            return;
        }
        let items = self.get_grouped_tasks();
        let selected = self
            .task_list
            .state
            .selected()
            .and_then(|i| match items.get(i) {
                Some(DisplayItem::Task(t)) => Some((t.id.clone(), t.parent_id.clone())),
                _ => None,
            });
        let parents: Vec<String> = items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Task(t)
                    if !is_subtask(t) && !subtasks_of(&self.data.tasks, &t.id).is_empty() =>
                {
                    Some(t.id.clone())
                }
                _ => None,
            })
            .collect();
        if parents.is_empty() {
            return;
        }
        let folds = &self.task_list.collapsed_subtask_parents;
        let acted_on = selected.as_ref().and_then(|(id, parent)| {
            if parents.contains(id) {
                Some(id.clone())
            } else {
                parent.clone().filter(|p| parents.contains(p))
            }
        });
        let fold = acted_on.map_or_else(
            || parents.iter().any(|id| !folds.contains(id)),
            |id| !folds.contains(&id),
        );
        for id in parents {
            if fold {
                self.task_list.collapsed_subtask_parents.insert(id);
            } else {
                self.task_list.collapsed_subtask_parents.remove(&id);
            }
        }
        let landing = selected.map(|(id, parent)| match parent {
            Some(parent) if fold => parent,
            _ => id,
        });
        self.select_task_row(landing.as_deref());
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, SidebarItem};
    use crate::models::{Area, Project};

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn app() -> App {
        let area = |id: &str| -> Area {
            serde_json::from_value(serde_json::json!({"id": id, "name": id})).unwrap()
        };
        let project: Project = serde_json::from_value(
            serde_json::json!({"id": "p-work", "name": "Launch", "areaId": "work"}),
        )
        .unwrap();
        let mut app = App::new(
            vec![area("work"), area("home")],
            vec![project],
            vec![],
            vec![],
            None,
        );
        app.rebuild_sidebar();
        app
    }

    fn select(app: &mut App, item: &SidebarItem) {
        app.sidebar.index = app.sidebar.items.iter().position(|i| i == item).unwrap();
    }

    fn fold_all(app: &mut App) {
        app.handle_normal_key(key('z'));
        app.handle_normal_key(key('A'));
    }

    #[test]
    fn z_cap_a_folds_every_area_then_opens_them_all() {
        let mut app = app();
        assert!(app.sidebar.collapsed_areas.is_empty());

        fold_all(&mut app);
        assert!(app.sidebar.collapsed_areas.contains("work"));
        assert!(app.sidebar.collapsed_areas.contains("home"));
        assert!(!app.chord.z, "chord consumed");
        assert!(
            !app.sidebar
                .items
                .contains(&SidebarItem::Project("p-work".into()))
        );

        fold_all(&mut app);
        assert!(app.sidebar.collapsed_areas.is_empty());
        assert!(
            app.sidebar
                .items
                .contains(&SidebarItem::Project("p-work".into()))
        );
    }

    #[test]
    fn off_an_area_any_open_area_means_fold_them_all() {
        let mut app = app();
        app.sidebar.collapsed_areas.insert("work".into());
        app.rebuild_sidebar();

        fold_all(&mut app);

        assert!(app.sidebar.collapsed_areas.contains("work"));
        assert!(app.sidebar.collapsed_areas.contains("home"));
    }

    #[test]
    fn a_folded_area_under_the_cursor_opens_them_all() {
        // IR-34: the area acted on decides, not "any open".
        let mut app = app();
        app.sidebar.collapsed_areas.insert("work".into());
        app.rebuild_sidebar();
        select(&mut app, &SidebarItem::Area("work".into()));

        fold_all(&mut app);

        assert!(app.sidebar.collapsed_areas.is_empty());
    }

    #[test]
    fn an_open_area_under_the_cursor_folds_them_all() {
        let mut app = app();
        app.sidebar.collapsed_areas.insert("home".into());
        app.rebuild_sidebar();
        select(&mut app, &SidebarItem::Area("work".into()));

        fold_all(&mut app);

        assert!(app.sidebar.collapsed_areas.contains("work"));
        assert!(app.sidebar.collapsed_areas.contains("home"));
    }

    #[test]
    fn a_hidden_project_hands_the_cursor_to_its_area() {
        let mut app = app();
        select(&mut app, &SidebarItem::Project("p-work".into()));

        fold_all(&mut app);

        assert_eq!(
            app.sidebar.items.get(app.sidebar.index),
            Some(&SidebarItem::Area("work".into()))
        );
    }

    // ── `z S`: fold every subtask group ─────────────────────────────

    fn app_with_subtasks() -> App {
        let task = |id: &str, parent: Option<&str>, order: &str| -> crate::models::Task {
            serde_json::from_value(serde_json::json!({
                "id": id, "title": id, "isInInbox": parent.is_none(),
                "parentId": parent, "order": order
            }))
            .unwrap()
        };
        let mut app = App::new(
            vec![],
            vec![],
            vec![
                task("p1", None, "0|a"),
                task("p1-a", Some("p1"), "0|b"),
                task("p2", None, "0|c"),
                task("p2-a", Some("p2"), "0|d"),
                task("loose", None, "0|e"),
            ],
            vec![],
            None,
        );
        app.rebuild_sidebar();
        select(&mut app, &SidebarItem::Inbox);
        app.selected_column = 1;
        app
    }

    fn fold_all_subtasks(app: &mut App) {
        app.handle_normal_key(key('z'));
        app.handle_normal_key(key('S'));
    }

    fn listed(app: &App) -> Vec<String> {
        app.get_grouped_tasks()
            .iter()
            .filter_map(|i| match i {
                crate::app::DisplayItem::Task(t) => Some(t.id.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn z_cap_s_folds_every_subtask_group_then_opens_them_all() {
        let mut app = app_with_subtasks();
        app.select_task_row(Some("loose"));
        assert_eq!(listed(&app), ["p1", "p1-a", "p2", "p2-a", "loose"]);

        fold_all_subtasks(&mut app);
        assert_eq!(listed(&app), ["p1", "p2", "loose"]);
        assert!(!app.chord.z, "chord consumed");
        assert_eq!(app.focused_task_id().as_deref(), Some("loose"));

        fold_all_subtasks(&mut app);
        assert_eq!(listed(&app), ["p1", "p1-a", "p2", "p2-a", "loose"]);
    }

    #[test]
    fn the_group_under_the_cursor_decides() {
        let mut app = app_with_subtasks();
        app.task_list.collapsed_subtask_parents.insert("p1".into());
        // A folded parent opens every group, even with another open.
        app.select_task_row(Some("p1"));
        fold_all_subtasks(&mut app);
        assert!(app.task_list.collapsed_subtask_parents.is_empty());

        // A subtask folds every group and hands the cursor to its parent.
        app.select_task_row(Some("p2-a"));
        fold_all_subtasks(&mut app);
        assert_eq!(listed(&app), ["p1", "p2", "loose"]);
        assert_eq!(app.focused_task_id().as_deref(), Some("p2"));
    }

    #[test]
    fn a_cap_s_without_the_chord_keeps_its_own_meaning() {
        let mut app = app_with_subtasks();
        let shown = app.inbox_watch.show;
        app.handle_normal_key(key('S'));
        assert!(app.task_list.collapsed_subtask_parents.is_empty());
        assert_ne!(app.inbox_watch.show, shown, "the Inbox history toggle");
    }

    #[test]
    fn a_cap_a_without_the_chord_is_still_show_all() {
        let mut app = app();
        app.handle_normal_key(key('A'));
        assert!(app.sidebar.collapsed_areas.is_empty());
        assert!(matches!(app.filters.status, crate::app::TaskFilter::All));
    }
}
