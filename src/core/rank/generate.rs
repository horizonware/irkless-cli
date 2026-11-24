//! Rank generation (contract design.md → Generation; spec "Open-Ended Gaps",
//! "Rank Generation With Splay"; port of `frontend/src/utils/rank/generate.ts`).
//! Integer arithmetic only — every port produces the same keys with the splay
//! off.

use num_bigint::BigInt;

use super::key::{
    Bucket, RankError, RankErrorCode, RankResult, compare_keys, format_rank, key_to_units,
    parse_rank, pow36, units_to_key,
};
use super::{CENTRE_KEY, MIN_HALF_WINDOW, SPLAY_PERCENT, STEP_DIGITS};

/// Injectable splay source: a uniform number in `[0, 1)` per generated rank.
/// Generation takes `Option<&mut (dyn RankRng + '_)>` — `None` is the splay OFF
/// (deterministic midpoints, fixture mode).
pub(crate) trait RankRng {
    fn next_f64(&mut self) -> f64;
}

/// Default splay source: 53 bits of OS randomness per draw (via `uuid` v4).
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct SystemRng;

impl RankRng for SystemRng {
    fn next_f64(&mut self) -> f64 {
        let bits = uuid::Uuid::new_v4().as_u128() >> 75; // 53 random bits
        bits as f64 / SCALE
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GapKind {
    Closed,
    Tail,
    Head,
    Empty,
}

#[cfg(test)]
impl GapKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Tail => "tail",
            Self::Head => "head",
            Self::Empty => "empty",
        }
    }
}

/// A gap of the sequence: open sides are `None` (tail: hi; head: lo; empty: both).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Gap {
    pub kind: GapKind,
    pub lo: Option<String>,
    pub hi: Option<String>,
}

impl Gap {
    pub(crate) fn new(lo: Option<String>, hi: Option<String>) -> Self {
        Self {
            kind: gap_kind(lo.as_deref(), hi.as_deref()),
            lo,
            hi,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GenerateResult {
    pub ranks: Vec<String>,
    /// A tail/head gap passed the end of the key space and was clamped: the
    /// server's assessment will rebalance the user.
    pub clamped: bool,
}

/// Guard against a runaway precision loop; far beyond any storable key.
const MAX_PRECISION: usize = 512;
const SCALE: f64 = 9_007_199_254_740_992.0; // 2^53
const SCALE_BITS: usize = 53;

pub(crate) fn gap_kind(lo: Option<&str>, hi: Option<&str>) -> GapKind {
    match (lo, hi) {
        (Some(_), Some(_)) => GapKind::Closed,
        (Some(_), None) => GapKind::Tail,
        (None, Some(_)) => GapKind::Head,
        (None, None) => GapKind::Empty,
    }
}

/// One STEP (36⁻⁴) in units at precision p; 0 when p < 4 (not representable).
fn step_units(precision: usize) -> BigInt {
    if precision >= STEP_DIGITS {
        pow36(precision - STEP_DIGITS)
    } else {
        BigInt::ZERO
    }
}

/// Uniform integer offset in `[−half, +half]` from a `[0, 1)` source:
/// `((2h+1) · ⌊r·2⁵³⌋) >> 53 − h`.
fn splay_offset(half: &BigInt, rng: &mut dyn RankRng) -> BigInt {
    if *half == BigInt::ZERO {
        return BigInt::ZERO;
    }
    let span: BigInt = half * 2u32 + 1u32;
    let r = rng.next_f64().clamp(0.0, 1.0);
    let k = BigInt::from((r * SCALE).floor() as u64);
    let offset: BigInt = (&span * k) >> SCALE_BITS;
    let offset = if offset >= span { &span - 1u32 } else { offset };
    offset - half
}

/// Generate `n` ranks, in order, strictly inside the gap `(lo, hi)`.
/// `lo` `None` = open head, `hi` `None` = open tail, both `None` = the empty
/// sequence (centred on `hz` in `bucket`). Refuses a zero-width or inverted
/// gap (`emptyGap`) and bounds in different buckets (`bucketMismatch`).
pub(crate) fn generate_ranks(
    lo: Option<&str>,
    hi: Option<&str>,
    n: usize,
    bucket: Bucket,
    mut splay: Option<&mut (dyn RankRng + '_)>,
) -> RankResult<GenerateResult> {
    assert!(n >= 1, "cannot generate {n} ranks");
    let p_lo = lo.map(parse_rank).transpose()?;
    let p_hi = hi.map(parse_rank).transpose()?;
    if let (Some(a), Some(b)) = (&p_lo, &p_hi) {
        if a.bucket != b.bucket {
            return Err(RankError::new(
                RankErrorCode::BucketMismatch,
                format!("Bounds in different buckets: {a:?}, {b:?}"),
            ));
        }
        if compare_keys(&a.key, &b.key).is_ge() {
            return Err(RankError::new(
                RankErrorCode::EmptyGap,
                format!("No gap between {a:?} and {b:?}"),
            ));
        }
    }
    let bucket = p_lo
        .as_ref()
        .or(p_hi.as_ref())
        .map(|p| p.bucket)
        .unwrap_or(bucket);
    let layout = Layout::of(
        p_lo.as_ref().map(|p| p.key.as_str()),
        p_hi.as_ref().map(|p| p.key.as_str()),
        n,
    );

    // Steps 4–6 — n evenly spaced points, each with its own offset.
    let mut ranks = Vec::with_capacity(n);
    for i in 1..=n {
        let offset = match splay.as_deref_mut() {
            Some(rng) => splay_offset(&layout.half, rng),
            None => BigInt::ZERO,
        };
        let units = layout.point(i) + offset;
        ranks.push(format_rank(bucket, &units_to_key(&units, layout.precision)));
    }
    Ok(GenerateResult {
        ranks,
        clamped: layout.clamped,
    })
}

/// Steps 2–3 of generation: the (possibly clamped) gap kind, the precision
/// and the per-point share, in units at that precision.
#[derive(Debug, Clone)]
pub(crate) struct Layout {
    pub kind: GapKind,
    pub clamped: bool,
    pub n: usize,
    pub precision: usize,
    pub lo_units: BigInt,
    pub hi_units: BigInt,
    pub share: BigInt,
    /// ⌊share · 5 / 100⌋ — the splay half-window.
    pub half: BigInt,
}

impl Layout {
    /// Layout for `n` points between two canonical key parts (`None` = open).
    pub(crate) fn of(lo_key: Option<&str>, hi_key: Option<&str>, n: usize) -> Self {
        let lo_len = lo_key.map_or(0, str::len);
        let hi_len = hi_key.map_or(0, str::len);

        // Step 2 — open sides; clamp a tail/head that passes the end of the space.
        let mut kind = gap_kind(lo_key, hi_key);
        let mut clamped = false;
        let exact = lo_len.max(hi_len).max(STEP_DIGITS);
        let n_steps: BigInt = step_units(exact) * n;
        match (kind, lo_key, hi_key) {
            (GapKind::Tail, Some(lo), _) if key_to_units(lo, exact) + &n_steps > pow36(exact) => {
                kind = GapKind::Closed; // (lo, ceiling)
                clamped = true;
            }
            (GapKind::Head, _, Some(hi)) if key_to_units(hi, exact) - &n_steps < BigInt::ZERO => {
                kind = GapKind::Closed; // (floor, hi)
                clamped = true;
            }
            _ => {}
        }

        // Step 3 — lowest precision (≥ the longer bound) whose splay
        // half-width reaches 18 units.
        let mut precision = lo_len.max(hi_len).max(1);
        loop {
            let (lo_units, hi_units, share) = Self::share_at(kind, lo_key, hi_key, n, precision);
            let half: BigInt = (&share * SPLAY_PERCENT) / 100u32;
            if half >= BigInt::from(MIN_HALF_WINDOW) {
                return Self {
                    kind,
                    clamped,
                    n,
                    precision,
                    lo_units,
                    hi_units,
                    share,
                    half,
                };
            }
            precision += 1;
            assert!(precision <= MAX_PRECISION, "rank precision limit exceeded");
        }
    }

    /// `(lo, hi, share)` in units at `precision` for a (clamped) gap kind.
    pub(crate) fn share_at(
        kind: GapKind,
        lo_key: Option<&str>,
        hi_key: Option<&str>,
        n: usize,
        precision: usize,
    ) -> (BigInt, BigInt, BigInt) {
        let big_n = BigInt::from(n);
        let step = step_units(precision);
        match kind {
            GapKind::Closed => {
                let lo_u = lo_key.map_or(BigInt::ZERO, |k| key_to_units(k, precision));
                let hi_u = hi_key.map_or_else(|| pow36(precision), |k| key_to_units(k, precision));
                let share = (&hi_u - &lo_u) / (&big_n + 1u32);
                (lo_u, hi_u, share)
            }
            GapKind::Empty => {
                let centre = if precision >= CENTRE_KEY.len() {
                    key_to_units(CENTRE_KEY, precision)
                } else {
                    BigInt::ZERO
                };
                let lo_u = &centre - &step;
                let hi_u = &centre + &step;
                let share = if step == BigInt::ZERO {
                    BigInt::ZERO
                } else {
                    (&hi_u - &lo_u) / (&big_n + 1u32)
                };
                (lo_u, hi_u, share)
            }
            GapKind::Tail => (
                key_to_units(lo_key.expect("tail has lo"), precision),
                BigInt::ZERO,
                step,
            ),
            GapKind::Head => (
                BigInt::ZERO,
                key_to_units(hi_key.expect("head has hi"), precision),
                step,
            ),
        }
    }

    /// Deterministic point `i` (1…n), before any splay offset.
    pub(crate) fn point(&self, i: usize) -> BigInt {
        let i_big = BigInt::from(i);
        let big_n = BigInt::from(self.n);
        match self.kind {
            GapKind::Tail => &self.lo_units + (&i_big - 1u32) * &self.share + &self.share / 2u32,
            GapKind::Head => &self.hi_units - (&big_n - &i_big) * &self.share - &self.share / 2u32,
            GapKind::Closed | GapKind::Empty => &self.lo_units + &i_big * &self.share,
        }
    }
}

/// Generate `n` ranks inside a resolved [`Gap`].
pub(crate) fn generate_in_gap(
    gap: &Gap,
    n: usize,
    bucket: Bucket,
    splay: Option<&mut (dyn RankRng + '_)>,
) -> RankResult<GenerateResult> {
    generate_ranks(gap.lo.as_deref(), gap.hi.as_deref(), n, bucket, splay)
}
