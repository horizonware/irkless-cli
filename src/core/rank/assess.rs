//! Rank assessment metrics (spec "Rank Assessment"; port of
//! `frontend/src/utils/rank/assess.ts`). The server runs this lazily on
//! `/sync/status`; a trip triggers a rebalance. A narrow gap alone never trips.
//!
//! TEST-ONLY: compiled under `cfg(test)` so the CLI runs the shared `assess`
//! fixtures; the CLI never assesses or rebalances at runtime.

use std::collections::HashSet;

use super::gap::{RankRow, sequence_of};
use super::key::{Bucket, canonicalise, compare_valid, key_to_units, parse_rank, pow36};
use super::{HEADROOM_TRIGGER_STEPS, MAX_LEN_TRIGGER, STEP_DIGITS};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Headroom {
    pub head: u64,
    pub tail: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Assessment {
    /// Groups of row ids sharing a rank value (display order), ordered by rank.
    pub duplicates: Vec<Vec<String>>,
    /// Rows whose rank is missing, invalid or not canonical.
    pub invalid: Vec<String>,
    /// Rows whose bucket is not the epoch.
    pub wrong_bucket: Vec<String>,
    /// Subtasks outside their parent's block.
    pub pre_order: Vec<String>,
    /// Longest canonical key part.
    pub max_length: usize,
    /// Whole STEPs (36⁻⁴) left below the first / above the last epoch rank.
    pub headroom: Option<Headroom>,
    pub reasons: Vec<&'static str>,
    pub rebalance: bool,
}

/// Whole STEPs in a value int(key)/36ⁿ (or its complement to 1).
fn steps(key: &str, from_top: bool) -> u64 {
    let n = key.len();
    let units = key_to_units(key, n);
    let span = if from_top { pow36(n) - units } else { units };
    let scaled = if n <= STEP_DIGITS {
        span * pow36(STEP_DIGITS - n)
    } else {
        span / pow36(n - STEP_DIGITS)
    };
    u64::try_from(&scaled).expect("headroom fits u64")
}

fn key_of(row: &RankRow) -> String {
    parse_rank(row.rank.as_deref().expect("ranked"))
        .expect("canonical")
        .key
}

fn bucket_of(row: &RankRow) -> Bucket {
    parse_rank(row.rank.as_deref().expect("ranked"))
        .expect("canonical")
        .bucket
}

pub(crate) fn assess_sequence(rows: &[RankRow], epoch: Bucket) -> Assessment {
    let invalid: Vec<String> = rows
        .iter()
        .filter(|r| {
            let canonical = r.rank.as_deref().and_then(canonicalise);
            canonical.is_none() || canonical.as_deref() != r.rank.as_deref()
        })
        .map(|r| r.id.clone())
        .collect();
    let sequence = sequence_of(rows, &[]);

    let mut duplicates = Vec::new();
    let mut i = 0;
    while i < sequence.len() {
        let mut j = i + 1;
        while j < sequence.len()
            && compare_valid(
                sequence[j].rank.as_deref().unwrap_or_default(),
                sequence[i].rank.as_deref().unwrap_or_default(),
            )
            .is_eq()
        {
            j += 1;
        }
        if j - i > 1 {
            duplicates.push(sequence[i..j].iter().map(|r| r.id.clone()).collect());
        }
        i = j;
    }

    let wrong_bucket: Vec<String> = sequence
        .iter()
        .filter(|r| bucket_of(r) != epoch)
        .map(|r| r.id.clone())
        .collect();

    let present: HashSet<&str> = sequence.iter().map(|r| r.id.as_str()).collect();
    let mut in_block: HashSet<&str> = HashSet::new();
    for (i, row) in sequence.iter().enumerate() {
        let mut j = i + 1;
        while j < sequence.len() && sequence[j].parent_id.as_deref() == Some(row.id.as_str()) {
            in_block.insert(sequence[j].id.as_str());
            j += 1;
        }
    }
    let pre_order: Vec<String> = sequence
        .iter()
        .filter(|r| {
            r.parent_id.as_deref().is_some_and(|p| {
                !p.is_empty()
                    && p != r.id
                    && present.contains(p)
                    && !in_block.contains(r.id.as_str())
            })
        })
        .map(|r| r.id.clone())
        .collect();

    let max_length = sequence.iter().map(|r| key_of(r).len()).max().unwrap_or(0);

    let in_epoch: Vec<&RankRow> = sequence.iter().filter(|r| bucket_of(r) == epoch).collect();
    let headroom = match (in_epoch.first(), in_epoch.last()) {
        (Some(first), Some(last)) => Some(Headroom {
            head: steps(&key_of(first), false),
            tail: steps(&key_of(last), true),
        }),
        _ => None,
    };

    let mut reasons = Vec::new();
    if !duplicates.is_empty() {
        reasons.push("duplicate");
    }
    if !invalid.is_empty() {
        reasons.push("invalid");
    }
    if !wrong_bucket.is_empty() {
        reasons.push("bucket");
    }
    if !pre_order.is_empty() {
        reasons.push("preOrder");
    }
    if max_length > MAX_LEN_TRIGGER {
        reasons.push("length");
    }
    if headroom
        .as_ref()
        .is_some_and(|h| h.head.min(h.tail) < HEADROOM_TRIGGER_STEPS)
    {
        reasons.push("headroom");
    }
    let rebalance = !reasons.is_empty();
    Assessment {
        duplicates,
        invalid,
        wrong_bucket,
        pre_order,
        max_length,
        headroom,
        reasons,
        rebalance,
    }
}
