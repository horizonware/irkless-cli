//! Rank placement for new tasks and the slot helpers every rank site shares
//! (change `update-cli-rank-contract`).
//!
//! Call sites only locate the slot from the rows they can SEE; the rank
//! itself is resolved by `core::rank::service` against the whole task rank
//! set (live, logged, trashed, templates, instances).

use std::collections::HashSet;

use super::super::{App, DisplayItem, SidebarItem};
use crate::core::rank::key::canonicalise;
use crate::core::rank::{Slot, service};
use crate::models::Task;

/// Row indices stepping away from `idx` (forward when `direction > 0`,
/// otherwise backward), nearest first, ending at either edge of a list of
/// `len` rows. `idx` itself is not included.
pub(crate) fn indices_beyond(
    idx: usize,
    direction: i32,
    len: usize,
) -> impl Iterator<Item = usize> {
    let step = move |i: usize| {
        if direction > 0 {
            i.checked_add(1)
        } else {
            i.checked_sub(1)
        }
    };
    std::iter::successors(step(idx), move |&i| step(i)).take_while(move |&i| i < len)
}

/// True when the task carries a valid rank (a usable slot anchor).
pub(crate) fn has_rank(task: &Task) -> bool {
    task.order.as_deref().and_then(canonicalise).is_some()
}

impl App {
    /// Rank-writing actions refuse while a rank epoch resync holds the gate
    /// (spec "CLI Rank Epoch Resync"): a rank computed now would be computed
    /// against a set that is about to be replaced.
    pub(crate) fn ranks_ready(&mut self) -> bool {
        if self.sync.rank_gate.is_frozen() {
            self.undo.feedback =
                Some("Resyncing order with the server — try again in a moment".to_string());
            return false;
        }
        true
    }

    /// One rank for a task created at the end of the current location.
    pub(crate) fn calculate_new_task_order(&self) -> String {
        self.calculate_bulk_task_orders(1).remove(0)
    }

    /// `count` consecutive ranks for tasks created at the end of the current
    /// location: the root slot after the location's last ranked task (its
    /// block end when it is a parent), resolved against the whole task set —
    /// a closed gap below the next rank, or the open tail (`0|i` → `0|i000i`)
    /// when that task holds the user's last rank. An empty location appends
    /// after the user's last task; `0|hz` only when nothing is ranked at all.
    pub(crate) fn calculate_bulk_task_orders(&self, count: usize) -> Vec<String> {
        if count == 0 {
            return vec![];
        }
        let slot = match self.creation_anchor_id() {
            Some(id) => Slot::Root {
                before_id: Some(id),
                after_id: None,
            },
            None => Slot::tail(),
        };
        service::ranks_for_slot(&self.data.task_rank_rows(), &slot, count, &[])
    }

    /// The last ranked task of the current location — the row new tasks are
    /// appended after.
    fn creation_anchor_id(&self) -> Option<String> {
        let items = self.get_grouped_tasks();
        match self.get_current_sidebar_item() {
            Some(SidebarItem::Area(_)) => {
                // The area's own (project-less) rows come before its project
                // groups.
                let mut last = None;
                for item in &items {
                    if matches!(item, DisplayItem::ProjectHeader(_)) {
                        break;
                    }
                    if let DisplayItem::Task(t) = item
                        && t.project_id.is_none()
                        && has_rank(t)
                    {
                        last = Some(t.id.clone());
                    }
                }
                last
            }
            _ => items.iter().rev().find_map(|item| match item {
                DisplayItem::Task(t) if has_rank(t) => Some(t.id.clone()),
                _ => None,
            }),
        }
    }

    /// Nearest ranked task row from `idx` in `direction` (±1) in a display
    /// list, skipping the rows in `skip` (the rows being moved).
    pub(crate) fn neighbour_task_id(
        items: &[DisplayItem],
        idx: usize,
        direction: i32,
        skip: &HashSet<String>,
    ) -> Option<String> {
        indices_beyond(idx, direction, items.len()).find_map(|i| match &items[i] {
            DisplayItem::Task(t) if !skip.contains(&t.id) && has_rank(t) => Some(t.id.clone()),
            _ => None,
        })
    }

    /// Nearest ranked SIBLING (a task whose parent is `parent`) from `idx` in
    /// `direction`, skipping `skip`.
    pub(crate) fn neighbour_sibling_id(
        items: &[DisplayItem],
        idx: usize,
        direction: i32,
        parent: &str,
        skip: &HashSet<String>,
    ) -> Option<String> {
        indices_beyond(idx, direction, items.len()).find_map(|i| match &items[i] {
            DisplayItem::Task(t)
                if !skip.contains(&t.id)
                    && t.parent_id.as_deref() == Some(parent)
                    && has_rank(t) =>
            {
                Some(t.id.clone())
            }
            _ => None,
        })
    }

    /// Subtask slot of `parent` at display position `idx`: between the
    /// nearest visible siblings (the end of the parent's block when none is
    /// visible).
    pub(crate) fn nest_slot_at(
        items: &[DisplayItem],
        idx: usize,
        parent: &str,
        skip: &HashSet<String>,
    ) -> Slot {
        let before = Self::neighbour_sibling_id(items, idx, -1, parent, skip);
        let after = Self::neighbour_sibling_id(items, idx, 1, parent, skip);
        if before.is_none() && after.is_none() {
            return Slot::NestAppend {
                parent_id: parent.to_string(),
            };
        }
        Slot::NestAt {
            parent_id: parent.to_string(),
            before_id: before,
            after_id: after,
        }
    }

    /// Root slot at display position `idx` between the nearest visible
    /// ranked rows (a subtask neighbour stands for its parent's block).
    pub(crate) fn root_slot_at(items: &[DisplayItem], idx: usize, skip: &HashSet<String>) -> Slot {
        Slot::Root {
            before_id: Self::neighbour_task_id(items, idx, -1, skip),
            after_id: Self::neighbour_task_id(items, idx, 1, skip),
        }
    }
}

#[cfg(test)]
mod rank_tests {
    use super::super::test_support::{app_with_tasks, test_task};
    use crate::app::SidebarItem;
    use crate::core::rank::key::compare_ranks;
    use crate::core::rank::service::{Splay, set_splay};
    use std::cmp::Ordering;

    fn cmp(a: &str, b: &str) -> Ordering {
        compare_ranks(a, b).unwrap()
    }

    #[test]
    fn new_task_rank_respects_a_trashed_rows_rank_as_the_global_ceiling() {
        set_splay(Splay::Off);
        let app = app_with_tasks(vec![
            test_task(
                "floor",
                serde_json::json!({"isInInbox": true, "order": "0|a"}),
            ),
            // Trashed row right above the floor: it is invisible, but its
            // rank is still taken.
            test_task(
                "binned",
                serde_json::json!({"isInInbox": true, "order": "0|b", "isTrashed": true}),
            ),
        ]);
        assert_eq!(app.data.tasks.len(), 1, "only the floor is live");
        let order = app.calculate_new_task_order();
        assert_eq!(
            cmp(&order, "0|a"),
            Ordering::Greater,
            "{order} above the floor"
        );
        assert_eq!(
            cmp(&order, "0|b"),
            Ordering::Less,
            "{order} must stay below the trashed row's rank, not collide with it"
        );
    }

    /// Spec scenario "Appending to the list that holds the user's last task".
    #[test]
    fn appending_after_the_users_last_task_takes_the_fixed_tail_step() {
        set_splay(Splay::Off);
        let mut app = app_with_tasks(vec![test_task(
            "last",
            serde_json::json!({"isInInbox": true, "order": "0|i"}),
        )]);
        app.sidebar.items = vec![SidebarItem::Inbox];
        app.sidebar.index = 0;
        assert_eq!(app.calculate_new_task_order(), "0|i000i");
        assert_eq!(
            app.calculate_bulk_task_orders(3),
            vec!["0|i000i", "0|i001i", "0|i002i"]
        );
    }

    #[test]
    fn appending_to_a_list_below_other_lists_stays_below_the_next_rank() {
        set_splay(Splay::Off);
        let mut app = app_with_tasks(vec![
            test_task(
                "inbox",
                serde_json::json!({"isInInbox": true, "order": "0|h"}),
            ),
            test_task(
                "someday",
                serde_json::json!({"isInSomedayMaybe": true, "order": "0|i"}),
            ),
        ]);
        app.sidebar.items = vec![SidebarItem::Inbox];
        app.sidebar.index = 0;
        assert_eq!(app.calculate_new_task_order(), "0|hi");
    }

    #[test]
    fn an_empty_location_appends_after_the_users_last_task() {
        set_splay(Splay::Off);
        let mut app = app_with_tasks(vec![test_task(
            "someday",
            serde_json::json!({"isInSomedayMaybe": true, "order": "0|m"}),
        )]);
        app.sidebar.items = vec![SidebarItem::Inbox];
        app.sidebar.index = 0;
        assert_eq!(app.calculate_new_task_order(), "0|m000i");
        let empty = app_with_tasks(vec![]);
        assert_eq!(
            empty.calculate_new_task_order(),
            "0|hz",
            "0|hz only when nothing is ranked"
        );
    }

    #[test]
    fn a_frozen_rank_gate_refuses_rank_writes() {
        let mut app = app_with_tasks(vec![]);
        assert!(app.ranks_ready());
        let gate = app.sync.rank_gate.clone();
        let freeze = gate.freeze().unwrap();
        assert!(!app.ranks_ready());
        assert!(app.undo.feedback.is_some());
        drop(freeze);
        assert!(app.ranks_ready());
    }
}

#[cfg(test)]
mod tests {
    use super::indices_beyond;

    #[test]
    fn indices_beyond_walks_away_from_idx_and_stops_at_the_edges() {
        assert_eq!(indices_beyond(2, 1, 5).collect::<Vec<_>>(), [3, 4]);
        assert_eq!(indices_beyond(2, -1, 5).collect::<Vec<_>>(), [1, 0]);
        assert_eq!(indices_beyond(0, -1, 5).count(), 0);
        assert_eq!(indices_beyond(4, 1, 5).count(), 0);
        assert_eq!(indices_beyond(0, 1, 0).count(), 0);
    }
}
