//! Subtask membership (`cli-subtasks`, web `add-web-subtask-status-
//! membership`): which subtasks a view may list on their own, how their
//! parent frames them, and the "away" marker.
//!
//! - A subtask with its **own placement** (a status flag or a defer date,
//!   `gtd::has_own_placement`) is matched by the GTD lists on its own
//!   attributes and nested under a greyed context parent. One without it
//!   inherits its parent's placement and never surfaces on its own.
//! - Container views (project, area) read a subtask's container from its
//!   **parent**, so a status never pulls a subtask into another container.
//! - A trashed or logged parent keeps its children out of every live list.
//! - A parent that cannot be found locally leaves the subtask as a
//!   standalone top-level row instead of hiding it.

use std::borrow::Cow;
use std::collections::HashSet;

use super::super::{App, DisplayItem, SidebarItem};
use crate::core::gtd::{self, GtdBox};
use crate::core::subtasks::is_subtask;
use crate::models::Task;

/// How a view admits a subtask on its own merits.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Membership {
    /// A GTD list (Inbox, Today, Upcoming, Anytime, Someday, Waiting,
    /// Delegated): only with its own placement, matched on its own flags.
    GtdList,
    /// Project / area: the view's container test reads the parent's
    /// project/area.
    Container,
    /// Tag and similar attribute views: the subtask's own attribute admits it.
    Attribute,
}

/// Where a subtask's parent is.
pub(crate) enum ParentState<'a> {
    /// Live and in the local store: the subtask nests under it.
    Live(&'a Task),
    /// Trashed or logged: the subtask stays out of live lists.
    Guarded,
    /// Not found anywhere locally: the subtask renders standalone.
    Missing,
}

impl App {
    pub(crate) fn subtask_parent_state(&self, t: &Task) -> ParentState<'_> {
        let Some(pid) = t.parent_id.as_deref() else {
            return ParentState::Missing;
        };
        if let Some(parent) = self.data.tasks.iter().find(|p| p.id == pid) {
            return if parent.is_logged {
                ParentState::Guarded
            } else {
                ParentState::Live(parent)
            };
        }
        if self.data.trashed_tasks.iter().any(|p| p.id == pid) {
            return ParentState::Guarded;
        }
        ParentState::Missing
    }

    /// A subtask whose parent is live renders indented as a child; one whose
    /// parent is missing locally renders as a standalone top-level row.
    pub(crate) fn renders_as_child(&self, t: &Task) -> bool {
        is_subtask(t) && matches!(self.subtask_parent_state(t), ParentState::Live(_))
    }

    /// May this subtask be listed by a view of `kind` on its own merits (the
    /// view predicate still has to match)? Top-level rows always may.
    pub(super) fn subtask_admissible(&self, t: &Task, kind: Membership) -> bool {
        if !is_subtask(t) {
            return true;
        }
        let placed = match kind {
            Membership::GtdList => gtd::has_own_placement(t),
            Membership::Container | Membership::Attribute => true,
        };
        // The parent last: finding it goes through every task.
        placed && !matches!(self.subtask_parent_state(t), ParentState::Guarded)
    }

    /// The task a view predicate of `kind` should look at: container views
    /// see a subtask through its parent's project/area.
    pub(super) fn placement_probe<'a>(&self, t: &'a Task, kind: Membership) -> Cow<'a, Task> {
        if kind != Membership::Container || !is_subtask(t) {
            return Cow::Borrowed(t);
        }
        match self.subtask_parent_state(t) {
            ParentState::Live(parent)
                if parent.project_id != t.project_id || parent.area_id != t.area_id =>
            {
                let mut probe = t.clone();
                probe.project_id.clone_from(&parent.project_id);
                probe.area_id.clone_from(&parent.area_id);
                Cow::Owned(probe)
            }
            _ => Cow::Borrowed(t),
        }
    }

    /// Lay out one group of matched rows (a due bucket): each matched root,
    /// then its matched children in this group; matched subtasks whose parent
    /// is not a matched root here sit under a greyed clone of the parent,
    /// emitted once per group beside them; a subtask whose parent is missing
    /// stands alone. No row is emitted twice.
    pub(super) fn layout_group_with_context_parents(
        &self,
        items: &mut Vec<DisplayItem>,
        rows: &[&Task],
    ) {
        let root_ids: HashSet<&str> = rows
            .iter()
            .filter(|t| !self.renders_as_child(t))
            .map(|t| t.id.as_str())
            .collect();
        let mut framed: HashSet<&str> = HashSet::new();
        for t in rows {
            if !self.renders_as_child(t) {
                items.push(DisplayItem::Task(Box::new((*t).clone())));
                for child in rows
                    .iter()
                    .filter(|c| c.parent_id.as_deref() == Some(t.id.as_str()))
                {
                    items.push(DisplayItem::Task(Box::new((*child).clone())));
                }
                continue;
            }
            let pid = t.parent_id.as_deref().unwrap_or_default();
            if root_ids.contains(pid) || !framed.insert(pid) {
                continue; // under its matched parent, or already framed here
            }
            let ParentState::Live(parent) = self.subtask_parent_state(t) else {
                continue;
            };
            let kids: Vec<&&Task> = rows
                .iter()
                .filter(|c| c.parent_id.as_deref() == Some(pid))
                .collect();
            let mut clone = parent.clone();
            clone.is_context_parent = true;
            clone.subtasks = kids.iter().map(|c| c.id.clone()).collect();
            items.push(DisplayItem::Task(Box::new(clone)));
            for child in kids {
                items.push(DisplayItem::Task(Box::new((**child).clone())));
            }
        }
    }

    /// The GTD list the current sidebar row shows, when it is one.
    pub(crate) fn current_gtd_list(&self) -> Option<GtdBox> {
        self.sidebar
            .items
            .get(self.sidebar.index)
            .and_then(SidebarItem::gtd_box)
    }

    /// Away marker (`cli-subtasks` *Away Subtask Marker*): in a GTD list, the
    /// list a child's own placement selects when it differs from the view's.
    pub(crate) fn away_list(&self, t: &Task) -> Option<GtdBox> {
        let view = self.current_gtd_list()?;
        if !self.renders_as_child(t) {
            return None;
        }
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        gtd::own_gtd_list(t, &today).filter(|own| *own != view)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use crate::app::{DisplayItem, SidebarItem};
    use crate::core::gtd::GtdBox;

    fn ids_with_context(items: &[DisplayItem]) -> Vec<(String, bool)> {
        displayed_context_flags(items)
    }

    fn today_app(tasks: Vec<crate::models::Task>) -> crate::app::App {
        let mut app = app_with_tasks(tasks);
        app.sidebar.items = vec![SidebarItem::Today];
        app.sidebar.index = 0;
        app
    }

    #[test]
    fn own_today_flag_lists_the_child_under_a_greyed_parent() {
        let tasks = vec![
            test_task(
                "parent",
                serde_json::json!({"isAnytime": true, "order": "0|a"}),
            ),
            test_task(
                "today-kid",
                serde_json::json!({"parentId": "parent", "isInToday": true, "order": "0|b"}),
            ),
            test_task(
                "plain-kid",
                serde_json::json!({"parentId": "parent", "order": "0|c"}),
            ),
        ];
        let app = today_app(tasks.clone());
        assert_eq!(
            ids_with_context(&app.get_grouped_tasks()),
            [
                ("parent".to_string(), true),
                ("today-kid".to_string(), false)
            ]
        );

        // Anytime lists the parent with its whole group — the Today child is
        // nested (with its away marker), never a row of its own.
        let mut app = app_with_tasks(tasks);
        app.sidebar.items = vec![SidebarItem::Anytime];
        app.sidebar.index = 0;
        assert_eq!(
            ids_with_context(&app.get_grouped_tasks()),
            [
                ("parent".to_string(), false),
                ("today-kid".to_string(), false),
                ("plain-kid".to_string(), false),
            ]
        );
        let kid = app.data.tasks.iter().find(|t| t.id == "today-kid").unwrap();
        assert_eq!(app.away_list(kid), Some(GtdBox::Today));
        let plain = app.data.tasks.iter().find(|t| t.id == "plain-kid").unwrap();
        assert_eq!(app.away_list(plain), None, "inherits: no marker");
    }

    #[test]
    fn away_marker_names_a_different_list_and_only_that() {
        let mut app = app_with_tasks(vec![
            test_task("parent", serde_json::json!({"isAnytime": true})),
            test_task(
                "someday",
                serde_json::json!({"parentId": "parent", "isInSomedayMaybe": true}),
            ),
            test_task(
                "anytime",
                serde_json::json!({"parentId": "parent", "isAnytime": true}),
            ),
        ]);
        app.sidebar.items = vec![SidebarItem::Anytime];
        app.sidebar.index = 0;
        let row = |id: &str| app.data.tasks.iter().find(|t| t.id == id).unwrap();
        assert_eq!(app.away_list(row("someday")), Some(GtdBox::SomedayMaybe));
        assert_eq!(app.away_list(row("anytime")), None, "same list: no marker");
        assert_eq!(app.away_list(row("parent")), None, "top-level rows never");
    }

    #[test]
    fn a_due_date_alone_does_not_place_a_subtask_in_today() {
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let app = today_app(vec![
            test_task("parent", serde_json::json!({"isAnytime": true})),
            test_task(
                "kid",
                serde_json::json!({"parentId": "parent", "dueDate": today}),
            ),
        ]);
        assert!(displayed_task_ids(&app.get_grouped_tasks()).is_empty());
    }

    #[test]
    fn an_unresolvable_parent_leaves_a_standalone_row() {
        let app = today_app(vec![test_task(
            "orphan",
            serde_json::json!({"parentId": "gone", "isInToday": true}),
        )]);
        assert_eq!(
            ids_with_context(&app.get_grouped_tasks()),
            [("orphan".to_string(), false)]
        );
        let orphan = &app.data.tasks[0];
        assert!(!app.renders_as_child(orphan));
    }

    #[test]
    fn a_logged_parent_keeps_its_child_out_of_today() {
        let app = today_app(vec![
            test_task(
                "parent",
                serde_json::json!({"isLogged": true, "isCompleted": true}),
            ),
            test_task(
                "kid",
                serde_json::json!({"parentId": "parent", "isInToday": true}),
            ),
        ]);
        assert!(displayed_task_ids(&app.get_grouped_tasks()).is_empty());
    }

    #[test]
    fn a_matching_parent_brings_its_whole_group_once() {
        let app = today_app(vec![
            test_task(
                "parent",
                serde_json::json!({"isInToday": true, "order": "0|a"}),
            ),
            test_task(
                "kid",
                serde_json::json!({"parentId": "parent", "isInToday": true, "order": "0|b"}),
            ),
            test_task(
                "kid2",
                serde_json::json!({"parentId": "parent", "order": "0|c"}),
            ),
        ]);
        assert_eq!(
            displayed_task_ids(&app.get_grouped_tasks()),
            ["parent", "kid", "kid2"]
        );
    }

    #[test]
    fn the_greyed_parent_pill_counts_every_child() {
        let app = today_app(vec![
            test_task("parent", serde_json::json!({"isAnytime": true})),
            test_task(
                "a",
                serde_json::json!({"parentId": "parent", "isInToday": true}),
            ),
            test_task(
                "b",
                serde_json::json!({"parentId": "parent", "isInToday": true}),
            ),
            test_task("c", serde_json::json!({"parentId": "parent"})),
            test_task(
                "d",
                serde_json::json!({"parentId": "parent", "isCompleted": true}),
            ),
        ]);
        let items = app.get_grouped_tasks();
        assert_eq!(displayed_task_ids(&items), ["parent", "a", "b"]);
        // The pill reads the store, not the narrowed clone.
        assert_eq!(
            crate::core::subtasks::subtask_progress(&app.data.tasks, "parent"),
            Some((1, 4))
        );
    }

    #[test]
    fn upcoming_frames_the_parent_once_per_due_bucket() {
        let day = |n: i64| {
            (chrono::Local::now().date_naive() + chrono::Duration::days(n))
                .format("%Y-%m-%d")
                .to_string()
        };
        let mut app = app_with_tasks(vec![
            test_task("parent", serde_json::json!({"isAnytime": true})),
            test_task(
                "a",
                serde_json::json!({"parentId": "parent", "isAnytime": true, "dueDate": day(0)}),
            ),
            test_task(
                "b",
                serde_json::json!({"parentId": "parent", "isAnytime": true, "dueDate": day(1)}),
            ),
            // No own placement: a due date alone never lists it.
            test_task(
                "c",
                serde_json::json!({"parentId": "parent", "dueDate": day(0)}),
            ),
        ]);
        app.sidebar.items = vec![SidebarItem::Scheduled];
        app.sidebar.index = 0;
        let rows: Vec<String> = app
            .get_grouped_tasks()
            .iter()
            .filter_map(|i| match i {
                DisplayItem::DateHeader(h) => Some(format!("# {h}")),
                DisplayItem::Task(t) if t.is_context_parent => Some(format!("({})", t.id)),
                DisplayItem::Task(t) => Some(t.id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            rows,
            ["# Today", "(parent)", "a", "# Tomorrow", "(parent)", "b"]
        );
    }

    #[test]
    fn a_status_never_pulls_a_subtask_into_another_project() {
        // Legacy data: the child carries a stale project B; its parent is in A.
        let a = test_project("pa", "A", None);
        let b = test_project("pb", "B", None);
        let mut app = crate::app::App::new(
            vec![],
            vec![a, b],
            vec![
                test_task("parent", serde_json::json!({"projectId": "pa"})),
                test_task(
                    "kid",
                    serde_json::json!({"parentId": "parent", "projectId": "pb", "isInToday": true}),
                ),
            ],
            vec![],
            None,
        );
        app.sidebar.items = vec![SidebarItem::Project("pb".into())];
        app.sidebar.index = 0;
        assert!(displayed_task_ids(&app.get_grouped_tasks()).is_empty());
        app.sidebar.items = vec![SidebarItem::Project("pa".into())];
        assert_eq!(
            displayed_task_ids(&app.get_grouped_tasks()),
            ["parent", "kid"]
        );
        let kid = app.data.tasks.iter().find(|t| t.id == "kid").unwrap();
        assert_eq!(app.away_list(kid), None, "no marker outside GTD lists");
    }
}
