//! Moves (spec "Parent Moves Carry Their Subtasks"; port of
//! `frontend/src/utils/rank/carry.ts`): a parent given a new rank takes its
//! subtasks with it, in their existing relative order, as one run of
//! consecutive ranks in the target gap — one operation, one undo.

use std::collections::{HashMap, HashSet};

use super::gap::{RankRow, compare_rows};
#[cfg(test)]
use super::{
    gap::{Slot, slot_gap},
    generate::{RankRng, generate_in_gap},
    key::{Bucket, RankResult},
};

/// The rows a move re-ranks, in rank order: each moved row (in the given
/// order) followed by its subtasks in display order. A subtask named
/// explicitly alongside its moved parent travels with the parent once.
pub(crate) fn carry_order(moved_ids: &[String], rows: &[RankRow]) -> Vec<String> {
    let moved: HashSet<&str> = moved_ids.iter().map(String::as_str).collect();
    let mut children: HashMap<&str, Vec<&RankRow>> = HashMap::new();
    for row in rows {
        if let Some(parent) = row.parent_id.as_deref().filter(|p| !p.is_empty()) {
            children.entry(parent).or_default().push(row);
        }
    }
    for list in children.values_mut() {
        list.sort_by(|a, b| compare_rows(a, b));
    }
    let mut order = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    fn visit(
        id: &str,
        children: &HashMap<&str, Vec<&RankRow>>,
        seen: &mut HashSet<String>,
        order: &mut Vec<String>,
    ) {
        if !seen.insert(id.to_string()) {
            return;
        }
        order.push(id.to_string());
        if let Some(list) = children.get(id) {
            for child in list {
                visit(&child.id, children, seen, order);
            }
        }
    }
    for id in moved_ids {
        let row = rows.iter().find(|r| &r.id == id);
        // A moved subtask whose parent also moves is placed by the parent.
        if let Some(parent) = row
            .and_then(|r| r.parent_id.as_deref())
            .filter(|p| !p.is_empty())
            && moved.contains(parent)
        {
            continue;
        }
        visit(id, &children, &mut seen, &mut order);
    }
    order
}

/// The reference's `rankMove` (fixture `parentCarry`). The runtime uses
/// `service::plan_move`, which adds the adapter's unknown-anchor fallback.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MoveResult {
    /// Re-ranked rows in rank order (moved rows and carried subtasks).
    pub moves: Vec<(String, String)>,
    pub clamped: bool,
}

/// Rank a move: carried rows are excluded while the slot's gap is resolved.
#[cfg(test)]
pub(crate) fn rank_move(
    moved_ids: &[String],
    slot: &Slot,
    rows: &[RankRow],
    bucket: Bucket,
    splay: Option<&mut (dyn RankRng + '_)>,
) -> RankResult<MoveResult> {
    let order = carry_order(moved_ids, rows);
    let gap = slot_gap(slot, rows, &order)?;
    let result = generate_in_gap(&gap, order.len(), bucket, splay)?;
    Ok(MoveResult {
        moves: order.into_iter().zip(result.ranks).collect(),
        clamped: result.clamped,
    })
}
