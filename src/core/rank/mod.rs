//! Rank ordering — the CLI port of the shared `rank-ordering` contract
//! (normative spec `app/openspec/specs/rank-ordering/spec.md`; reference
//! implementation `frontend/src/utils/rank/`; change
//! `update-cli-rank-contract`).
//!
//! Layers:
//! - pure contract port: [`key`], [`generate`], [`gap`], [`carry`], [`guard`]
//!   (plus the test-only [`rebalance`] / [`assess`] used by the conformance
//!   suite — the CLI never rebalances, that is server-only);
//! - the CLI adapter: [`sets`] (entities → contract rows, the display-order
//!   comparator), [`service`] (slot → ranks against a WHOLE rank set, parent
//!   carry, write guard, splay injection) and [`epoch`] (the
//!   `X-Irkless-Rank-Epoch` header and the resync gate).
//!
//! Every rank the CLI writes comes from [`service`]; every manual-order sort
//! goes through [`sets::compare_by_rank`]. The contract in brief: canonical key
//! `^[012]\|[0-9a-z]*[1-9a-z]$`; gaps resolve against the whole sequence;
//! open tail/head step 1/36⁴; `0|hz` only for an empty sequence; ±5 % splay;
//! subtask pre-order; parent moves carry subtasks; tie-break rank → createdAt
//! → id; status/date/project/area changes never write rank.

pub(crate) mod carry;
pub(crate) mod epoch;
pub(crate) mod gap;
pub(crate) mod generate;
pub(crate) mod guard;
pub(crate) mod key;
pub(crate) mod service;
pub(crate) mod sets;

#[cfg(test)]
pub(crate) mod assess;
#[cfg(test)]
mod conformance;
#[cfg(test)]
pub(crate) mod rebalance;
#[cfg(test)]
mod tests;

/// Longest stored rank string (bucket + `|` + key); DB column width.
pub(crate) const MAX_RANK_LENGTH: usize = 255;

/// STEP = 36⁻⁴ of the key space: the tail/head gap width.
pub(crate) const STEP_DIGITS: usize = 4;

/// `REBALANCE_GAP` = 36⁻³: spacing between consecutive rows after a rebalance.
#[cfg(test)]
pub(crate) const REBALANCE_GAP_DIGITS: usize = 3;

/// Splay: offset of at most this percentage of the gap (share) width.
pub(crate) const SPLAY_PERCENT: u32 = 5;

/// ⌊SPLAY·gap⌋ must reach this many units at the chosen precision (≥ 37 candidates).
pub(crate) const MIN_HALF_WINDOW: u32 = 18;

/// Empty-sequence centre and rebalance centre (key part; bucket = epoch).
pub(crate) const CENTRE_KEY: &str = "hz";

/// Assessment trigger: key part longer than this.
#[cfg(test)]
pub(crate) const MAX_LEN_TRIGGER: usize = 32;

/// Assessment trigger: fewer than this many STEPs left before either end.
#[cfg(test)]
pub(crate) const HEADROOM_TRIGGER_STEPS: u64 = 1000;

/// Sync-status response header carrying the user's rank epoch.
pub(crate) const RANK_EPOCH_HEADER: &str = "x-irkless-rank-epoch";

pub(crate) use gap::{RankRow, Slot};
pub(crate) use sets::compare_by_rank;
