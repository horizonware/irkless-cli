//! Rank keys — the value model (contract design.md → Value model; port of
//! `frontend/src/utils/rank/key.ts`).
//!
//! A rank is `<bucket>|<key>`; the key is a fractional base-36 number
//! (`0|hz` = 0.hz). A key of n digits has value int(key) / 36ⁿ. Canonical keys
//! never end in `0` and are never left-padded, so within one bucket string
//! order equals value order. Floor (0) and ceiling (1) are bounds, never keys.

use std::cmp::Ordering;
use std::fmt;

use num_bigint::BigInt;

use super::MAX_RANK_LENGTH;

pub(crate) const BASE: u32 = 36;
const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";

/// A rank bucket: `'0'`, `'1'` or `'2'` — the rank epoch a rank was made in.
pub(crate) type Bucket = char;

/// The contract's refusal codes (`expected.error` in the fixtures).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RankErrorCode {
    InvalidRank,
    EmptyGap,
    BucketMismatch,
    UnknownRow,
}

impl RankErrorCode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::InvalidRank => "invalidRank",
            Self::EmptyGap => "emptyGap",
            Self::BucketMismatch => "bucketMismatch",
            Self::UnknownRow => "unknownRow",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RankError {
    pub code: RankErrorCode,
    pub message: String,
}

impl RankError {
    pub(crate) fn new(code: RankErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for RankError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for RankError {}

pub(crate) type RankResult<T> = Result<T, RankError>;

/// A parsed, canonical rank.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedRank {
    pub bucket: Bucket,
    pub key: String,
}

pub(crate) fn is_bucket(c: char) -> bool {
    matches!(c, '0' | '1' | '2')
}

/// Strip the insignificant trailing zeros of a key part.
pub(crate) fn strip_trailing_zeros(key: &str) -> &str {
    key.trim_end_matches('0')
}

/// Borrowed canonical view of a rank: `(bucket, key)` with trailing zeros
/// stripped, or `None` when it is not a rank. Allocation-free — the hot path
/// of every display sort.
pub(crate) fn canonical_view(rank: &str) -> Option<(Bucket, &str)> {
    let bytes = rank.as_bytes();
    if bytes.len() < 3 || bytes[1] != b'|' {
        return None;
    }
    let bucket = bytes[0] as char;
    if !is_bucket(bucket) {
        return None;
    }
    let key = &rank[2..];
    if !key
        .bytes()
        .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
    {
        return None;
    }
    let key = strip_trailing_zeros(key);
    if key.is_empty() || key.len() + 2 > MAX_RANK_LENGTH {
        return None;
    }
    Some((bucket, key))
}

/// Canonical form of a rank, or `None` when it is not a rank: no bucket, a
/// bucket outside 0–2, a character outside `0-9a-z`, an empty (or all-zero)
/// key, or longer than [`MAX_RANK_LENGTH`].
pub(crate) fn canonicalise(rank: &str) -> Option<String> {
    canonical_view(rank).map(|(bucket, key)| format_rank(bucket, key))
}

/// True when `rank` is already a canonical, storable rank.
#[cfg(test)]
pub(crate) fn is_canonical_rank(rank: &str) -> bool {
    canonical_view(rank).is_some_and(|(_, key)| key.len() + 2 == rank.len())
}

/// Parse a rank (canonicalising it); refuses with `invalidRank`.
pub(crate) fn parse_rank(rank: &str) -> RankResult<ParsedRank> {
    canonical_view(rank)
        .map(|(bucket, key)| ParsedRank {
            bucket,
            key: key.to_string(),
        })
        .ok_or_else(|| RankError::new(RankErrorCode::InvalidRank, format!("Not a rank: {rank:?}")))
}

pub(crate) fn format_rank(bucket: Bucket, key: &str) -> String {
    format!("{bucket}|{key}")
}

/// Value comparison of two key parts (right-padded with `0`).
pub(crate) fn compare_keys(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let width = a.len().max(b.len());
    for i in 0..width {
        let ca = a.get(i).copied().unwrap_or(b'0');
        let cb = b.get(i).copied().unwrap_or(b'0');
        match ca.cmp(&cb) {
            Ordering::Equal => continue,
            other => return other,
        }
    }
    Ordering::Equal
}

/// Compare two ranks: bucket first, then key value. Accepts non-canonical
/// input (`0|hz` equals `0|hz0`); refuses an invalid rank.
pub(crate) fn compare_ranks(a: &str, b: &str) -> RankResult<Ordering> {
    let pa = canonical_view(a)
        .ok_or_else(|| RankError::new(RankErrorCode::InvalidRank, format!("Not a rank: {a:?}")))?;
    let pb = canonical_view(b)
        .ok_or_else(|| RankError::new(RankErrorCode::InvalidRank, format!("Not a rank: {b:?}")))?;
    Ok(compare_views(pa, pb))
}

/// Compare two ranks already known to be valid (sequence members).
/// Panics on an invalid rank — a caller bug.
pub(crate) fn compare_valid(a: &str, b: &str) -> Ordering {
    compare_ranks(a, b).expect("sequence ranks are valid")
}

pub(crate) fn compare_views(a: (Bucket, &str), b: (Bucket, &str)) -> Ordering {
    a.0.cmp(&b.0).then_with(|| compare_keys(a.1, b.1))
}

pub(crate) fn pow36(exponent: usize) -> BigInt {
    BigInt::from(BASE).pow(exponent as u32)
}

/// Integer value of a key at precision p (p ≥ key length): int(key·36^(p−n)).
pub(crate) fn key_to_units(key: &str, precision: usize) -> BigInt {
    assert!(
        key.len() <= precision,
        "key {key} longer than precision {precision}"
    );
    let mut units = BigInt::ZERO;
    for b in key
        .bytes()
        .chain(std::iter::repeat_n(b'0', precision - key.len()))
    {
        let digit = DIGITS.iter().position(|&d| d == b).unwrap_or(0) as u32;
        units = units * BASE + digit;
    }
    units
}

/// Canonical key for 0 < units < 36^p at precision p.
pub(crate) fn units_to_key(units: &BigInt, precision: usize) -> String {
    assert!(
        *units > BigInt::ZERO && *units < pow36(precision),
        "units {units} outside (0, 36^{precision})"
    );
    let base = BigInt::from(BASE);
    let mut digits = vec![b'0'; precision];
    let mut rest = units.clone();
    for slot in digits.iter_mut().rev() {
        let digit: u32 = (&rest % &base).try_into().expect("base-36 digit");
        *slot = DIGITS[digit as usize];
        rest /= &base;
    }
    let key = String::from_utf8(digits).expect("ascii digits");
    strip_trailing_zeros(&key).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_round_trip() {
        assert_eq!(key_to_units("hz", 2), BigInt::from(17 * 36 + 35));
        assert_eq!(units_to_key(&BigInt::from(17 * 36 + 35), 2), "hz");
        assert_eq!(units_to_key(&key_to_units("i", 5), 5), "i");
        assert_eq!(key_to_units("0i", 2), BigInt::from(18));
    }

    #[test]
    fn canonical_rank_detection() {
        assert!(is_canonical_rank("0|hz"));
        assert!(!is_canonical_rank("0|hz0"));
        assert!(!is_canonical_rank("hz"));
        assert!(!is_canonical_rank("0|"));
    }
}
