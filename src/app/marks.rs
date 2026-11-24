//! Marked tasks for bulk actions (openspec `add-cli-multi-select`): `x`
//! toggles the focused row, `V` marks a range from an anchor that `j`/`k`
//! extend, `Esc` clears. Marks are ids, so a re-sort or sync keeps them; they
//! clear whenever the view, container, filter or search changes (design D1).
//! While marks exist the bulk-capable keys act on them
//! ([`App::action_targets`]) and the single-row ones refuse
//! ([`App::refuse_if_marked`]).

use super::{App, DisplayItem};

/// An active `V` range: its anchor, and the marks that existed before it.
#[derive(Debug, Clone, Default)]
struct RangeMark {
    anchor: String,
    base: Vec<String>,
}

/// The selection group on `App` (one field, per the `rust-standards` budget).
#[derive(Debug, Clone, Default)]
pub(crate) struct MarkUi {
    ids: Vec<String>,
    range: Option<RangeMark>,
    /// The batch waiting on the Parent Completion Choice.
    pub(crate) pending_completion: Option<Vec<String>>,
}

impl MarkUi {
    pub(crate) fn clear(&mut self) {
        self.ids.clear();
        self.range = None;
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.ids.len()
    }

    pub(crate) fn contains(&self, id: &str) -> bool {
        self.ids.iter().any(|m| m == id)
    }

    pub(crate) const fn range_active(&self) -> bool {
        self.range.is_some()
    }
}

impl App {
    /// What marks belong to: view + container + filters + search text. A key
    /// that changes it clears the marks.
    pub(crate) fn mark_context(&self) -> String {
        format!(
            "{}|{:?}|{}|{}|{}",
            self.current_view_key(),
            self.filters.status,
            self.filters.flagged,
            self.filters.overdue,
            self.filters.input
        )
    }

    /// Visible task ids (headers included), in display order.
    fn visible_task_ids(&self) -> Vec<String> {
        self.get_grouped_tasks()
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Task(t) => Some(t.id.clone()),
                _ => None,
            })
            .collect()
    }

    /// `x`: toggle the focused row's mark and move down. Ends a range.
    pub(crate) fn toggle_mark(&mut self) {
        let Some(id) = self.focused_task_id() else {
            return;
        };
        self.marks.range = None;
        if self.marks.contains(&id) {
            self.marks.ids.retain(|m| *m != id);
        } else {
            self.marks.ids.push(id);
        }
        self.move_selection(1);
    }

    /// `V`: start a range at the focused row, or end the active one (its
    /// marks stay).
    pub(crate) fn toggle_range_mark(&mut self) {
        if self.marks.range.take().is_some() {
            return;
        }
        let Some(anchor) = self.focused_task_id() else {
            return;
        };
        let base = self.marks.ids.clone();
        if !self.marks.contains(&anchor) {
            self.marks.ids.push(anchor.clone());
        }
        self.marks.range = Some(RangeMark { anchor, base });
    }

    /// After a key: drop marks whose context changed; grow an active range to
    /// the focused row.
    pub(crate) fn refresh_marks_after_key(&mut self, context_before: &str) {
        if self.marks.is_empty() && self.marks.range.is_none() {
            return;
        }
        if self.mark_context() != context_before {
            self.marks.clear();
            return;
        }
        let Some(range) = self.marks.range.clone() else {
            return;
        };
        let visible = self.visible_task_ids();
        let (Some(a), Some(c)) = (
            visible.iter().position(|id| *id == range.anchor),
            self.focused_task_id()
                .and_then(|f| visible.iter().position(|id| *id == f)),
        ) else {
            return;
        };
        let (lo, hi) = (a.min(c), a.max(c));
        let mut ids = range.base;
        for id in &visible[lo..=hi] {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        self.marks.ids = ids;
    }

    /// The marked ids that are visible, in display order; `None` when nothing
    /// is marked (the action applies to the focused row as before).
    pub(crate) fn action_targets(&self) -> Option<Vec<String>> {
        if self.marks.is_empty() {
            return None;
        }
        let targets: Vec<String> = self
            .visible_task_ids()
            .into_iter()
            .filter(|id| self.marks.contains(id))
            .collect();
        (!targets.is_empty()).then_some(targets)
    }

    /// Single-row actions refuse while marks exist. Returns `true` (and says
    /// so on the status line) when it refused.
    pub(crate) fn refuse_if_marked(&mut self) -> bool {
        if self.marks.is_empty() {
            return false;
        }
        self.undo.feedback = Some("Acts on one task — Esc clears the selection".to_string());
        true
    }
}

#[cfg(test)]
mod tests;
