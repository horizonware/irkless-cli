//! Gap resolution over a user's whole rank sequence (spec "Rank Gap
//! Resolution", "Subtask Pre-Order Placement", "Recurring Instance
//! Placement"; port of `frontend/src/utils/rank/gap.ts`). The sequence is
//! EVERY row of the entity type — live, completed, logged, trashed, templates,
//! instances — never a visible subset.

use std::cmp::Ordering;
use std::collections::HashSet;

use super::generate::Gap;
use super::key::{
    RankError, RankErrorCode, RankResult, canonical_view, canonicalise, compare_valid,
    compare_views,
};

/// One member of a rank sequence.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct RankRow {
    pub id: String,
    /// Stored rank; `None` / invalid rows are not members of the sequence.
    pub rank: Option<String>,
    /// Tasks only: the parent task id.
    pub parent_id: Option<String>,
    /// ISO timestamp — second tie-break after the rank value.
    pub created_at: Option<String>,
}

#[cfg(test)]
impl RankRow {
    pub(crate) fn new(id: impl Into<String>, rank: Option<&str>) -> Self {
        Self {
            id: id.into(),
            rank: rank.map(str::to_string),
            parent_id: None,
            created_at: None,
        }
    }
}

/// Display-order comparator on raw fields (spec "Display Order Tie-Break"):
/// rank value, then `createdAt` (missing sorts as the empty string), then
/// `id`. Rows without a valid rank sort last. Allocation-free.
pub(crate) fn compare_by_rank(
    a_rank: Option<&str>,
    a_created: Option<&str>,
    a_id: &str,
    b_rank: Option<&str>,
    b_created: Option<&str>,
    b_id: &str,
) -> Ordering {
    let ra = a_rank.and_then(canonical_view);
    let rb = b_rank.and_then(canonical_view);
    match (ra, rb) {
        (Some(ra), Some(rb)) => {
            let by_rank = compare_views(ra, rb);
            if by_rank != Ordering::Equal {
                return by_rank;
            }
        }
        (None, Some(_)) => return Ordering::Greater,
        (Some(_), None) => return Ordering::Less,
        (None, None) => {}
    }
    a_created
        .unwrap_or("")
        .cmp(b_created.unwrap_or(""))
        .then_with(|| a_id.cmp(b_id))
}

/// [`compare_by_rank`] on two [`RankRow`]s.
pub(crate) fn compare_rows(a: &RankRow, b: &RankRow) -> Ordering {
    compare_by_rank(
        a.rank.as_deref(),
        a.created_at.as_deref(),
        &a.id,
        b.rank.as_deref(),
        b.created_at.as_deref(),
        &b.id,
    )
}

/// Ranked rows minus `exclude`, canonicalised, in display order.
pub(crate) fn sequence_of(rows: &[RankRow], exclude: &[String]) -> Vec<RankRow> {
    let skip: HashSet<&str> = exclude.iter().map(String::as_str).collect();
    let mut ranked: Vec<RankRow> = rows
        .iter()
        .filter(|row| !skip.contains(row.id.as_str()))
        .filter_map(|row| {
            let rank = canonicalise(row.rank.as_deref()?)?;
            Some(RankRow {
                rank: Some(rank),
                ..row.clone()
            })
        })
        .collect();
    ranked.sort_by(compare_rows);
    ranked
}

fn rank_of(row: &RankRow) -> &str {
    row.rank.as_deref().expect("sequence rows are ranked")
}

/// Least rank in the (sorted) sequence strictly greater in value than `rank`.
pub(crate) fn next_distinct_after(sequence: &[RankRow], rank: &str) -> Option<String> {
    sequence
        .iter()
        .map(rank_of)
        .find(|r| compare_valid(r, rank).is_gt())
        .map(str::to_string)
}

/// Greatest rank in the (sorted) sequence strictly less in value than `rank`.
pub(crate) fn prev_distinct_before(sequence: &[RankRow], rank: &str) -> Option<String> {
    sequence
        .iter()
        .rev()
        .map(rank_of)
        .find(|r| compare_valid(r, rank).is_lt())
        .map(str::to_string)
}

fn invalid(rank: &str) -> RankError {
    RankError::new(RankErrorCode::InvalidRank, format!("Not a rank: {rank:?}"))
}

/// The real gap around a slot whose visible neighbours are `before` / `after`
/// (ranks; `None` = none). Rows in `exclude` (the rows being moved) are not in
/// the sequence.
///
/// - lower bound = `before`; with no `before`, the greatest rank below `after`
/// - upper bound = the lesser of `after` and the first rank strictly greater
///   than the lower bound; equal or inverted visible bounds → that first rank
/// - nothing above the lower bound → tail; nothing below `after` → head;
///   no neighbours at all → tail after the sequence's last rank, or the empty
///   gap when the sequence has no rank.
pub(crate) fn resolve_gap(
    before: Option<&str>,
    after: Option<&str>,
    rows: &[RankRow],
    exclude: &[String],
) -> RankResult<Gap> {
    let sequence = sequence_of(rows, exclude);
    let lower = before
        .map(|b| canonicalise(b).ok_or_else(|| invalid(b)))
        .transpose()?;
    let upper = after
        .map(|a| canonicalise(a).ok_or_else(|| invalid(a)))
        .transpose()?;

    if let Some(lower) = lower {
        let next = next_distinct_after(&sequence, &lower);
        if let Some(upper) = upper.filter(|u| compare_valid(u, &lower).is_gt()) {
            let hi = match next {
                Some(next) if compare_valid(&next, &upper).is_lt() => next,
                _ => upper,
            };
            return Ok(Gap::new(Some(lower), Some(hi)));
        }
        return Ok(Gap::new(Some(lower), next));
    }
    if let Some(upper) = upper {
        return Ok(Gap::new(
            prev_distinct_before(&sequence, &upper),
            Some(upper),
        ));
    }
    Ok(Gap::new(
        sequence.last().map(|row| rank_of(row).to_string()),
        None,
    ))
}

/// Where a row goes. Ids name rows of the sequence (never the moved rows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Slot {
    /// Root level between two root rows (either may be absent).
    Root {
        before_id: Option<String>,
        after_id: Option<String>,
    },
    /// Last subtask of `parent_id`.
    NestAppend { parent_id: String },
    /// Subtask of `parent_id` between two siblings (before absent = right
    /// after the parent).
    NestAt {
        parent_id: String,
        before_id: Option<String>,
        after_id: Option<String>,
    },
}

impl Slot {
    /// After the whole sequence (the open tail).
    pub(crate) fn tail() -> Self {
        Self::Root {
            before_id: None,
            after_id: None,
        }
    }
}

fn find_row<'a>(sequence: &'a [RankRow], id: &str) -> RankResult<&'a RankRow> {
    sequence.iter().find(|r| r.id == id).ok_or_else(|| {
        RankError::new(
            RankErrorCode::UnknownRow,
            format!("No ranked row {id} in the sequence"),
        )
    })
}

/// The parent's block end: the parent, or its last subtask in the contiguous
/// run of its subtasks directly after it in display order. Subtasks outside
/// that run are pre-order violations and do not extend the block.
pub(crate) fn block_end<'a>(sequence: &'a [RankRow], parent_id: &str) -> RankResult<&'a RankRow> {
    let start = sequence
        .iter()
        .position(|r| r.id == parent_id)
        .ok_or_else(|| {
            RankError::new(
                RankErrorCode::UnknownRow,
                format!("No ranked row {parent_id} in the sequence"),
            )
        })?;
    let mut end = start;
    while end + 1 < sequence.len() && sequence[end + 1].parent_id.as_deref() == Some(parent_id) {
        end += 1;
    }
    Ok(&sequence[end])
}

/// The root row a row belongs to: its parent when that parent is in the sequence.
fn root_of<'a>(sequence: &'a [RankRow], row: &'a RankRow) -> &'a RankRow {
    match row.parent_id.as_deref().filter(|p| !p.is_empty()) {
        Some(parent) => sequence.iter().find(|r| r.id == parent).unwrap_or(row),
        None => row,
    }
}

/// The gap for a slot, honouring pre-order placement:
/// - root: lower = end of the preceding root row's block (a subtask anchor
///   stands for its parent's block); a subtask `after` stands for its parent
/// - nestAppend: (parent's block end, next rank)
/// - nestAt: (previous sibling ?? parent, next sibling ?? next rank)
pub(crate) fn slot_gap(slot: &Slot, rows: &[RankRow], exclude: &[String]) -> RankResult<Gap> {
    let sequence = sequence_of(rows, exclude);
    match slot {
        Slot::Root {
            before_id,
            after_id,
        } => {
            let before = match before_id {
                None => None,
                Some(id) => {
                    let root = root_of(&sequence, find_row(&sequence, id)?);
                    Some(rank_of(block_end(&sequence, &root.id)?).to_string())
                }
            };
            let after = match after_id {
                None => None,
                Some(id) => Some(rank_of(root_of(&sequence, find_row(&sequence, id)?)).to_string()),
            };
            resolve_gap(before.as_deref(), after.as_deref(), &sequence, &[])
        }
        Slot::NestAppend { parent_id } => {
            let end = rank_of(block_end(&sequence, parent_id)?).to_string();
            resolve_gap(Some(&end), None, &sequence, &[])
        }
        Slot::NestAt {
            parent_id,
            before_id,
            after_id,
        } => {
            let before = rank_of(find_row(
                &sequence,
                before_id.as_deref().unwrap_or(parent_id),
            )?)
            .to_string();
            let after = match after_id {
                None => None,
                Some(id) => Some(rank_of(find_row(&sequence, id)?).to_string()),
            };
            resolve_gap(Some(&before), after.as_deref(), &sequence, &[])
        }
    }
}

/// Gap for new recurring instances: immediately after the instance they
/// follow (or the template when there is none) — creation-only placement.
/// Fixture-only in the CLI: instances are created by the server, never here.
#[cfg(test)]
pub(crate) fn instance_gap(predecessor_id: &str, rows: &[RankRow]) -> RankResult<Gap> {
    slot_gap(
        &Slot::Root {
            before_id: Some(predecessor_id.to_string()),
            after_id: None,
        },
        rows,
        &[],
    )
}
