//! Reorder-mode drag machinery for task rows: entering, moving, nesting
//! (shift-l/shift-h), committing and cancelling a drag. Sidebar
//! (project/area) drags live in `sidebar`; both add methods to `App` via
//! their own `impl` blocks.

use std::collections::{HashMap, HashSet};

use super::task_logic::indices_beyond;
use super::{App, DisplayItem, SidebarItem};
use crate::core::rank::service::{self, MovePlan};
use crate::core::subtasks::subtasks_of;
use crate::models::{Area, Project, Task};

mod sidebar;
#[cfg(test)]
pub(in crate::app) use sidebar::{move_area_sidebar_block, move_project_sidebar_item};

/// State for an active drag operation (visual only, no data mutation until commit)
#[derive(Debug, Clone)]
pub(crate) struct DragState {
    /// Snapshot of the display list at drag start (task drags)
    pub snapshot: Vec<DisplayItem>,
    /// Snapshot of the sidebar items at drag start (sidebar drags)
    pub sidebar_snapshot: Vec<SidebarItem>,
    /// Index of the dragged item in the snapshot
    pub original_index: usize,
    /// Current visual index of the dragged item
    pub current_index: usize,
    /// Whether this is a sidebar drag (column 0) vs task list drag (column 1)
    pub is_sidebar: bool,
    /// Original sidebar index (for sidebar drags)
    pub original_sidebar_index: usize,
    /// ID of the task being dragged (for rendering highlights)
    pub dragged_task_id: String,
    /// Subtask nesting change made during the drag with shift-l/shift-h:
    /// `None` = untouched, `Some(Some(id))` = nest under `id`,
    /// `Some(None)` = detach to top level. Applied on commit.
    pub pending_parent: Option<Option<String>>,
    /// Status-grouped list only: the dragged row was moved past its group's
    /// edge into this group. Commit writes that group's status transition
    /// alone (never rank); the preview shows the row at its rank slot there.
    pub group_drop: Option<crate::core::status_groups::StatusGroupId>,
    /// The snapshot and index just before the first crossing, restored when
    /// the row is brought back into its own group.
    pub before_group_drop: Option<(Vec<DisplayItem>, usize)>,
}

/// Deferred reorder result — persisted after commit
#[derive(Debug, Clone)]
pub(crate) enum ReorderDrop {
    Task {
        task_id: String,
        new_order: String,
        new_project_id: Option<String>,
        new_area_id: Option<String>,
        /// Parent change from reorder-mode nesting (shift-l/shift-h):
        /// `None` = unchanged, `Some(Some(id))` = nest, `Some(None)` = detach.
        new_parent: Option<Option<String>>,
        /// GTD status re-applied on detach (D3 view context).
        restore_status: Option<crate::core::gtd::GtdStatus>,
        /// Subtasks carried by a moved parent: `(id, new rank)`, rank-only
        /// writes in the same mutation (one undo entry).
        carried: Vec<(String, String)>,
        /// The row before the drop, if `App` shows it dropped already.
        before: Option<Box<Task>>,
    },
    Project {
        project_id: String,
        new_order: String,
        new_area_id: Option<Option<String>>,
        /// As for a task.
        before: Option<Box<Project>>,
    },
    Area {
        area_id: String,
        new_order: String,
    },
}

impl App {
    /// Check if the current view supports manual reordering
    pub(crate) fn is_reorderable_view(&self) -> bool {
        match self.get_current_sidebar_item() {
            Some(SidebarItem::Scheduled) => false, // date-ordered
            Some(SidebarItem::Tag(_)) => false,    // subset view, risky project reassignment
            Some(SidebarItem::Divider) => false,
            Some(SidebarItem::ReviewHeader(_)) => false,
            Some(SidebarItem::LogbookFilter(..)) => false, // logged tasks not reorderable
            // Trash keeps `order` verbatim (D5) — no drag, no J/K, no rank write.
            Some(SidebarItem::TrashBand(_) | SidebarItem::TrashBatch(..)) => false,
            Some(SidebarItem::Spacer) => false,
            None => false,
            _ => true,
        }
    }

    // ── Drag Mode: Task Reordering ────────────────────────────────────────

    /// Enter drag mode for the currently selected task in the task list.
    /// Snapshots the display list and switches to `InputMode::Reorder`.
    pub(crate) fn enter_task_drag_mode(&mut self) -> bool {
        if !self.is_reorderable_view() {
            return false;
        }

        let items = self.get_grouped_tasks();
        let Some(current_idx) = self.task_list.state.selected() else {
            return false;
        };

        // Must be on a task
        let task_id = match items.get(current_idx) {
            Some(DisplayItem::Task(t)) => t.id.clone(),
            _ => return false,
        };

        self.reorder.drag = Some(super::DragState {
            snapshot: items,
            sidebar_snapshot: Vec::new(),
            original_index: current_idx,
            current_index: current_idx,
            is_sidebar: false,
            original_sidebar_index: self.sidebar.index,
            dragged_task_id: task_id,
            pending_parent: None,
            group_drop: None,
            before_group_drop: None,
        });
        self.input_mode = super::InputMode::Reorder;
        true
    }

    /// Move the dragged item up or down by one position in the snapshot.
    /// Allows crossing header boundaries — finds the next Task in the given
    /// direction even if separated by ProjectHeader/AreaHeader/Spacer items.
    /// Also supports entering empty sections by placing the task after a header.
    pub(crate) fn drag_move(&mut self, direction: i32) {
        if self.status_group_drag_move(direction) {
            return;
        }
        let Some(drag) = self.reorder.drag.as_ref() else {
            return;
        };

        let snapshot = &drag.snapshot;
        let current = drag.current_index;

        // Scan in the given direction for:
        // 1. A Task to swap positions with (normal case)
        // 2. A header (AreaHeader/ProjectHeader) that we pass without finding a task
        //    on the other side — this means we're entering an empty section
        let mut target_task_idx: Option<usize> = None;
        let mut last_header_idx: Option<usize> = None;

        for scan in indices_beyond(current, direction, snapshot.len()) {
            match snapshot.get(scan) {
                Some(DisplayItem::Task(_)) => {
                    target_task_idx = Some(scan);
                    break;
                }
                Some(DisplayItem::AreaHeader(_) | DisplayItem::ProjectHeader(_)) => {
                    last_header_idx = Some(scan);
                }
                _ => {} // Spacer, DateHeader — skip
            }
        }

        let Some(drag) = self.reorder.drag.as_mut() else {
            return; // checked at the top; nothing above clears it
        };

        if let Some(target) = target_task_idx {
            // Normal case: move to the position of the next task
            let item = drag.snapshot.remove(current);
            drag.snapshot.insert(target, item);
            drag.current_index = target;
            self.task_list.state.select(Some(target));
        } else if let Some(header_idx) = last_header_idx {
            // Empty section case: no task found, but we passed a header.
            // Place the task right after the header.
            let item = drag.snapshot.remove(current);
            // After the remove, indices shift. If header was above (header_idx < current),
            // the header_idx is unchanged. If below (header_idx > current), it shifted down by 1.
            let insert_pos = if header_idx > current {
                header_idx // shifted down by 1 from remove, then +1 for "after header" = same
            } else {
                header_idx + 1
            };
            drag.snapshot.insert(insert_pos, item);
            drag.current_index = insert_pos;
            self.task_list.state.select(Some(insert_pos));
        }
        // else: nothing — at absolute boundary of the list
    }

    /// Shift-l during a task drag: nest the dragged task relative to the
    /// task ABOVE it in the visible list. Above a top-level task → become
    /// its child; above a subtask → become its sibling first, and a second
    /// press is refused (add-subtask-ui D1 caps nesting at one level — the
    /// API 422s deeper writes).
    pub(crate) fn drag_nest(&mut self) {
        let Some(drag) = self.reorder.drag.as_ref().filter(|d| !d.is_sidebar) else {
            return;
        };
        let dragged_id = drag.dragged_task_id.clone();
        let above = Self::prev_task_in(&drag.snapshot, drag.current_index)
            .map(|t| (t.id.clone(), t.parent_id.clone()));
        let Some((above_id, above_parent)) = above else {
            self.undo.feedback = Some("Nothing above to nest under".to_string());
            return;
        };
        let current_parent = self.effective_drag_parent();
        let target = match above_parent {
            // Above is top-level: become its child (unless we already are).
            None => {
                if current_parent.as_deref() == Some(above_id.as_str()) {
                    self.undo.feedback = Some("Subtasks nest one level deep".to_string());
                    return;
                }
                above_id
            }
            // Above is a subtask: first press joins it as a sibling; once a
            // sibling, the next press would nest UNDER it — one level max.
            Some(p) => {
                if current_parent.as_deref() == Some(p.as_str()) {
                    self.undo.feedback = Some("Subtasks nest one level deep".to_string());
                    return;
                }
                p
            }
        };
        if target == dragged_id {
            return;
        }
        // Eligibility (`cli-subtasks` *Nesting Eligibility*): refuse with the
        // reason in the status line, nothing written.
        if let Err(refusal) =
            crate::core::subtasks::can_nest(&self.data.tasks, &dragged_id, &target)
        {
            self.undo.feedback = Some(refusal.message().to_string());
            return;
        }
        self.set_drag_parent(Some(target));
    }

    /// Shift-h during a task drag: outdent the dragged task one level back
    /// to top level. No-op when it is already top-level.
    pub(crate) fn drag_outdent(&mut self) {
        if self
            .reorder
            .drag
            .as_ref()
            .filter(|d| !d.is_sidebar)
            .is_none()
        {
            return;
        }
        if self.effective_drag_parent().is_none() {
            return;
        }
        self.set_drag_parent(None);
    }

    /// The dragged task's parent as it currently stands: the pending change
    /// if one was made this drag, else its stored parent.
    fn effective_drag_parent(&self) -> Option<String> {
        let drag = self.reorder.drag.as_ref()?;
        match &drag.pending_parent {
            Some(pending) => pending.clone(),
            None => self
                .data
                .tasks
                .iter()
                .find(|t| t.id == drag.dragged_task_id)
                .and_then(|t| t.parent_id.clone()),
        }
    }

    /// Record a pending parent change and mirror it onto the snapshot row so
    /// the indent updates live while the drag is still in flight.
    fn set_drag_parent(&mut self, parent: Option<String>) {
        let Some(drag) = self.reorder.drag.as_mut() else {
            return;
        };
        drag.pending_parent = Some(parent.clone());
        if let Some(DisplayItem::Task(t)) = drag.snapshot.get_mut(drag.current_index) {
            t.parent_id = parent;
        }
    }

    /// Nearest Task row strictly above `idx` in the snapshot (headers and
    /// spacers are skipped, mirroring `drag_move`).
    fn prev_task_in(items: &[DisplayItem], idx: usize) -> Option<&Task> {
        items[..idx].iter().rev().find_map(|item| match item {
            DisplayItem::Task(t) => Some(t.as_ref()),
            _ => None,
        })
    }

    /// Commit a task drag: calculate the proper `LexoRank` midpoint based on
    /// neighbours in the snapshot, and queue a mutation.
    pub(crate) fn commit_task_drag(&mut self) {
        let Some(drag) = self.reorder.drag.take() else {
            return;
        };

        let snapshot = &drag.snapshot;
        let idx = drag.current_index;

        let task = if let Some(DisplayItem::Task(t)) = snapshot.get(idx) {
            t.clone()
        } else {
            self.input_mode = super::InputMode::Normal;
            return;
        };

        // A move into another status group writes that group's status only.
        if let Some(group) = drag.group_drop {
            self.finish_task_drag();
            self.commit_group_drop(&task.id, group);
            return;
        }

        // A nesting change commits even when the row never moved.
        if let Some(new_parent) = drag.pending_parent.clone() {
            self.commit_task_drag_nesting(&drag, &task, new_parent);
            self.finish_task_drag();
            return;
        }

        if idx == drag.original_index {
            self.input_mode = super::InputMode::Normal;
            return;
        }

        if !self.ranks_ready() {
            self.task_list.state.select(Some(drag.original_index));
            self.input_mode = super::InputMode::Normal;
            return;
        }

        // The rows this move re-ranks: the dragged row and (for a parent)
        // its subtasks, which travel with it. None of them may anchor the slot.
        let moving = self.moving_ids(&task.id);
        // A subtask reordered inside its own group takes a sibling slot; a
        // root row — or a subtask rendered standalone because its parent is
        // missing locally — takes the root slot between its visible
        // neighbours. Either way the gap is resolved against the WHOLE set.
        let grouped = self.status_grouping_active();
        let slot = match task.parent_id.as_deref() {
            Some(parent) if self.renders_as_child(&task) => {
                Self::nest_slot_at(snapshot, idx, parent, &moving)
            }
            _ if grouped => Self::grouped_root_slot_at(snapshot, idx, &moving),
            _ => Self::root_slot_at(snapshot, idx, &moving),
        };
        let plan = service::plan_move(
            &self.data.task_rank_rows(),
            std::slice::from_ref(&task.id),
            &slot,
            &HashMap::new(),
        );
        let Some(new_order) = plan.rank_of(&task.id).map(str::to_string) else {
            self.input_mode = super::InputMode::Normal;
            return;
        };
        let carried = carried_ranks(&plan, &task.id);

        // A subtask's reorder is rank-only (`cli-subtasks` *Rank-Only
        // Subtask Reorders*): its container is its parent's, never the
        // section it was dropped in.
        let (new_project_id, new_area_id) = if task.parent_id.is_some()
            || (grouped && Self::grouped_keeps_container(snapshot, idx))
        {
            (task.project_id.clone(), task.area_id.clone())
        } else {
            self.drop_container_context(&task, snapshot, idx)
        };

        let mut before = None;
        if let Some(t) = self.data.tasks.iter_mut().find(|t| t.id == task.id) {
            before = Some(Box::new(t.clone()));
            t.order = Some(new_order.clone());
            t.project_id.clone_from(&new_project_id);
            t.area_id.clone_from(&new_area_id);
        }
        self.apply_carried_ranks(&carried);

        self.enqueue_mutation(super::PendingMutation::ReorderDrop(
            super::ReorderDrop::Task {
                task_id: task.id.clone(),
                new_order,
                new_project_id,
                new_area_id,
                new_parent: None,
                restore_status: None,
                carried,
                before,
            },
        ));

        self.finish_task_drag();
    }

    /// The dragged row plus every subtask it carries (spec "Parent Moves
    /// Carry Their Subtasks").
    fn moving_ids(&self, task_id: &str) -> HashSet<String> {
        let mut ids: HashSet<String> = subtasks_of(&self.data.tasks, task_id)
            .into_iter()
            .map(|c| c.id.clone())
            .collect();
        ids.extend(
            self.data
                .trashed_tasks
                .iter()
                .filter(|t| t.parent_id.as_deref() == Some(task_id))
                .map(|t| t.id.clone()),
        );
        ids.insert(task_id.to_string());
        ids
    }

    /// Optimistically mirror carried (rank-only) subtask writes onto the cache.
    fn apply_carried_ranks(&mut self, carried: &[(String, String)]) {
        for (id, rank) in carried {
            if let Some(t) = self
                .data
                .tasks
                .iter_mut()
                .chain(self.data.trashed_tasks.iter_mut())
                .find(|t| &t.id == id)
            {
                t.order = Some(rank.clone());
            }
        }
    }

    /// Commit a drag that changed the dragged task's parent (shift-l/h).
    /// Nesting and detaching ALWAYS re-rank (spec "Subtask Pre-Order
    /// Placement"): a nest takes the sibling slot between the visible
    /// siblings of the NEW parent (the end of the parent's block when none
    /// is visible); a detach takes the root slot it landed in.
    fn commit_task_drag_nesting(
        &mut self,
        drag: &super::DragState,
        task: &Task,
        new_parent: Option<String>,
    ) {
        let snapshot = &drag.snapshot;
        let idx = drag.current_index;
        if !self.ranks_ready() {
            return;
        }

        let moving: HashSet<String> = std::iter::once(task.id.clone()).collect();
        let slot = match new_parent.as_deref() {
            Some(pid) => Self::nest_slot_at(snapshot, idx, pid, &moving),
            None => Self::root_slot_at(snapshot, idx, &moving),
        };
        let reparent: HashMap<String, Option<String>> =
            std::iter::once((task.id.clone(), new_parent.clone())).collect();
        let plan = service::plan_move(
            &self.data.task_rank_rows(),
            std::slice::from_ref(&task.id),
            &slot,
            &reparent,
        );
        let Some(new_order) = plan.rank_of(&task.id).map(str::to_string) else {
            return;
        };

        let (new_project_id, new_area_id, restore_status) = match new_parent.as_deref() {
            Some(pid) => {
                // A subtask lives in its parent's container.
                let parent = self.data.tasks.iter().find(|t| t.id == pid);
                (
                    parent.and_then(|p| p.project_id.clone()),
                    parent.and_then(|p| p.area_id.clone()),
                    None,
                )
            }
            None => {
                // Detach: re-apply the view context it landed in (D3).
                let (project_id, area_id) = self.drop_container_context(task, snapshot, idx);
                let status = super::status_for_create_location(self.get_current_sidebar_item());
                (project_id, area_id, Some(status))
            }
        };

        // Optimistic update mirroring `core::commands::reorder_task`.
        let mut before = None;
        if let Some(t) = self.data.tasks.iter_mut().find(|t| t.id == task.id) {
            before = Some(Box::new(t.clone()));
            t.order = Some(new_order.clone());
            t.project_id.clone_from(&new_project_id);
            t.area_id.clone_from(&new_area_id);
            t.parent_id.clone_from(&new_parent);
            if new_parent.is_some() {
                crate::core::gtd::clear_status_flags(t);
            } else if let Some(status) = restore_status {
                crate::core::gtd::apply_status(t, status);
            }
        }

        self.enqueue_mutation(super::PendingMutation::ReorderDrop(
            super::ReorderDrop::Task {
                task_id: task.id.clone(),
                new_order,
                new_project_id,
                new_area_id,
                new_parent: Some(new_parent),
                restore_status,
                // A nest payload has no children (D1); a detached subtask none.
                carried: carried_ranks(&plan, &task.id),
                before,
            },
        ));
    }

    /// Determine the project/area the drop landed in.
    /// In Project view: flat task list with no headers — preserve the project/area.
    /// In Area view: has `ProjectHeaders` but no `AreaHeader` — scan for project, preserve area.
    /// In grouped views (Anytime, Today, etc.): scan headers for both.
    fn drop_container_context(
        &self,
        task: &Task,
        snapshot: &[DisplayItem],
        idx: usize,
    ) -> (Option<String>, Option<String>) {
        match self.get_current_sidebar_item() {
            Some(super::SidebarItem::Project(pid) | super::SidebarItem::ReviewProject(pid)) => {
                // Reordering within a project — keep same project and area
                let area_id = task.area_id.clone().or_else(|| {
                    self.data
                        .projects
                        .iter()
                        .find(|p| &p.id == pid)
                        .and_then(|p| p.area_id.clone())
                });
                (Some(pid.clone()), area_id)
            }
            // Plan view (D5, as on the web): the arealess list and Due are
            // rank-only; a project group assigns the project, an area's own
            // list the area (project cleared).
            Some(super::SidebarItem::Plan(_)) => {
                use super::task_logic::plan_view::PlanSectionAt;
                match self.plan_section_at(snapshot, idx) {
                    PlanSectionAt::Project(pid) => {
                        let area = self
                            .data
                            .projects
                            .iter()
                            .find(|p| p.id == pid)
                            .and_then(|p| p.area_id.clone());
                        (Some(pid), area)
                    }
                    PlanSectionAt::Area(aid) => (None, Some(aid)),
                    PlanSectionAt::Arealess | PlanSectionAt::Due => {
                        (task.project_id.clone(), task.area_id.clone())
                    }
                }
            }
            Some(super::SidebarItem::Area(aid)) => {
                // Reordering within an area — scan for project header, preserve area
                let project_id =
                    Self::find_containing_project_in(&self.data.projects, snapshot, idx);
                (project_id, Some(aid.clone()))
            }
            _ => {
                // Grouped views (Anytime, Today, etc.) — scan headers to decide
                // which section the drop landed in. If NO header is found above
                // the drop position (task landed above every section divider),
                // preserve the task's existing project/area rather than silently
                // orphaning it to root: the user almost certainly intended to
                // reorder visually, not to unassign the task. Cross-section drops
                // that actually hit a ProjectHeader/AreaHeader still reassign.
                let scanned_project =
                    Self::find_containing_project_in(&self.data.projects, snapshot, idx);
                let scanned_area = Self::find_containing_area_in(&self.data.areas, snapshot, idx);
                if scanned_project.is_none() && scanned_area.is_none() {
                    (task.project_id.clone(), task.area_id.clone())
                } else {
                    (scanned_project, scanned_area)
                }
            }
        }
    }

    /// Leave reorder mode after a committed drop, arming the sync cooldown.
    fn finish_task_drag(&mut self) {
        self.input_mode = super::InputMode::Normal;
        self.reorder.cooldown_until =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(2));
    }

    /// Cancel a drag: restore original state and exit Reorder mode.
    pub(crate) fn cancel_drag(&mut self) {
        if let Some(drag) = self.reorder.drag.take() {
            if drag.is_sidebar {
                // Rebuild sidebar from actual (unmutated) data — the snapshot
                // was modified during drag moves so can't be used to restore.
                self.rebuild_sidebar();
                self.sidebar.index = drag.original_sidebar_index;
                self.reorder.sidebar_dimming = false;
            } else {
                // Restore original task selection
                self.task_list.state.select(Some(drag.original_index));
            }
        }
        self.input_mode = super::InputMode::Normal;
    }

    /// Get the current display list — uses drag snapshot if in drag mode,
    /// otherwise falls back to the standard grouped tasks.
    pub(crate) fn get_display_tasks(&self) -> Vec<DisplayItem> {
        if let Some(ref drag) = self.reorder.drag
            && !drag.is_sidebar
        {
            return drag.snapshot.clone();
        }
        self.get_grouped_tasks()
    }

    /// Scan backward from `idx` to find the project this position belongs to.
    fn find_containing_project_in(
        projects: &[Project],
        items: &[DisplayItem],
        idx: usize,
    ) -> Option<String> {
        for i in (0..idx).rev() {
            match &items[i] {
                DisplayItem::ProjectHeader(name) => {
                    return projects
                        .iter()
                        .find(|p| &p.name == name)
                        .map(|p| p.id.clone());
                }
                DisplayItem::AreaHeader(_) => {
                    return None; // Area root
                }
                _ => {}
            }
        }
        None
    }

    /// Scan backward from `idx` to find the area this position belongs to.
    fn find_containing_area_in(
        areas: &[Area],
        items: &[DisplayItem],
        idx: usize,
    ) -> Option<String> {
        for i in (0..idx).rev() {
            if let DisplayItem::AreaHeader(name) = &items[i] {
                return areas
                    .iter()
                    .find(|a| a.name.to_uppercase() == *name)
                    .map(|a| a.id.clone());
            }
        }
        None
    }
}

/// The subtasks a move carried, with their new (rank-only) ranks.
fn carried_ranks(plan: &MovePlan, moved_id: &str) -> Vec<(String, String)> {
    plan.ranks
        .iter()
        .filter(|(id, _)| id != moved_id && plan.carried.contains(id))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests;
