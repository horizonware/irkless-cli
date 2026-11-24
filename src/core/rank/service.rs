//! The CLI's rank adapter — the only runtime caller of the contract port
//! (mirrors the web's `services/rank/rankService.ts`).
//!
//! Call sites describe WHERE a row goes — a [`Slot`] built from the rows they
//! can see — and the adapter resolves the real gap against the entity's whole
//! rank set (see [`super::sets`]). Splay is on by default; tests switch it off
//! per thread with [`set_splay`].

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use super::carry::carry_order;
use super::gap::{RankRow, Slot, compare_rows, slot_gap};
use super::generate::{Gap, GenerateResult, RankRng, SystemRng, generate_in_gap};
use super::guard::{RankWrite, guard_ranks};
use super::key::{RankErrorCode, RankResult, canonicalise};

// ─── Splay source (injectable) ──────────────────────────────────────────────

/// How this thread's rank generation splays. Runtime code always uses
/// `System`; `Off` / `Custom` are the injection points for tests.
pub(crate) enum Splay {
    /// OS randomness (the default).
    System,
    /// Deterministic midpoints — fixture mode.
    #[cfg(test)]
    Off,
    /// An injected source.
    #[cfg(test)]
    Custom(Box<dyn RankRng>),
}

thread_local! {
    static SPLAY: RefCell<Splay> = const { RefCell::new(Splay::System) };
}

/// Replace this thread's splay source (tests: `Splay::Off`).
#[cfg(test)]
pub(crate) fn set_splay(splay: Splay) {
    SPLAY.with(|cell| *cell.borrow_mut() = splay);
}

fn with_splay<R>(f: impl FnOnce(Option<&mut dyn RankRng>) -> R) -> R {
    SPLAY.with(|cell| {
        let mut splay = cell.borrow_mut();
        match &mut *splay {
            Splay::System => f(Some(&mut SystemRng)),
            #[cfg(test)]
            Splay::Off => f(None),
            #[cfg(test)]
            Splay::Custom(rng) => f(Some(rng.as_mut())),
        }
    })
}

// ─── Generation ─────────────────────────────────────────────────────────────

/// The slot's gap; a slot naming a row the set does not rank falls back to
/// the end of the parent's block (`nestAt`) or the tail.
fn gap_for(slot: &Slot, rows: &[RankRow], exclude: &[String]) -> Gap {
    match slot_gap(slot, rows, exclude) {
        Ok(gap) => gap,
        Err(error) => {
            log::warn!("[rank] slot {slot:?} unresolvable ({error}) — falling back");
            match slot {
                Slot::NestAt { parent_id, .. } => gap_for(
                    &Slot::NestAppend {
                        parent_id: parent_id.clone(),
                    },
                    rows,
                    exclude,
                ),
                _ => slot_gap(&Slot::tail(), rows, exclude)
                    .expect("the tail of a ranked sequence always resolves"),
            }
        }
    }
}

fn generate(gap: &Gap, n: usize) -> Vec<String> {
    let result: RankResult<GenerateResult> =
        with_splay(|splay| generate_in_gap(gap, n, '0', splay));
    let result = match result {
        Ok(result) => result,
        // Bounds straddling two buckets (legacy rows before the epoch
        // rebalance): stay in the lower bound's bucket.
        Err(error) if error.code == RankErrorCode::BucketMismatch && gap.lo.is_some() => {
            let tail = Gap::new(gap.lo.clone(), None);
            with_splay(|splay| generate_in_gap(&tail, n, '0', splay))
                .expect("an open tail always generates")
        }
        Err(error) => panic!("rank generation refused a resolved gap {gap:?}: {error}"),
    };
    if result.clamped {
        log::warn!("[rank] rank space exhausted at an open side — a server rebalance is due");
    }
    log::debug!("[rank] gap {gap:?} → {:?}", result.ranks);
    result.ranks
}

/// `n` ranks, in order, inside the gap at `slot` of the rank set `rows`.
/// `exclude` = rows being moved (not members while the gap is resolved).
/// The ranks pass the write guard against the set before they are handed
/// out (defence in depth: a gap resolved against the whole set cannot
/// collide, but the guard is the contract's last line on the client).
pub(crate) fn ranks_for_slot(
    rows: &[RankRow],
    slot: &Slot,
    n: usize,
    exclude: &[String],
) -> Vec<String> {
    if n == 0 {
        return Vec::new();
    }
    let ranks = generate(&gap_for(slot, rows, exclude), n);
    let mut others: Vec<RankRow> = rows
        .iter()
        .filter(|row| !exclude.contains(&row.id))
        .cloned()
        .collect();
    let mut writes: Vec<(String, String)> = ranks
        .into_iter()
        .enumerate()
        .map(|(i, rank)| (format!("\u{0}new-{i}"), rank))
        .collect();
    guard_batch(&mut writes, &mut others);
    writes.into_iter().map(|(_, rank)| rank).collect()
}

/// One rank inside the gap at `slot`.
pub(crate) fn rank_for_slot(rows: &[RankRow], slot: &Slot, exclude: &[String]) -> String {
    ranks_for_slot(rows, slot, 1, exclude).remove(0)
}

/// `n` ranks after the whole sequence (the open tail; `0|hz` only for an
/// empty set).
#[cfg(test)]
pub(crate) fn ranks_for_append(rows: &[RankRow], n: usize) -> Vec<String> {
    ranks_for_slot(rows, &Slot::tail(), n, &[])
}

// ─── Moves ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct MovePlan {
    /// New rank per re-ranked row, in rank order (moved rows, then carried
    /// subtasks after their parent).
    pub ranks: Vec<(String, String)>,
    /// Subtasks re-ranked only because their parent moved (rank-only writes).
    pub carried: HashSet<String>,
}

impl MovePlan {
    pub(crate) fn rank_of(&self, id: &str) -> Option<&str> {
        self.ranks
            .iter()
            .find(|(row, _)| row == id)
            .map(|(_, rank)| rank.as_str())
    }
}

/// Rank a move (spec "Parent Moves Carry Their Subtasks"): the moved rows keep
/// their relative display order, each followed by its subtasks, as one run of
/// consecutive ranks in the slot's gap. `reparent` gives moved rows their
/// NEW parent (`None` = detached to the root), so a nested or detached row is
/// placed by its new position, never carried by its old parent.
pub(crate) fn plan_move(
    rows: &[RankRow],
    moved_ids: &[String],
    slot: &Slot,
    reparent: &HashMap<String, Option<String>>,
) -> MovePlan {
    if moved_ids.is_empty() {
        return MovePlan::default();
    }
    let rows: Vec<RankRow> = rows
        .iter()
        .map(|row| match reparent.get(&row.id) {
            Some(parent) => RankRow {
                parent_id: parent.clone(),
                ..row.clone()
            },
            None => row.clone(),
        })
        .collect();
    let by_id: HashMap<&str, &RankRow> = rows.iter().map(|row| (row.id.as_str(), row)).collect();
    let mut in_order: Vec<String> = moved_ids.to_vec();
    in_order.dedup();
    in_order.sort_by(
        |a, b| match (by_id.get(a.as_str()), by_id.get(b.as_str())) {
            (Some(ra), Some(rb)) => compare_rows(ra, rb),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        },
    );
    let order = carry_order(&in_order, &rows);
    let ranks = generate(&gap_for(slot, &rows, &order), order.len());
    let moved: HashSet<&str> = moved_ids.iter().map(String::as_str).collect();
    MovePlan {
        carried: order
            .iter()
            .filter(|id| !moved.contains(id.as_str()))
            .cloned()
            .collect(),
        ranks: order.into_iter().zip(ranks).collect(),
    }
}

// ─── Write guard ────────────────────────────────────────────────────────────

/// Client write guard (spec "Client Rank Write Guard"): the canonical form of
/// `rank`, re-resolved into (duplicate, next distinct) when another row of
/// `rows` already holds that value. `None` when `rank` is not a valid rank —
/// the caller decides (create → tail, update → keep the stored rank).
pub(crate) fn guard_rank(id: &str, rank: &str, rows: &[RankRow]) -> Option<String> {
    let canonical = canonicalise(rank)?;
    let collides = rows
        .iter()
        .any(|row| row.id != id && row.rank.as_deref() == Some(canonical.as_str()));
    if !collides {
        return Some(canonical);
    }
    let write = RankWrite {
        id: id.to_string(),
        rank: canonical.clone(),
    };
    match with_splay(|splay| guard_ranks(std::slice::from_ref(&write), rows, splay)) {
        Ok(mut guarded) => {
            let repaired = guarded.remove(0).rank;
            log::debug!("[rank] write guard repaired duplicate {canonical} of {id} → {repaired}");
            Some(repaired)
        }
        Err(error) => {
            // Only a bucket straddle can refuse here; keep the canonical rank
            // and let the server (incoming loses) repair it.
            log::warn!("[rank] write guard could not re-resolve {canonical}: {error}");
            Some(canonical)
        }
    }
}

/// Guard a batch of writes in order (earlier writes of the batch count as
/// taken), updating `rows` as it goes. Invalid ranks are left untouched.
pub(crate) fn guard_batch(writes: &mut [(String, String)], rows: &mut Vec<RankRow>) {
    for (id, rank) in writes.iter_mut() {
        if let Some(guarded) = guard_rank(id, rank, rows) {
            rank.clone_from(&guarded);
            match rows.iter_mut().find(|row| &row.id == id) {
                Some(row) => row.rank = Some(guarded),
                None => rows.push(RankRow {
                    id: id.clone(),
                    rank: Some(guarded),
                    ..RankRow::default()
                }),
            }
        }
    }
}
