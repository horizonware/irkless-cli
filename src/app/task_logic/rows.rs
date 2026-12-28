//! Row-emission helpers shared by the view builders: pushing a task row
//! with its nested subtasks (add-subtask-ui D3), LexoRank sibling sorting,
//! titled/flat/header-gapped group appends, and the subtask-context pass
//! that injects faded context-parent rows for view-matching subtasks whose
//! parent is outside the view.

use std::collections::HashMap;

use super::super::{App, DisplayItem};
use super::subtask_membership::{Membership, ParentState};
use crate::core::rank::compare_by_rank;
use crate::core::subtasks::{is_subtask, subtasks_by_parent};
use crate::models::Task;

impl App {
    /// Manual order (spec "CLI Display Tie-Break"): rank value → createdAt → id.
    pub(super) fn sort_tasks_by_order(tasks: &mut Vec<&Task>) {
        tasks.sort_by(compare_by_rank);
    }

    /// Push a task row, then its subtasks (add-subtask-ui D3) indented
    /// directly beneath it, ordered by LexoRank within the sibling set.
    /// Headers and existing subtasks never gain children of their own
    /// (one level of nesting only — D1).
    fn append_task_row(
        &self,
        items: &mut Vec<DisplayItem>,
        task: &Task,
        families: &HashMap<&str, Vec<&Task>>,
    ) {
        items.push(DisplayItem::Task(Box::new(task.clone())));
        // Only top-level, non-header tasks host children. Collapsed
        // groups (Enter toggle) keep their children out of the list.
        if task.is_header()
            || is_subtask(task)
            || self.task_list.collapsed_subtask_parents.contains(&task.id)
        {
            return;
        }
        // A context parent brings only the view-matching children recorded
        // on its display clone (`context_parents_for_view`), not the full
        // child set a normally-matching parent carries.
        if task.is_context_parent {
            for child in task
                .subtasks
                .iter()
                .filter_map(|id| self.data.tasks.iter().find(|t| t.id == *id))
            {
                items.push(DisplayItem::Task(Box::new(child.clone())));
            }
            return;
        }
        for child in families.get(task.id.as_str()).into_iter().flatten() {
            items.push(DisplayItem::Task(Box::new((*child).clone())));
        }
    }

    /// Subtask-context pass: collect subtasks the view admits on their own
    /// merits (`subtask_membership`: own placement for GTD lists, the
    /// parent's container for project/area views, own attributes for tags)
    /// whose parent is not in the view, and build a greyed "context parent"
    /// display row for each such parent. Returned clones carry
    /// `is_context_parent = true` with `subtasks` overwritten to ONLY the
    /// matching child ids (LexoRank order) — `append_task_row` renders
    /// exactly those children beneath the row. A subtask whose parent is
    /// missing locally is returned as itself: a standalone top-level row.
    /// Parents already in the view are skipped — they bring their full child
    /// set through the normal path.
    pub(super) fn context_parents_for_view(
        &self,
        in_view: &[&Task],
        kind: Membership,
        view_predicate: impl Fn(&Task) -> bool,
    ) -> Vec<Task> {
        let in_view_ids: std::collections::HashSet<&str> =
            in_view.iter().map(|t| t.id.as_str()).collect();
        let mut parents: Vec<Task> = Vec::new();
        let mut standalone: Vec<Task> = Vec::new();
        for t in &self.data.tasks {
            let Some(pid) = t.parent_id.as_deref() else {
                continue;
            };
            if in_view_ids.contains(pid) {
                continue; // parent matches the view itself
            }
            // What has to look up the parent comes last.
            if !self.subtask_passes_filter(t)
                || !self.matches_filter_input(t)
                || !self.subtask_admissible(t, kind)
                || !view_predicate(&self.placement_probe(t, kind))
            {
                continue;
            }
            if let Some(p) = parents.iter_mut().find(|p| p.id == pid) {
                p.subtasks.push(t.id.clone());
                continue;
            }
            let ParentState::Live(parent) = self.subtask_parent_state(t) else {
                standalone.push(t.clone()); // parent missing locally
                continue;
            };
            let mut clone = parent.clone();
            clone.is_context_parent = true;
            clone.subtasks = vec![t.id.clone()];
            parents.push(clone);
        }
        for p in &mut parents {
            let mut kids: Vec<&Task> = p
                .subtasks
                .iter()
                .filter_map(|id| self.data.tasks.iter().find(|t| t.id == *id))
                .collect();
            Self::sort_tasks_by_order(&mut kids);
            p.subtasks = kids.iter().map(|t| t.id.clone()).collect();
        }
        parents.extend(standalone);
        parents
    }

    pub(super) fn append_tasks(&self, items: &mut Vec<DisplayItem>, tasks: &[&Task]) {
        if tasks.is_empty() {
            return;
        }
        let families = subtasks_by_parent(&self.data.tasks);
        for task in tasks {
            self.append_task_row(items, task, &families);
        }
    }

    /// Push task rows verbatim with no subtask expansion. Used by the
    /// date-grouped views (Scheduled/Forecast/Logbook), where nesting under
    /// a parent is undefined because rows are bucketed by date, not parent.
    pub(super) fn push_tasks_flat(items: &mut Vec<DisplayItem>, tasks: &[&Task]) {
        for task in tasks {
            items.push(DisplayItem::Task(Box::new((*task).clone())));
        }
    }

    pub(super) fn append_titled_task_group(
        &self,
        items: &mut Vec<DisplayItem>,
        header: DisplayItem,
        tasks: &[&Task],
        spacer_before: bool,
        spacer_after: bool,
    ) {
        if tasks.is_empty() {
            return;
        }
        if spacer_before && !items.is_empty() {
            items.push(DisplayItem::Spacer);
        }
        items.push(header);
        self.append_tasks(items, tasks);
        if spacer_after {
            items.push(DisplayItem::Spacer);
        }
    }

    pub(super) fn append_tasks_with_header_gaps(
        &self,
        items: &mut Vec<DisplayItem>,
        tasks: &[&Task],
    ) {
        let families = subtasks_by_parent(&self.data.tasks);
        for (i, task) in tasks.iter().enumerate() {
            if task.is_header() && i > 0 {
                items.push(DisplayItem::Spacer);
            }
            self.append_task_row(items, task, &families);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use crate::app::SidebarItem;

    // ── add-subtask-ui: nested display (task 5.1) ────────────────────────

    #[test]
    fn subtasks_render_indented_under_parent_ordered_by_lexorank() {
        // Children are excluded from the flat top-level list by the filter
        // (D3) but re-inserted directly beneath their parent, ordered by
        // LexoRank `order` regardless of input order.
        let mut app = app_with_tasks(vec![
            test_task(
                "parent",
                serde_json::json!({"isAnytime": true, "order": "0|a"}),
            ),
            test_task(
                "child-late",
                serde_json::json!({"parentId": "parent", "order": "0|t"}),
            ),
            test_task(
                "child-early",
                serde_json::json!({"parentId": "parent", "order": "0|c"}),
            ),
        ]);
        app.sidebar.items = vec![SidebarItem::Anytime];
        app.sidebar.index = 0;

        let ids = displayed_task_ids(&app.get_grouped_tasks());
        assert_eq!(ids, vec!["parent", "child-early", "child-late"]);
    }

    #[test]
    fn collapsed_parent_hides_its_subtasks() {
        let mut app = app_with_tasks(vec![
            test_task(
                "parent",
                serde_json::json!({"isAnytime": true, "order": "0|a"}),
            ),
            test_task(
                "child",
                serde_json::json!({"parentId": "parent", "order": "0|c"}),
            ),
        ]);
        app.sidebar.items = vec![SidebarItem::Anytime];
        app.sidebar.index = 0;

        app.task_list
            .collapsed_subtask_parents
            .insert("parent".to_string());
        assert_eq!(displayed_task_ids(&app.get_grouped_tasks()), vec!["parent"]);

        app.task_list.collapsed_subtask_parents.remove("parent");
        assert_eq!(
            displayed_task_ids(&app.get_grouped_tasks()),
            vec!["parent", "child"]
        );
    }

    #[test]
    fn subtasks_never_appear_as_independent_top_level_rows() {
        // A child whose parent is NOT in the current view still must not
        // surface as its own top-level row (D3) — since subtask-context it
        // rides under an injected faded context-parent row instead.
        let mut app = app_with_tasks(vec![
            test_task("standalone", serde_json::json!({"isWaitingFor": true})),
            // parent is Anytime (not in WaitingFor view); child is only a child.
            test_task(
                "parent",
                serde_json::json!({"isAnytime": true, "order": "0|a"}),
            ),
            test_task(
                "child",
                serde_json::json!({"parentId": "parent", "isWaitingFor": true, "order": "0|c"}),
            ),
        ]);
        app.sidebar.items = vec![SidebarItem::WaitingFor];
        app.sidebar.index = 0;

        assert_eq!(
            displayed_context_flags(&app.get_grouped_tasks()),
            vec![
                ("parent".to_string(), true),
                ("child".to_string(), false),
                ("standalone".to_string(), false),
            ]
        );
    }

    #[test]
    fn subtasks_nest_under_parent_in_project_view() {
        let project = test_project("p1", "Project", None);
        let mut app = crate::app::App::new(
            vec![],
            vec![project],
            vec![
                test_task(
                    "parent",
                    serde_json::json!({"projectId": "p1", "order": "0|a"}),
                ),
                test_task(
                    "sibling",
                    serde_json::json!({"projectId": "p1", "order": "0|z"}),
                ),
                test_task(
                    "child",
                    serde_json::json!({"parentId": "parent", "projectId": "p1", "order": "0|c"}),
                ),
            ],
            vec![],
            None,
        );
        app.sidebar.items = vec![SidebarItem::Project("p1".into())];
        app.sidebar.index = 0;

        let ids = displayed_task_ids(&app.get_grouped_tasks());
        // child immediately follows its parent, before the later sibling.
        assert_eq!(ids, vec!["parent", "child", "sibling"]);
    }
}
