//! Rank epoch (spec "Rank Epoch", "Client Epoch Resync"): the bucket all of a
//! user's ranks live in, reported on every sync status reply as
//! `X-Irkless-Rank-Epoch`. When it moves (a server rebalance), the CLI stops
//! generating ranks, pushes every pending change, loads a full snapshot
//! (rows with unpushed changes kept), remembers the epoch and resumes.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::key::{Bucket, canonical_view, is_bucket};

/// The `X-Irkless-Rank-Epoch` value as a bucket, or `None` when absent / not an epoch.
pub(crate) fn parse_rank_epoch(value: &str) -> Option<Bucket> {
    let mut chars = value.trim().chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if is_bucket(c) => Some(c),
        _ => None,
    }
}

/// The bucket of a stored rank, or `None` when it is not a valid rank.
pub(crate) fn rank_bucket_of(rank: Option<&str>) -> Option<Bucket> {
    rank.and_then(canonical_view).map(|(bucket, _)| bucket)
}

/// Resync gate shared by the sync service (which holds it during a rank
/// epoch resync) and the TUI (whose rank-writing actions refuse while it is
/// held — a rank computed now would be computed against a set about to be
/// replaced). Cloning shares the gate.
#[derive(Debug, Clone, Default)]
pub(crate) struct RankGate(Arc<AtomicBool>);

impl RankGate {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// True while a resync holds the gate.
    pub(crate) fn is_frozen(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Freeze rank generation until the returned guard drops. `None` when a
    /// resync already holds it.
    pub(crate) fn freeze(&self) -> Option<RankFreeze> {
        self.0
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| RankFreeze(self.0.clone()))
    }
}

/// Holds a [`RankGate`] frozen; releases it on drop (also on an early return
/// or error inside the resync).
#[derive(Debug)]
pub(crate) struct RankFreeze(Arc<AtomicBool>);

impl Drop for RankFreeze {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_bucket_epochs() {
        assert_eq!(parse_rank_epoch("1"), Some('1'));
        assert_eq!(parse_rank_epoch(" 2 "), Some('2'));
        assert_eq!(parse_rank_epoch("3"), None);
        assert_eq!(parse_rank_epoch("10"), None);
        assert_eq!(parse_rank_epoch(""), None);
    }

    #[test]
    fn bucket_of_a_rank() {
        assert_eq!(rank_bucket_of(Some("1|hz")), Some('1'));
        assert_eq!(rank_bucket_of(Some("hz")), None);
        assert_eq!(rank_bucket_of(None), None);
    }

    #[test]
    fn gate_freezes_once_and_releases_on_drop() {
        let gate = RankGate::new();
        let shared = gate.clone();
        let freeze = gate.freeze().expect("first freeze");
        assert!(shared.is_frozen());
        assert!(gate.freeze().is_none(), "a resync already holds it");
        drop(freeze);
        assert!(!shared.is_frozen());
    }
}
