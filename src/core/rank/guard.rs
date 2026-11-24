//! Client rank write guard (spec "Client Rank Write Guard"; port of
//! `frontend/src/utils/rank/guard.ts`): canonicalise and de-duplicate every
//! rank against the whole local sequence before storing.

use std::collections::HashMap;

use super::gap::{RankRow, next_distinct_after, sequence_of};
use super::generate::{RankRng, generate_ranks};
use super::key::{RankError, RankErrorCode, RankResult, canonicalise, compare_valid};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RankWrite {
    pub id: String,
    pub rank: String,
}

/// Guard a batch of rank writes, in order. A rank equal in value to another
/// row's (hidden rows and earlier writes of the batch included; the row's own
/// previous rank excluded) is re-resolved into the gap between that rank and
/// the next distinct one. Refuses an invalid rank — that is a caller bug.
pub(crate) fn guard_ranks(
    writes: &[RankWrite],
    rows: &[RankRow],
    mut splay: Option<&mut (dyn RankRng + '_)>,
) -> RankResult<Vec<RankWrite>> {
    let mut working: HashMap<String, RankRow> =
        rows.iter().map(|r| (r.id.clone(), r.clone())).collect();
    let mut guarded = Vec::with_capacity(writes.len());
    for write in writes {
        let mut rank = canonicalise(&write.rank).ok_or_else(|| {
            RankError::new(
                RankErrorCode::InvalidRank,
                format!("Not a rank: {:?}", write.rank),
            )
        })?;
        let pool: Vec<RankRow> = working.values().cloned().collect();
        let others = sequence_of(&pool, std::slice::from_ref(&write.id));
        if others
            .iter()
            .any(|r| compare_valid(r.rank.as_deref().unwrap_or_default(), &rank).is_eq())
        {
            let next = next_distinct_after(&others, &rank);
            let lo = rank.clone();
            rank = generate_ranks(Some(&lo), next.as_deref(), 1, '0', splay.as_deref_mut())?
                .ranks
                .remove(0);
        }
        let entry = working.entry(write.id.clone()).or_insert_with(|| RankRow {
            id: write.id.clone(),
            ..RankRow::default()
        });
        entry.rank = Some(rank.clone());
        guarded.push(RankWrite {
            id: write.id.clone(),
            rank,
        });
    }
    Ok(guarded)
}
