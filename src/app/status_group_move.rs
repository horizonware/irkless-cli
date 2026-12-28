//! Reordering in a status-grouped list (`cli-gtd-status-grouping` D6/D8).
//! `J`/`K` enter reorder mode in the CLI, so the keys and reorder mode are
//! one gesture here: `drag.rs` delegates its move and commit steps to this
//! module while grouping is on.
//!
//! - **Within a group** the row moves as in a flat list, but never past a
//!   group header, and a faded context parent (with the children it frames)
//!   is passed over, never targeted. A subtask stays within its parent's
//!   slice. The commit's rank neighbours are taken inside the group only.
//! - **Past the group's edge** (a top-level row, outside collections) the
//!   move becomes a **group drop** into the adjacent rendered group: the
//!   preview shows the row at the slot its existing rank gives it there;
//!   further presses step to the next group, or back home. Commit writes the
//!   group's status transition only (Upcoming asks for a date first);
//!   `Esc` writes nothing.

use super::task_logic::{has_rank, indices_beyond};
use super::{App, DisplayItem, InputMode, PendingMutation};
use crate::core::rank::{Slot, compare_by_rank};
use crate::core::status_groups::{GroupMove, StatusGroupId};
use crate::models::Task;

use std::collections::HashSet;

/// The rendered groups of a grouped snapshot, in order: Active when any row
/// precedes the first group header, then each header's group.
fn rendered_groups(items: &[DisplayItem]) -> Vec<StatusGroupId> {
    let mut groups = Vec::new();
    for item in items {
        match item {
            DisplayItem::StatusGroupHeader(id) => groups.push(*id),
            DisplayItem::Task(_) if groups.is_empty() => groups.push(StatusGroupId::ACTIVE),
            _ => {}
        }
    }
    groups
}

/// `[start, end)` of `group`'s rows in the snapshot (after its header).
fn section_bounds(items: &[DisplayItem], group: StatusGroupId) -> Option<(usize, usize)> {
    let start = if group == StatusGroupId::ACTIVE {
        0
    } else {
        items
            .iter()
            .position(|i| matches!(i, DisplayItem::StatusGroupHeader(id) if *id == group))?
            + 1
    };
    let end = items[start..]
        .iter()
        .position(|i| matches!(i, DisplayItem::StatusGroupHeader(_)))
        .map_or(items.len(), |p| start + p);
    Some((start, end))
}

impl App {
    /// `drag_move` while grouping is on. Returns `false` when grouping is
    /// off (the flat move runs instead).
    pub(crate) fn status_group_drag_move(&mut self, direction: i32) -> bool {
        if !self.status_grouping_active() {
            return false;
        }
        let Some(drag) = self.reorder.drag.as_ref().filter(|d| !d.is_sidebar) else {
            return false;
        };
        if drag.group_drop.is_some() {
            self.step_group_drop(direction);
            return true;
        }
        let cur = drag.current_index;
        let Some(DisplayItem::Task(task)) = drag.snapshot.get(cur) else {
            return true;
        };
        let task = task.as_ref().clone();
        let is_child = task.parent_id.is_some() && self.renders_as_child(&task);
        match self.grouped_move_target(&task, is_child, direction) {
            Some(target) => {
                let drag = self.reorder.drag.as_mut().expect("checked above");
                let item = drag.snapshot.remove(cur);
                drag.snapshot.insert(target, item);
                drag.current_index = target;
                self.task_list.state.select(Some(target));
            }
            None if !is_child && !self.is_display_only_group_view() => {
                self.step_group_drop(direction);
            }
            None => {}
        }
        true
    }

    /// The snapshot index the dragged row moves to inside its own group:
    /// the next task row in `direction`, passing over inert context parents
    /// and the children they frame; `None` at the group's edge. A subtask
    /// only ever swaps with a sibling.
    fn grouped_move_target(&self, task: &Task, is_child: bool, direction: i32) -> Option<usize> {
        let drag = self.reorder.drag.as_ref()?;
        let items = &drag.snapshot;
        let mut framing: Option<String> = None; // context parent being passed
        for scan in indices_beyond(drag.current_index, direction, items.len()) {
            match &items[scan] {
                DisplayItem::StatusGroupHeader(_) => return None,
                DisplayItem::Task(t) if t.is_context_parent => framing = Some(t.id.clone()),
                DisplayItem::Task(t)
                    if framing.is_some() && t.parent_id.as_deref() == framing.as_deref() => {}
                DisplayItem::Task(t) => {
                    return if !is_child || t.parent_id == task.parent_id {
                        Some(scan)
                    } else {
                        None
                    };
                }
                _ => {}
            }
        }
        None
    }

    /// Move the group drop one rendered group in `direction` (from home on
    /// the first crossing). Stepping back into the home group restores the
    /// row where it left; past the last group nothing changes.
    fn step_group_drop(&mut self, direction: i32) {
        let Some(drag) = self.reorder.drag.as_mut() else {
            return;
        };
        let (base, base_index) = drag
            .before_group_drop
            .clone()
            .unwrap_or_else(|| (drag.snapshot.clone(), drag.current_index));
        let groups = rendered_groups(&base);
        let home = Self::status_section_at(&base, base_index);
        let current = drag.group_drop.unwrap_or(home);
        let Some(pos) = groups.iter().position(|g| *g == current) else {
            return;
        };
        let next = if direction > 0 {
            groups.get(pos + 1)
        } else {
            pos.checked_sub(1).and_then(|p| groups.get(p))
        };
        let Some(&next) = next else {
            return;
        };
        if next == home {
            drag.snapshot = base;
            drag.current_index = base_index;
            drag.group_drop = None;
            drag.before_group_drop = None;
            self.task_list.state.select(Some(base_index));
            return;
        }
        let mut snapshot = base.clone();
        let row = snapshot.remove(base_index);
        let DisplayItem::Task(ref moved) = row else {
            return;
        };
        let at = Self::rank_slot_in_group(&snapshot, next, moved).unwrap_or(snapshot.len());
        snapshot.insert(at, row);
        drag.before_group_drop = Some((base, base_index));
        drag.snapshot = snapshot;
        drag.current_index = at;
        drag.group_drop = Some(next);
        self.task_list.state.select(Some(at));
    }

    /// Where `task` lands in `group`'s rows by its existing rank: before the
    /// first top-level row that ranks after it, else after the section's
    /// last row (with its children).
    fn rank_slot_in_group(
        items: &[DisplayItem],
        group: StatusGroupId,
        task: &Task,
    ) -> Option<usize> {
        let (start, end) = section_bounds(items, group)?;
        let first_after = (start..end).find(|&i| match &items[i] {
            DisplayItem::Task(t) if t.parent_id.is_none() || t.is_context_parent => {
                compare_by_rank(t.as_ref(), task).is_gt()
            }
            _ => false,
        });
        Some(first_after.unwrap_or_else(|| {
            // After the last row, but before a trailing spacer.
            (start..end)
                .rev()
                .find(|&i| matches!(items[i], DisplayItem::Task(_)))
                .map_or(start, |i| i + 1)
        }))
    }

    /// Commit a group drop: the target group's status transition, nothing
    /// else. Into Upcoming, the defer prompt opens first.
    pub(crate) fn commit_group_drop(&mut self, task_id: &str, group: StatusGroupId) {
        let target = match group {
            StatusGroupId::ACTIVE => GroupMove::Active,
            StatusGroupId::SOMEDAY => GroupMove::Someday,
            StatusGroupId::UPCOMING => {
                self.open_defer_prompt(task_id.to_string());
                return;
            }
            _ => return,
        };
        self.enqueue_mutation(PendingMutation::MoveToStatusGroup(
            task_id.to_string(),
            target,
        ));
    }

    /// Root slot at display position `idx` of a grouped snapshot: the rank
    /// neighbours are the nearest ranked task rows **inside the same group**
    /// (a neighbour in another group would pull the rank out of place).
    pub(crate) fn grouped_root_slot_at(
        items: &[DisplayItem],
        idx: usize,
        skip: &HashSet<String>,
    ) -> Slot {
        let group = Self::status_section_at(items, idx);
        let (start, end) = section_bounds(items, group).unwrap_or((0, items.len()));
        let ranked = |i: usize| match &items[i] {
            DisplayItem::Task(t) if !skip.contains(&t.id) && has_rank(t) => Some(t.id.clone()),
            _ => None,
        };
        Slot::Root {
            before_id: (start..idx).rev().find_map(ranked),
            after_id: ((idx + 1).min(end)..end).find_map(ranked),
        }
    }

    /// Container writes on a grouped reorder: only the Active group keeps
    /// section headers, so a row reordered in another group keeps its own
    /// project and area.
    pub(crate) fn grouped_keeps_container(items: &[DisplayItem], idx: usize) -> bool {
        Self::status_section_at(items, idx) != StatusGroupId::ACTIVE
    }

    /// Leave reorder mode for the defer prompt of a drop into Upcoming.
    fn open_defer_prompt(&mut self, task_id: String) {
        self.modals.defer_prompt = Some(super::DeferPromptState {
            task_id,
            input: String::new(),
            error: None,
        });
        self.input_mode = InputMode::DeferPrompt;
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, DisplayItem, InputMode, PendingMutation, ReorderDrop, SidebarItem};
    use crate::core::commands::{self, GtdFlag, TaskReorderPatch};
    use crate::core::status_groups::StatusGroupId;
    use crate::models::Task;

    const NOW: &str = "2026-09-14T12:00:00Z";
    const FUTURE: &str = "2099-01-01T00:00:00Z";

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// Project `p1`: Active a1, a2 · Upcoming u1, u2 · Someday s1, with the
    /// global ranks interleaved (a1 u1 a2 u2 s1).
    fn app() -> App {
        let row = |id: &str, order: &str, extra: serde_json::Value| {
            let mut v = serde_json::json!({
                "id": id, "title": id, "projectId": "p1", "order": order, "isAnytime": true
            });
            for (k, val) in extra.as_object().unwrap() {
                v[k] = val.clone();
            }
            serde_json::from_value::<Task>(v).unwrap()
        };
        let mut app = App::new(
            vec![],
            vec![],
            vec![
                row("a1", "0|b", serde_json::json!({})),
                row("u1", "0|c", serde_json::json!({"startDate": FUTURE})),
                row("a2", "0|d", serde_json::json!({})),
                row("u2", "0|e", serde_json::json!({"startDate": FUTURE})),
                row(
                    "s1",
                    "0|f",
                    serde_json::json!({"isAnytime": false, "isInSomedayMaybe": true}),
                ),
            ],
            vec![],
            None,
        );
        app.sidebar.items = vec![SidebarItem::Project("p1".into())];
        app.sidebar.index = 0;
        app.selected_column = 1;
        app.filters.status = crate::app::TaskFilter::All;
        app.filters.status_grouped = true;
        app
    }

    fn focus(app: &mut App, id: &str) {
        let at = app
            .get_grouped_tasks()
            .iter()
            .position(|i| matches!(i, DisplayItem::Task(t) if t.id == id && !t.is_context_parent))
            .expect("row");
        app.task_list.state.select(Some(at));
    }

    fn shown(app: &App) -> Vec<String> {
        app.get_display_tasks()
            .iter()
            .filter_map(|i| match i {
                DisplayItem::StatusGroupHeader(id) => Some(format!("# {}", id.0)),
                DisplayItem::Task(t) => Some(t.id.clone()),
                _ => None,
            })
            .collect()
    }

    fn task<'a>(app: &'a App, id: &str) -> &'a Task {
        app.data.tasks.iter().find(|t| t.id == id).unwrap()
    }

    /// Apply the queued mutation as the store handler would.
    fn apply(app: &mut App) {
        match app.take_next_mutation() {
            Some(PendingMutation::MoveToStatusGroup(id, target)) => {
                commands::move_to_status_group(&mut app.data.tasks, &id, &target, NOW);
            }
            Some(PendingMutation::ReorderDrop(ReorderDrop::Task {
                task_id,
                new_order,
                new_project_id,
                new_area_id,
                new_parent,
                restore_status,
                carried,
                ..
            })) => {
                let patch = TaskReorderPatch {
                    order: new_order,
                    project_id: new_project_id,
                    area_id: new_area_id,
                    parent: new_parent,
                    restore_status,
                    carried,
                };
                commands::reorder_task(&mut app.data.tasks, &task_id, patch, NOW);
            }
            _ => panic!("expected a group move or a reorder"),
        }
    }

    /// Spec "Moving into Active": `K` on the first Upcoming row previews it
    /// at its rank slot in Active; Enter writes status only.
    #[test]
    fn k_at_the_top_of_upcoming_drops_into_active_status_only() {
        let mut app = app();
        app.filters.status_grouped = false;
        let flat_before = shown(&app);
        app.filters.status_grouped = true;
        focus(&mut app, "u1");
        app.reorder_task(-1);
        assert!(matches!(app.input_mode, InputMode::Reorder));
        assert_eq!(
            shown(&app),
            ["a1", "u1", "a2", "# upcoming", "u2", "# someday", "s1"],
            "previewed at its rank slot, between a1 and a2"
        );
        assert_eq!(
            app.reorder.drag.as_ref().and_then(|d| d.group_drop),
            Some(StatusGroupId::ACTIVE)
        );
        let order = task(&app, "u1").order.clone();
        app.handle_key(key(KeyCode::Enter));
        apply(&mut app);
        let u1 = task(&app, "u1");
        assert_eq!(u1.start_date, None, "future defer cleared");
        assert!(u1.is_anytime);
        assert_eq!(u1.order, order, "rank byte-identical");

        // Spec "The flat list keeps the task in place".
        app.filters.status_grouped = false;
        assert_eq!(shown(&app), flat_before);
    }

    /// Spec "Moving into Someday/Maybe" + stepping on and back home.
    #[test]
    fn j_steps_group_by_group_and_back_home() {
        let mut app = app();
        focus(&mut app, "a2");
        app.reorder_task(1); // a2 is Active's last row → Upcoming
        assert_eq!(
            app.reorder.drag.as_ref().and_then(|d| d.group_drop),
            Some(StatusGroupId::UPCOMING)
        );
        app.handle_key(key(KeyCode::Char('J'))); // → Someday
        assert_eq!(
            app.reorder.drag.as_ref().and_then(|d| d.group_drop),
            Some(StatusGroupId::SOMEDAY)
        );
        app.handle_key(key(KeyCode::Char('J'))); // no group after Someday
        assert_eq!(
            app.reorder.drag.as_ref().and_then(|d| d.group_drop),
            Some(StatusGroupId::SOMEDAY)
        );
        app.handle_key(key(KeyCode::Char('K')));
        app.handle_key(key(KeyCode::Char('K'))); // back home
        assert_eq!(app.reorder.drag.as_ref().and_then(|d| d.group_drop), None);
        app.handle_key(key(KeyCode::Char('J')));
        app.handle_key(key(KeyCode::Char('J')));
        let order = task(&app, "a2").order.clone();
        app.handle_key(key(KeyCode::Enter));
        apply(&mut app);
        let a2 = task(&app, "a2");
        assert!(a2.is_in_someday_maybe && !a2.is_anytime);
        assert_eq!(a2.order, order);
    }

    /// Spec "Moving A Task Into The Upcoming Group": the prompt opens and
    /// nothing is written before a date; `Esc` leaves the store untouched.
    #[test]
    fn a_drop_into_upcoming_asks_for_a_date_first() {
        let mut app = app();
        focus(&mut app, "a2");
        app.reorder_task(1);
        let before = task(&app, "a2").clone();
        app.handle_key(key(KeyCode::Enter));
        assert!(matches!(app.input_mode, InputMode::DeferPrompt));
        assert!(!app.has_pending_mutations(), "nothing written yet");
        app.handle_key(key(KeyCode::Esc));
        assert!(!app.has_pending_mutations());
        let after = task(&app, "a2");
        assert_eq!(after.start_date, before.start_date);
        assert_eq!(after.order, before.order);
    }

    /// Spec "No adjacent rendered group".
    #[test]
    fn j_on_the_last_row_of_the_last_group_changes_nothing() {
        let mut app = app();
        focus(&mut app, "s1");
        app.reorder_task(1);
        assert_eq!(app.reorder.drag.as_ref().and_then(|d| d.group_drop), None);
        app.handle_key(key(KeyCode::Enter));
        assert!(!app.has_pending_mutations());
    }

    /// Spec "Reordering within a group": rank neighbours come from the group
    /// (u2 moved above u1 ranks below u1, not after an Active row).
    #[test]
    fn a_reorder_within_a_group_ranks_between_its_group_neighbours() {
        let mut app = app();
        focus(&mut app, "u2");
        app.reorder_task(-1);
        assert_eq!(app.reorder.drag.as_ref().and_then(|d| d.group_drop), None);
        app.handle_key(key(KeyCode::Enter));
        apply(&mut app);
        let (u1, u2) = (task(&app, "u1"), task(&app, "u2"));
        assert!(u2.order < u1.order, "{:?} < {:?}", u2.order, u1.order);
        assert_eq!(
            u2.start_date.as_deref(),
            Some(FUTURE),
            "status and dates unchanged"
        );
        assert_eq!(
            shown(&app),
            ["a1", "a2", "# upcoming", "u2", "u1", "# someday", "s1"]
        );
    }

    /// Spec "Subtask reorder stays within its parent" + "A subtask re-grouped
    /// by a status key keeps its parent".
    #[test]
    fn a_subtask_never_crosses_and_m_s_regroups_it_under_its_faded_parent() {
        let mut app = app();
        let kid: Task = serde_json::from_value(serde_json::json!({
            "id": "kid", "title": "kid", "projectId": "p1", "parentId": "a2", "order": "0|dm"
        }))
        .unwrap();
        app.data.tasks.push(kid);
        focus(&mut app, "kid");
        app.reorder_task(1);
        assert_eq!(app.reorder.drag.as_ref().and_then(|d| d.group_drop), None);
        app.handle_key(key(KeyCode::Esc));

        commands::set_gtd_flag(&mut app.data.tasks, "kid", GtdFlag::SomedayMaybe, NOW);
        assert_eq!(task(&app, "kid").parent_id.as_deref(), Some("a2"));
        let items = app.get_grouped_tasks();
        let someday_rows: Vec<(String, bool)> = items
            .iter()
            .skip_while(|i| !matches!(i, DisplayItem::StatusGroupHeader(id) if *id == StatusGroupId::SOMEDAY))
            .filter_map(|i| match i {
                DisplayItem::Task(t) => Some((t.id.clone(), t.is_context_parent)),
                _ => None,
            })
            .collect();
        assert_eq!(
            someday_rows,
            [
                ("a2".to_string(), true),
                ("kid".to_string(), false),
                ("s1".to_string(), false)
            ]
        );
    }

    #[test]
    fn a_grouped_collection_never_crosses_groups() {
        let mut app = app();
        let collection: crate::models::Collection = serde_json::from_value(serde_json::json!({
            "id": "c1", "name": "Roof", "sortOrder": 0, "matchLogic": "all",
            "filterRules": {"rules": [{"field": "project", "operator": "equals", "value": "p1"}]}
        }))
        .unwrap();
        app.data.collections = vec![collection];
        app.sidebar.items = vec![SidebarItem::Collection("c1".into())];
        focus(&mut app, "a2");
        app.reorder_task(1);
        assert_eq!(app.reorder.drag.as_ref().and_then(|d| d.group_drop), None);
    }
}
