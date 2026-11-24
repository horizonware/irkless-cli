//! Collection (smart-list) view: evaluates a collection's `filterRules`
//! locally against the synced store and renders the matching set in
//! LexoRank order, nesting matched subtasks beneath matched parents and
//! injecting faded context-parent rows for matched subtasks whose parent
//! didn't match (subtask-context).

use super::super::{App, DisplayItem};
use crate::core::subtasks::is_subtask;
use crate::models::Task;

impl App {
    /// Collection views evaluate `filterRules` locally against the synced
    /// store (`query::collections`), mirroring the web frontend — which also
    /// evaluates client-side, so its output is the parity target. Rows are
    /// the exact matching set in LexoRank order; a matched subtask renders
    /// beneath its parent when the parent matched too (CLI nesting
    /// convention), but unmatched relatives are never pulled in.
    pub(super) fn grouped_tasks_for_collection(&self, collection_id: &str) -> Vec<DisplayItem> {
        let Some(collection) = self.data.collections.iter().find(|c| c.id == collection_id) else {
            return vec![DisplayItem::Hint("Unknown collection".to_string())];
        };
        let mut matched = crate::query::collections::collection_tasks(&self.data.tasks, collection);
        matched.sort_by(crate::core::rank::compare_by_rank);
        let matched: Vec<&Task> = matched
            .iter()
            .filter(|t| self.matches_filter_input(t))
            .collect();
        if matched.is_empty() {
            return vec![DisplayItem::Hint("No matching tasks".to_string())];
        }

        let matched_ids: std::collections::HashSet<&str> =
            matched.iter().map(|t| t.id.as_str()).collect();
        let mut items = Vec::new();
        let mut emitted: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for task in &matched {
            if emitted.contains(task.id.as_str()) {
                continue;
            }
            if is_subtask(task) {
                let pid = task.parent_id.as_deref().unwrap_or_default();
                if matched_ids.contains(pid) {
                    continue; // rendered beneath its matched parent below
                }
                // Unmatched-but-real parent: inject a faded context row at the
                // first matched child's position carrying only matched
                // children (subtask-context). A dangling parent id keeps the
                // pre-existing standalone row.
                if let Some(parent) = self.data.tasks.iter().find(|t| t.id == pid) {
                    let kids: Vec<&&Task> = matched
                        .iter()
                        .filter(|c| c.parent_id.as_deref() == Some(pid))
                        .collect();
                    let mut clone = parent.clone();
                    clone.is_context_parent = true;
                    clone.subtasks = kids.iter().map(|c| c.id.clone()).collect();
                    items.push(DisplayItem::Task(Box::new(clone)));
                    for child in kids {
                        items.push(DisplayItem::Task(Box::new((**child).clone())));
                        emitted.insert(child.id.as_str());
                    }
                    continue;
                }
            }
            items.push(DisplayItem::Task(Box::new((*task).clone())));
            for child in matched
                .iter()
                .filter(|c| c.parent_id.as_deref() == Some(task.id.as_str()))
            {
                items.push(DisplayItem::Task(Box::new((*child).clone())));
            }
        }
        items
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use crate::app::{App, DisplayItem, SidebarView};

    // ── collections view ─────────────────────────────────────────────────

    fn test_collection(id: &str, name: &str) -> crate::models::Collection {
        serde_json::from_value(serde_json::json!({"id": id, "name": name})).unwrap()
    }

    fn app_in_collections_view(tasks: Vec<crate::models::Task>) -> App {
        let mut app = app_with_tasks(tasks);
        app.sidebar.view = SidebarView::Collections;
        app.set_collections(vec![test_collection("c1", "Errands")]);
        app
    }

    fn flagged_collection(id: &str, name: &str) -> crate::models::Collection {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": name,
            "filterRules": {"rules": [
                {"field": "flagged", "operator": "equals", "value": true}
            ]},
            "matchLogic": "all",
        }))
        .unwrap()
    }

    #[test]
    fn collection_view_evaluates_rules_locally() {
        let mut app = app_in_collections_view(vec![
            test_task("a", serde_json::json!({"isFlagged": true, "order": "0|aa"})),
            test_task("b", serde_json::json!({"order": "0|bb"})),
            test_task("c", serde_json::json!({"isFlagged": true, "order": "0|cc"})),
        ]);
        app.set_collections(vec![flagged_collection("c1", "Flagged")]);
        assert_eq!(displayed_task_ids(&app.get_grouped_tasks()), vec!["a", "c"]);
    }

    #[test]
    fn collection_view_orders_matches_by_lexorank() {
        let mut app = app_in_collections_view(vec![
            test_task(
                "late",
                serde_json::json!({"isFlagged": true, "order": "0|zz"}),
            ),
            test_task(
                "early",
                serde_json::json!({"isFlagged": true, "order": "0|aa"}),
            ),
        ]);
        app.set_collections(vec![flagged_collection("c1", "Flagged")]);
        assert_eq!(
            displayed_task_ids(&app.get_grouped_tasks()),
            vec!["early", "late"]
        );
    }

    #[test]
    fn collection_view_without_rules_shows_no_tasks() {
        // Ruleless collections are explicit-empty on the web; mirror that.
        let app = app_in_collections_view(vec![test_task("a", serde_json::json!({}))]);
        let items = app.get_grouped_tasks();
        assert!(matches!(items.first(), Some(DisplayItem::Hint(t)) if t.contains("No matching")));
    }

    #[test]
    fn collection_view_search_filters_matched_tasks() {
        let mut app = app_in_collections_view(vec![
            test_task(
                "milk",
                serde_json::json!({"title": "Buy milk", "isFlagged": true}),
            ),
            test_task(
                "bike",
                serde_json::json!({"title": "Fix bike", "isFlagged": true}),
            ),
        ]);
        app.set_collections(vec![flagged_collection("c1", "Flagged")]);
        app.filters.input = "bike".to_string();
        assert_eq!(displayed_task_ids(&app.get_grouped_tasks()), vec!["bike"]);
    }

    #[test]
    fn collection_view_nests_matched_subtask_under_matched_parent() {
        let mut app = app_in_collections_view(vec![
            test_task(
                "child",
                serde_json::json!({"isFlagged": true, "parentId": "parent", "order": "0|aa"}),
            ),
            test_task(
                "parent",
                serde_json::json!({"isFlagged": true, "order": "0|bb"}),
            ),
            test_task(
                "orphan",
                serde_json::json!({"isFlagged": true, "parentId": "unmatched", "order": "0|cc"}),
            ),
            test_task("unmatched", serde_json::json!({"order": "0|dd"})),
        ]);
        app.set_collections(vec![flagged_collection("c1", "Flagged")]);
        // Parent first (child follows it despite earlier lexorank); a matched
        // subtask whose parent didn't match rides under a faded context-parent
        // row (subtask-context) instead of standing alone.
        assert_eq!(
            displayed_context_flags(&app.get_grouped_tasks()),
            vec![
                ("parent".to_string(), false),
                ("child".to_string(), false),
                ("unmatched".to_string(), true),
                ("orphan".to_string(), false),
            ]
        );
    }

    #[test]
    fn collection_view_context_parent_brings_only_matched_children() {
        let mut app = app_in_collections_view(vec![
            test_task("parent", serde_json::json!({"order": "0|aa"})),
            test_task(
                "child-hit",
                serde_json::json!({"isFlagged": true, "parentId": "parent", "order": "0|bb"}),
            ),
            test_task(
                "child-miss",
                serde_json::json!({"parentId": "parent", "order": "0|cc"}),
            ),
        ]);
        app.set_collections(vec![flagged_collection("c1", "Flagged")]);
        assert_eq!(
            displayed_context_flags(&app.get_grouped_tasks()),
            vec![
                ("parent".to_string(), true),
                ("child-hit".to_string(), false)
            ]
        );
    }

    #[test]
    fn collection_view_dangling_parent_subtask_stays_standalone() {
        // No task with the parent's id exists at all — nothing to inject, so
        // the matched subtask keeps its standalone row.
        let mut app = app_in_collections_view(vec![test_task(
            "orphan",
            serde_json::json!({"isFlagged": true, "parentId": "ghost", "order": "0|aa"}),
        )]);
        app.set_collections(vec![flagged_collection("c1", "Flagged")]);
        assert_eq!(
            displayed_context_flags(&app.get_grouped_tasks()),
            vec![("orphan".to_string(), false)]
        );
    }
}
