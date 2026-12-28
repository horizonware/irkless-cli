//! Sidebar reorder drags: moving a project within/between area groups and
//! an area together with its projects, then committing the new rank.

use super::super::task_logic::indices_beyond;
use super::super::{App, SidebarItem};
use crate::core::rank::Slot;
use crate::core::rank::key::canonicalise;
use crate::core::rank::service;

impl App {
    /// Enter sidebar drag mode: snapshot the sidebar items.
    pub(crate) fn enter_sidebar_drag_mode(&mut self) -> bool {
        if self.sidebar.view != super::super::SidebarView::Lists {
            return false;
        }

        let current = &self.sidebar.items[self.sidebar.index];
        if !matches!(current, SidebarItem::Project(_) | SidebarItem::Area(_)) {
            return false;
        }

        self.reorder.drag = Some(super::super::DragState {
            snapshot: Vec::new(),
            sidebar_snapshot: self.sidebar.items.clone(),
            original_index: self.sidebar.index,
            current_index: self.sidebar.index,
            is_sidebar: true,
            original_sidebar_index: self.sidebar.index,
            dragged_task_id: String::new(),
            pending_parent: None,
            group_drop: None,
            before_group_drop: None,
        });
        self.input_mode = super::super::InputMode::Reorder;
        self.reorder.sidebar_dimming = true;
        true
    }

    /// Move the dragged sidebar item up or down by one position.
    pub(crate) fn sidebar_drag_move(&mut self, direction: i32) {
        let drag = match self.reorder.drag.as_ref() {
            Some(d) if d.is_sidebar => d,
            _ => return,
        };

        let current = drag.current_index;
        let items = &drag.sidebar_snapshot;

        let result = match items.get(current) {
            Some(SidebarItem::Project(_)) => move_project_sidebar_item(items, current, direction),
            Some(SidebarItem::Area(_)) => move_area_sidebar_block(items, current, direction),
            _ => None,
        };

        if let Some((snapshot, index)) = result
            && let Some(drag) = self.reorder.drag.as_mut()
        {
            drag.sidebar_snapshot = snapshot;
            drag.current_index = index;
            self.sidebar.items = drag.sidebar_snapshot.clone();
            self.sidebar.index = drag.current_index;
        }
    }

    /// Commit a sidebar drag: calculate new orders and queue mutations.
    pub(crate) fn commit_sidebar_drag(&mut self) {
        let drag = match self.reorder.drag.take() {
            Some(d) if d.is_sidebar => d,
            Some(d) => {
                self.reorder.drag = Some(d);
                return;
            }
            None => return,
        };

        if drag.current_index == drag.original_index {
            self.input_mode = super::super::InputMode::Normal;
            self.reorder.sidebar_dimming = false;
            return;
        }

        if !self.ranks_ready() {
            self.rebuild_sidebar();
            self.sidebar.index = drag.original_sidebar_index;
            self.input_mode = super::super::InputMode::Normal;
            self.reorder.sidebar_dimming = false;
            return;
        }

        let item = self.sidebar.items[drag.current_index].clone();
        match &item {
            SidebarItem::Project(pid) => {
                let pid = pid.clone();
                // Neighbours within the group the project landed in; the gap
                // is resolved against the ONE project sequence across areas.
                let slot = Slot::Root {
                    before_id: self.adjacent_project_in_group(drag.current_index, -1),
                    after_id: self.adjacent_project_in_group(drag.current_index, 1),
                };
                let new_order = service::rank_for_slot(
                    &self.data.project_rank_rows(),
                    &slot,
                    std::slice::from_ref(&pid),
                );

                let new_area_id = self.find_area_above_sidebar_index(drag.current_index);
                let new_area_name = new_area_id
                    .as_ref()
                    .and_then(|id| self.data.areas.iter().find(|area| &area.id == id))
                    .map(|area| area.name.clone());

                let mut before = None;
                if let Some(p) = self.data.projects.iter_mut().find(|p| p.id == pid) {
                    before = Some(Box::new(p.clone()));
                    p.order = Some(new_order.clone());
                    p.area_id.clone_from(&new_area_id);
                    p.area_name = new_area_name;
                }

                self.enqueue_mutation(super::super::PendingMutation::ReorderDrop(
                    super::super::ReorderDrop::Project {
                        project_id: pid,
                        new_order,
                        new_area_id: Some(new_area_id),
                        before,
                    },
                ));
            }
            SidebarItem::Area(aid) => {
                let aid = aid.clone();
                let slot = Slot::Root {
                    before_id: self.adjacent_area_id(drag.current_index, -1),
                    after_id: self.adjacent_area_id(drag.current_index, 1),
                };
                let new_order = service::rank_for_slot(
                    &self.data.area_rank_rows(),
                    &slot,
                    std::slice::from_ref(&aid),
                );

                if let Some(a) = self.data.areas.iter_mut().find(|a| a.id == aid) {
                    a.order = Some(new_order.clone());
                }

                self.enqueue_mutation(super::super::PendingMutation::ReorderDrop(
                    super::super::ReorderDrop::Area {
                        area_id: aid,
                        new_order,
                    },
                ));
            }
            _ => {}
        }

        self.input_mode = super::super::InputMode::Normal;
        self.reorder.sidebar_dimming = false;
        self.reorder.cooldown_until =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(2));
    }

    /// Find the area ID that a sidebar index falls under (scanning upward)
    fn find_area_above_sidebar_index(&self, idx: usize) -> Option<String> {
        for i in (0..idx).rev() {
            if let SidebarItem::Area(id) = &self.sidebar.items[i] {
                return Some(id.clone());
            }
            if matches!(&self.sidebar.items[i], SidebarItem::Divider) {
                return None; // Passed the divider — no area
            }
        }
        None
    }

    /// The nearest ranked project above/below `idx` in the SAME sidebar group
    /// (an area's projects, or the area-less ones) — the group a dropped
    /// project is displayed in, sorted by rank.
    fn adjacent_project_in_group(&self, idx: usize, direction: i32) -> Option<String> {
        for i in indices_beyond(idx, direction, self.sidebar.items.len()) {
            match &self.sidebar.items[i] {
                SidebarItem::Project(id)
                    if self.data.projects.iter().any(|p| {
                        &p.id == id && p.order.as_deref().and_then(canonicalise).is_some()
                    }) =>
                {
                    return Some(id.clone());
                }
                SidebarItem::Area(_) | SidebarItem::Divider => return None,
                _ => {}
            }
        }
        None
    }

    /// The nearest ranked area above/below `idx` in the sidebar.
    fn adjacent_area_id(&self, idx: usize, direction: i32) -> Option<String> {
        for i in indices_beyond(idx, direction, self.sidebar.items.len()) {
            match &self.sidebar.items[i] {
                SidebarItem::Area(id)
                    if self.data.areas.iter().any(|a| {
                        &a.id == id && a.order.as_deref().and_then(canonicalise).is_some()
                    }) =>
                {
                    return Some(id.clone());
                }
                SidebarItem::Divider => return None,
                _ => {}
            }
        }
        None
    }
}

pub(in crate::app) fn move_project_sidebar_item(
    items: &[SidebarItem],
    current: usize,
    direction: i32,
) -> Option<(Vec<SidebarItem>, usize)> {
    let mut target_idx = None;
    let mut target_is_area = false;

    for scan in indices_beyond(current, direction, items.len()) {
        match &items[scan] {
            SidebarItem::Project(_) => {
                target_idx = Some(scan);
                break;
            }
            SidebarItem::Area(_) => {
                target_idx = Some(scan);
                target_is_area = true;
                break;
            }
            SidebarItem::Divider => break,
            _ => {}
        }
    }

    let mut snapshot = items.to_vec();
    let target = match target_idx {
        Some(target) => target,
        None if direction > 0 => {
            let item = snapshot.remove(current);
            snapshot.push(item);
            return Some((snapshot, items.len() - 1));
        }
        None => return None,
    };

    if target_is_area {
        if direction < 0 {
            let item = snapshot.remove(current);
            let insert_pos = if target + 1 == current {
                target
            } else {
                target + 1
            };
            snapshot.insert(insert_pos, item);
            Some((snapshot, insert_pos))
        } else {
            let item = snapshot.remove(current);
            let adjusted = if current < target { target - 1 } else { target };
            let insert_pos = adjusted + 1;
            snapshot.insert(insert_pos, item);
            Some((snapshot, insert_pos))
        }
    } else {
        let item = snapshot.remove(current);
        snapshot.insert(target, item);
        Some((snapshot, target))
    }
}

pub(in crate::app) fn move_area_sidebar_block(
    items: &[SidebarItem],
    current: usize,
    direction: i32,
) -> Option<(Vec<SidebarItem>, usize)> {
    let mut target_area_idx = None;
    for scan in indices_beyond(current, direction, items.len()) {
        match &items[scan] {
            SidebarItem::Area(_) => {
                target_area_idx = Some(scan);
                break;
            }
            SidebarItem::Divider => break,
            _ => {}
        }
    }
    let target = target_area_idx?;

    let block_start = current;
    let block_end = sidebar_area_block_end(items, current);
    let target_block_end = sidebar_area_block_end(items, target);

    let mut snapshot = items.to_vec();
    let block: Vec<_> = snapshot.drain(block_start..=block_end).collect();
    let block_len = block.len();

    let insert_pos = if direction < 0 {
        target
    } else {
        let adjusted_end = if target_block_end > block_end {
            target_block_end - block_len
        } else {
            target_block_end
        };
        adjusted_end + 1
    }
    .min(snapshot.len());

    for (offset, item) in block.into_iter().enumerate() {
        snapshot.insert(insert_pos + offset, item);
    }
    Some((snapshot, insert_pos))
}

fn sidebar_area_block_end(items: &[SidebarItem], start: usize) -> usize {
    let mut block_end = start;
    for (idx, item) in items.iter().enumerate().skip(start + 1) {
        match item {
            SidebarItem::Project(_) => block_end = idx,
            SidebarItem::Area(_) | SidebarItem::Divider => break,
            _ => {}
        }
    }
    block_end
}
