//! Server-only rebalance and stale-epoch translation (spec "Server-Only
//! Rebalance", "Stale-Epoch Write Translation"; port of
//! `frontend/src/utils/rank/rebalance.ts`).
//!
//! TEST-ONLY: the CLI never rebalances (the contract makes that the server's
//! job). This port exists so the CLI runs every case of the shared conformance
//! suite; it is compiled only under `cfg(test)` and is never wired into a
//! runtime path.

use std::collections::{HashMap, HashSet};

use num_bigint::BigInt;

use super::gap::{RankRow, Slot, compare_rows, slot_gap};
use super::generate::{Gap, RankRng, generate_in_gap};
use super::key::{
    Bucket, RankResult, canonicalise, compare_keys, compare_ranks, format_rank, key_to_units,
    parse_rank, pow36, units_to_key,
};
use super::{CENTRE_KEY, REBALANCE_GAP_DIGITS};

const BUCKETS: [Bucket; 3] = ['0', '1', '2'];

fn bucket_index(epoch: Bucket) -> usize {
    BUCKETS.iter().position(|&b| b == epoch).expect("bucket")
}

pub(crate) fn next_epoch(epoch: Bucket) -> Bucket {
    BUCKETS[(bucket_index(epoch) + 1) % BUCKETS.len()]
}

pub(crate) fn previous_epoch(epoch: Bucket) -> Bucket {
    BUCKETS[(bucket_index(epoch) + BUCKETS.len() - 1) % BUCKETS.len()]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Staleness {
    Current,
    Previous,
    Older,
}

impl Staleness {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::Previous => "previous",
            Self::Older => "older",
        }
    }
}

/// How a rank's bucket relates to the user's epoch (only one epoch back is translatable).
pub(crate) fn staleness_of(rank: &str, epoch: Bucket) -> RankResult<Staleness> {
    let bucket = parse_rank(rank)?.bucket;
    Ok(if bucket == epoch {
        Staleness::Current
    } else if bucket == previous_epoch(epoch) {
        Staleness::Previous
    } else {
        Staleness::Older
    })
}

fn has_parent_in(row: &RankRow, ids: &HashSet<&str>) -> bool {
    row.parent_id
        .as_deref()
        .is_some_and(|p| !p.is_empty() && ids.contains(p) && p != row.id)
}

/// Displayed order with pre-order repair: every row in display order
/// (rank value, createdAt, id; unranked last), each followed by its subtasks
/// in display order. A subtask whose parent is absent is a root.
pub(crate) fn display_order(rows: &[RankRow]) -> Vec<RankRow> {
    let mut sorted = rows.to_vec();
    sorted.sort_by(compare_rows);
    let ids: HashSet<&str> = sorted.iter().map(|r| r.id.as_str()).collect();
    let mut children: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, row) in sorted.iter().enumerate() {
        if has_parent_in(row, &ids) {
            children
                .entry(row.parent_id.as_deref().expect("parent"))
                .or_default()
                .push(i);
        }
    }
    fn visit(
        i: usize,
        sorted: &[RankRow],
        children: &HashMap<&str, Vec<usize>>,
        placed: &mut HashSet<usize>,
        order: &mut Vec<usize>,
    ) {
        if !placed.insert(i) {
            return;
        }
        order.push(i);
        if let Some(list) = children.get(sorted[i].id.as_str()) {
            for &child in list {
                visit(child, sorted, children, placed, order);
            }
        }
    }
    let mut order = Vec::with_capacity(sorted.len());
    let mut placed = HashSet::new();
    for (i, row) in sorted.iter().enumerate() {
        if !has_parent_in(row, &ids) {
            visit(i, &sorted, &children, &mut placed, &mut order);
        }
    }
    // Parent cycles have no root to hang from: keep them in display order.
    for i in 0..sorted.len() {
        visit(i, &sorted, &children, &mut placed, &mut order);
    }
    order.into_iter().map(|i| sorted[i].clone()).collect()
}

/// Key digits of the layout for `count` rows: 3 (spacing 36⁻³) unless
/// N·36⁻³ > ½ — then the smallest p with 2N ≤ 36ᵖ.
pub(crate) fn rebalance_layout_precision(count: usize) -> usize {
    let mut precision = REBALANCE_GAP_DIGITS;
    while BigInt::from(count) * 2u32 > pow36(precision) {
        precision += 1;
    }
    precision
}

/// Key of row `i` of `count`: CENTRE + (i − ⌊N/2⌋)·spacing at the layout precision.
pub(crate) fn rebalance_layout_key(count: usize, precision: usize, i: usize) -> String {
    let centre = key_to_units(CENTRE_KEY, precision);
    let units = centre + BigInt::from(i) - BigInt::from(count / 2);
    units_to_key(&units, precision)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RebalanceLayout {
    pub precision: usize,
    pub keys: Vec<String>,
}

/// Keys for N rows: consecutive units at the precision, centred on `hz`.
pub(crate) fn rebalance_layout(count: usize) -> RebalanceLayout {
    let precision = rebalance_layout_precision(count);
    let keys = (0..count)
        .map(|i| rebalance_layout_key(count, precision, i))
        .collect();
    RebalanceLayout { precision, keys }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemapEntry {
    pub id: String,
    /// Canonical previous rank; `None` when it was missing or invalid.
    pub old_rank: Option<String>,
    pub new_rank: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RebalanceResult {
    pub epoch: Bucket,
    /// New ranks in the new order.
    pub ranks: Vec<(String, String)>,
    /// Previous → new rank per row, ordered by previous rank (unranked last).
    pub remap: Vec<RemapEntry>,
}

/// Rebalance one sequence from `epoch` into the next bucket.
pub(crate) fn rebalance_sequence(rows: &[RankRow], epoch: Bucket) -> RebalanceResult {
    let target = next_epoch(epoch);
    let order = display_order(rows);
    let layout = rebalance_layout(order.len());
    let ranks: Vec<(String, String)> = order
        .iter()
        .zip(&layout.keys)
        .map(|(row, key)| (row.id.clone(), format_rank(target, key)))
        .collect();
    let new_rank: HashMap<&str, &str> = ranks
        .iter()
        .map(|(id, rank)| (id.as_str(), rank.as_str()))
        .collect();
    let mut sorted = rows.to_vec();
    sorted.sort_by(compare_rows);
    let remap = sorted
        .iter()
        .map(|row| RemapEntry {
            id: row.id.clone(),
            old_rank: row.rank.as_deref().and_then(canonicalise),
            new_rank: new_rank[row.id.as_str()].to_string(),
        })
        .collect();
    RebalanceResult {
        epoch: target,
        ranks,
        remap,
    }
}

pub(crate) struct TranslateStaleInput<'a> {
    /// The stale rank carried by the write (previous-epoch bucket).
    pub rank: &'a str,
    /// The row being written; its own remap entry is ignored.
    pub row_id: &'a str,
    /// The row's parent (tasks), when it is a subtask.
    pub parent_id: Option<&'a str>,
    /// The previous epoch's remap for this sequence.
    pub remap: &'a [RemapEntry],
    /// The current sequence (current ranks); remap rows absent here were purged.
    pub rows: &'a [RankRow],
}

fn old_key(entry: &RemapEntry) -> String {
    parse_rank(entry.old_rank.as_deref().expect("old rank"))
        .expect("canonical old rank")
        .key
}

/// The slot a previous-epoch rank stood for: its old neighbours (greatest old
/// rank below, least above; purged rows and the row itself skipped) mapped to
/// their current rows. A subtask stays in its parent's block: between old
/// neighbours that are its parent or siblings, else appended to the block.
pub(crate) fn stale_slot(input: &TranslateStaleInput<'_>) -> RankResult<Slot> {
    let key = parse_rank(input.rank)?.key;
    let current: HashMap<&str, &RankRow> = input.rows.iter().map(|r| (r.id.as_str(), r)).collect();
    let mut prev: Option<&RemapEntry> = None;
    let mut next: Option<&RemapEntry> = None;
    for entry in input.remap {
        if entry.old_rank.is_none()
            || entry.id == input.row_id
            || !current.contains_key(entry.id.as_str())
        {
            continue;
        }
        let entry_key = old_key(entry);
        let cmp = compare_keys(&entry_key, &key);
        if cmp.is_lt() && prev.is_none_or(|p| compare_keys(&old_key(p), &entry_key).is_le()) {
            prev = Some(entry);
        } else if cmp.is_gt() && next.is_none_or(|n| compare_keys(&entry_key, &old_key(n)).is_lt())
        {
            next = Some(entry);
        }
    }
    let parent_id = input
        .parent_id
        .filter(|p| !p.is_empty() && current.contains_key(p));
    let Some(parent_id) = parent_id else {
        return Ok(Slot::Root {
            before_id: prev.map(|p| p.id.clone()),
            after_id: if prev.is_some() {
                None
            } else {
                next.map(|n| n.id.clone())
            },
        });
    };
    let is_sibling = |id: &str| {
        id != input.row_id
            && current
                .get(id)
                .is_some_and(|r| r.parent_id.as_deref() == Some(parent_id))
    };
    if let Some(prev) = prev
        && (prev.id == parent_id || is_sibling(&prev.id))
    {
        return Ok(Slot::NestAt {
            parent_id: parent_id.to_string(),
            before_id: Some(prev.id.clone()),
            after_id: next.filter(|n| is_sibling(&n.id)).map(|n| n.id.clone()),
        });
    }
    if let Some(next) = next.filter(|n| is_sibling(&n.id)) {
        return Ok(Slot::NestAt {
            parent_id: parent_id.to_string(),
            before_id: None,
            after_id: Some(next.id.clone()),
        });
    }
    Ok(Slot::NestAppend {
        parent_id: parent_id.to_string(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StaleTranslation {
    pub slot: Slot,
    pub gap: Gap,
    pub rank: String,
}

/// Translate a previous-epoch rank into the current epoch.
pub(crate) fn translate_stale(
    input: &TranslateStaleInput<'_>,
    splay: Option<&mut (dyn RankRng + '_)>,
) -> RankResult<StaleTranslation> {
    let slot = stale_slot(input)?;
    let gap = slot_gap(&slot, input.rows, &[input.row_id.to_string()])?;
    let bucket = next_epoch(parse_rank(input.rank)?.bucket);
    let rank = generate_in_gap(&gap, 1, bucket, splay)?.ranks.remove(0);
    Ok(StaleTranslation { slot, gap, rank })
}

/// Record a translated stale write in the previous epoch's remap: the row's
/// entry becomes (stale rank → stored rank), replacing any entry it had, so
/// a later stale write is placed relative to it — without this, successive
/// stale writes all resolve to the same old neighbour and land in reverse
/// order. The result stays ordered by previous rank (unranked last); on an
/// equal previous rank the recorded entry sorts after the existing ones.
pub(crate) fn record_translation(remap: &[RemapEntry], entry: RemapEntry) -> Vec<RemapEntry> {
    let recorded = RemapEntry {
        id: entry.id.clone(),
        old_rank: entry.old_rank.as_deref().and_then(canonicalise),
        new_rank: entry.new_rank,
    };
    let rest: Vec<RemapEntry> = remap.iter().filter(|e| e.id != entry.id).cloned().collect();
    let index = match &recorded.old_rank {
        None => rest.len(),
        Some(old_rank) => rest
            .iter()
            .position(|e| {
                e.old_rank
                    .as_deref()
                    .is_none_or(|r| compare_ranks(r, old_rank).expect("canonical rank").is_gt())
            })
            .unwrap_or(rest.len()),
    };
    let mut result = rest;
    result.insert(index, recorded);
    result
}

/// One stale-epoch write: the rank carried by the client and the row it
/// targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StaleWrite {
    /// The stale rank carried by the write (previous-epoch bucket).
    pub rank: String,
    pub row_id: String,
    /// The row's parent (tasks), when it is a subtask.
    pub parent_id: Option<String>,
}

pub(crate) struct TranslateStaleWritesInput<'a> {
    /// The previous epoch's remap for this sequence.
    pub remap: &'a [RemapEntry],
    /// The current sequence (current ranks); remap rows absent here were purged.
    pub rows: &'a [RankRow],
    pub writes: &'a [StaleWrite],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TranslateStaleWritesResult {
    pub ranks: Vec<String>,
    pub remap: Vec<RemapEntry>,
}

/// Successive stale writes, as the server applies them: each is translated
/// against the remap and sequence left by the ones before it, recorded in the
/// remap, and stored in the sequence.
pub(crate) fn translate_stale_writes(
    input: &TranslateStaleWritesInput<'_>,
    mut splay: Option<&mut (dyn RankRng + '_)>,
) -> RankResult<TranslateStaleWritesResult> {
    let mut remap: Vec<RemapEntry> = input.remap.to_vec();
    let mut rows: Vec<RankRow> = input.rows.to_vec();
    let mut ranks = Vec::with_capacity(input.writes.len());
    for write in input.writes {
        let parent_id = write.parent_id.as_deref();
        let translated = translate_stale(
            &TranslateStaleInput {
                rank: &write.rank,
                row_id: &write.row_id,
                parent_id,
                remap: &remap,
                rows: &rows,
            },
            splay.as_deref_mut(),
        )?;
        let rank = translated.rank;
        remap = record_translation(
            &remap,
            RemapEntry {
                id: write.row_id.clone(),
                old_rank: Some(write.rank.clone()),
                new_rank: rank.clone(),
            },
        );
        rows.retain(|r| r.id != write.row_id);
        rows.push(RankRow {
            id: write.row_id.clone(),
            rank: Some(rank.clone()),
            parent_id: write.parent_id.clone(),
            ..RankRow::default()
        });
        ranks.push(rank);
    }
    Ok(TranslateStaleWritesResult { ranks, remap })
}
