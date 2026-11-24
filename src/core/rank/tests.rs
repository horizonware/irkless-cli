//! Port-level tests beyond the shared fixtures: splay properties (the
//! fixtures run with the splay OFF, so every port proves its own splay) and
//! the still-valid regression tests of the superseded `060fe88`
//! (`bug/lexorank-global-ranks`): value compare, equal-bounds safety,
//! hidden-row tightening, strictly increasing sequences.

use std::cmp::Ordering;

use num_bigint::BigInt;

use super::gap::{RankRow, Slot, resolve_gap, sequence_of, slot_gap};
use super::generate::{GapKind, Layout, RankRng, generate_in_gap, generate_ranks};
use super::guard::{RankWrite, guard_ranks};
use super::key::{compare_ranks, is_canonical_rank, key_to_units, parse_rank};
use super::service::{self, Splay};

/// Deterministic splay source (64-bit LCG → 53-bit fraction).
struct Lcg(u64);

impl RankRng for Lcg {
    fn next_f64(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / 9_007_199_254_740_992.0
    }
}

/// Constant splay source.
struct Fixed(f64);

impl RankRng for Fixed {
    fn next_f64(&mut self) -> f64 {
        self.0
    }
}

fn cmp(a: &str, b: &str) -> Ordering {
    compare_ranks(a, b).expect("valid ranks")
}

fn rows(ranks: &[&str]) -> Vec<RankRow> {
    ranks
        .iter()
        .enumerate()
        .map(|(i, rank)| RankRow::new(format!("r{i}"), Some(rank)))
        .collect()
}

fn key(rank: &str) -> String {
    parse_rank(rank).expect("rank").key
}

// ─── splay properties ───────────────────────────────────────────────────────

/// Gaps covering closed / tail / head / empty, narrow and wide, short and long.
const GAPS: &[(Option<&str>, Option<&str>)] = &[
    (Some("0|h"), Some("0|i")),
    (Some("0|1"), Some("0|z")),
    (Some("0|hz"), Some("0|hz1")),
    (Some("0|hz0000001"), Some("0|hz0000002")),
    (Some("0|a0z"), Some("0|zz")),
    (Some("0|i"), None),
    (Some("0|abcdefghij"), None),
    (None, Some("0|h")),
    (None, Some("0|1")),
    (None, None),
    (Some("0|zzzzz"), None),
    (None, Some("0|0001")),
];

#[test]
fn splayed_ranks_stay_inside_the_gap_within_five_percent_of_the_share() {
    let mut rng = Lcg(42);
    for &(lo, hi) in GAPS {
        for n in [1usize, 2, 5] {
            let layout = Layout::of(lo.map(key).as_deref(), hi.map(key).as_deref(), n);
            for _ in 0..200 {
                let result = generate_ranks(lo, hi, n, '0', Some(&mut rng)).expect("gap");
                let mut previous = lo.map(str::to_string);
                for (i, rank) in result.ranks.iter().enumerate() {
                    assert!(is_canonical_rank(rank), "{rank} canonical");
                    // Inside the gap, strictly increasing.
                    if let Some(prev) = &previous {
                        assert_eq!(cmp(prev, rank), Ordering::Less, "{prev} < {rank}");
                    }
                    if let Some(hi) = hi {
                        assert_eq!(cmp(rank, hi), Ordering::Less, "{rank} < {hi}");
                    }
                    // Within ±⌊5 % of the share⌋ of the deterministic point.
                    let units = key_to_units(&key(rank), layout.precision);
                    let offset: BigInt = units - layout.point(i + 1);
                    assert!(
                        offset <= layout.half && offset >= -layout.half.clone(),
                        "{rank}: offset {offset} outside ±{} ({lo:?}, {hi:?}, n={n})",
                        layout.half
                    );
                    previous = Some(rank.clone());
                }
            }
        }
    }
}

#[test]
fn splay_precision_is_the_lowest_giving_a_half_window_of_eighteen_units() {
    for &(lo, hi) in GAPS {
        for n in [1usize, 3, 7] {
            let (lo_key, hi_key) = (lo.map(key), hi.map(key));
            let layout = Layout::of(lo_key.as_deref(), hi_key.as_deref(), n);
            assert!(layout.half >= BigInt::from(18), "{lo:?}..{hi:?}: half ≥ 18");
            let floor = lo_key
                .as_ref()
                .map_or(0, String::len)
                .max(hi_key.as_ref().map_or(0, String::len))
                .max(1);
            assert!(layout.precision >= floor, "precision ≥ the longer bound");
            if layout.precision > floor {
                let (_, _, share) = Layout::share_at(
                    layout.kind,
                    lo_key.as_deref(),
                    hi_key.as_deref(),
                    n,
                    layout.precision - 1,
                );
                let half: BigInt = share * 5u32 / 100u32;
                assert!(
                    half < BigInt::from(18),
                    "{lo:?}..{hi:?} n={n}: precision {} is not the lowest",
                    layout.precision
                );
            }
        }
    }
}

#[test]
fn splay_is_deterministic_with_an_injected_source() {
    for &(lo, hi) in GAPS {
        let a = generate_ranks(lo, hi, 3, '0', Some(&mut Lcg(7))).expect("gap");
        let b = generate_ranks(lo, hi, 3, '0', Some(&mut Lcg(7))).expect("gap");
        assert_eq!(a, b, "same source, same ranks");
    }
    // The extremes of the source hit the edges of the window exactly.
    let layout = Layout::of(Some("h"), Some("i"), 1);
    let low = generate_ranks(Some("0|h"), Some("0|i"), 1, '0', Some(&mut Fixed(0.0))).unwrap();
    let high = generate_ranks(
        Some("0|h"),
        Some("0|i"),
        1,
        '0',
        Some(&mut Fixed(0.999_999_999_999)),
    )
    .unwrap();
    let units = |r: &str| key_to_units(&key(r), layout.precision);
    assert_eq!(units(&low.ranks[0]), layout.point(1) - &layout.half);
    assert_eq!(units(&high.ranks[0]), layout.point(1) + &layout.half);
    // Splay off is the plain midpoint.
    assert_eq!(
        generate_ranks(Some("0|h"), Some("0|i"), 1, '0', None)
            .unwrap()
            .ranks,
        vec!["0|hi"]
    );
}

#[test]
fn service_splay_is_injectable_per_thread() {
    service::set_splay(Splay::Off);
    let rows = rows(&["0|i"]);
    assert_eq!(service::ranks_for_append(&rows, 1), vec!["0|i000i"]);
    service::set_splay(Splay::Custom(Box::new(Fixed(0.0))));
    let low = service::ranks_for_append(&rows, 1).remove(0);
    assert_eq!(cmp(&low, "0|i000i"), Ordering::Less, "{low} splayed low");
    assert_eq!(cmp(&low, "0|i"), Ordering::Greater);
    service::set_splay(Splay::System);
    let random = service::ranks_for_append(&rows, 1).remove(0);
    assert_eq!(cmp(&random, "0|i"), Ordering::Greater);
    assert_eq!(cmp(&random, "0|i001"), Ordering::Less, "within one STEP");
}

// ─── ported from 060fe88 (still valid under the contract) ───────────────────

const DUPES: [&str; 6] = [
    "0|hz",
    "0|hz0",
    "0|hz00",
    "0|hz000",
    "0|hz0000",
    "0|hz00000",
];

#[test]
fn trailing_zeros_are_the_same_value() {
    for d in DUPES {
        assert_eq!(cmp("0|hz", d), Ordering::Equal, "{d} equals 0|hz");
    }
}

#[test]
fn compare_orders_by_value_not_string() {
    assert!("0|hz0" > "0|hz", "string compare disagrees…");
    assert_eq!(
        cmp("0|hz0", "0|hz"),
        Ordering::Equal,
        "…value compare does not"
    );
    assert_eq!(cmp("0|hz", "0|i0"), Ordering::Less);
    assert_eq!(cmp("0|i0", "0|hz"), Ordering::Greater);
    // Contract change vs 060fe88: a one-character key is NOT left-padded.
    assert_eq!(cmp("0|i", "0|0i"), Ordering::Greater);
}

#[test]
fn equal_bounds_are_refused_instead_of_hanging() {
    for d in DUPES {
        let err = generate_ranks(Some("0|hz"), Some(d), 1, '0', None).unwrap_err();
        assert_eq!(err.code.as_str(), "emptyGap", "(0|hz, {d})");
    }
    let err = generate_ranks(Some("0|hz"), Some("0|hz000"), 5, '0', None).unwrap_err();
    assert_eq!(err.code.as_str(), "emptyGap");
}

#[test]
fn drop_between_two_duplicates_lands_in_the_real_global_gap() {
    let set = rows(&["0|hz", "0|hz0", "0|hzzzyw", "0|i"]);
    let gap = resolve_gap(Some("0|hz"), Some("0|hz0"), &set, &[]).unwrap();
    assert_eq!(gap.lo.as_deref(), Some("0|hz"));
    assert_eq!(gap.hi.as_deref(), Some("0|hzzzyw"));
    let rank = generate_in_gap(&gap, 1, '0', None).unwrap().ranks.remove(0);
    assert_eq!(cmp(&rank, "0|hz"), Ordering::Greater);
    assert_eq!(cmp(&rank, "0|hzzzyw"), Ordering::Less);
}

#[test]
fn repeated_drops_between_duplicates_never_duplicate_and_stay_short() {
    let mut set = rows(&["0|hz", "0|hz0", "0|zz"]);
    let mut seen: Vec<String> = Vec::new();
    for i in 0..8 {
        let gap = resolve_gap(Some("0|hz"), Some("0|hz0"), &set, &[]).unwrap();
        let rank = generate_in_gap(&gap, 1, '0', None).unwrap().ranks.remove(0);
        assert!(
            !seen.iter().any(|r| cmp(r, &rank) == Ordering::Equal),
            "duplicate rank emitted: {rank}"
        );
        assert!(key(&rank).len() <= 8, "key grew without bound: {rank}");
        seen.push(rank.clone());
        set.push(RankRow::new(format!("d{i}"), Some(&rank)));
    }
}

#[test]
fn a_filtered_view_gap_is_tightened_to_the_hidden_global_neighbour() {
    let set = rows(&["0|0a", "0|0m", "0|0z"]);
    let gap = resolve_gap(Some("0|0a"), Some("0|0z"), &set, &[]).unwrap();
    let rank = generate_in_gap(&gap, 1, '0', None).unwrap().ranks.remove(0);
    assert_eq!(cmp(&rank, "0|0a"), Ordering::Greater);
    assert_eq!(
        cmp(&rank, "0|0m"),
        Ordering::Less,
        "{rank} below hidden 0|0m"
    );
}

#[test]
fn an_empty_group_appends_after_the_global_last_and_seeds_only_when_empty() {
    let set = rows(&["0|0a", "0|0m", "0|0z"]);
    let gap = resolve_gap(None, None, &set, &[]).unwrap();
    assert_eq!(gap.kind, GapKind::Tail);
    let rank = generate_in_gap(&gap, 1, '0', None).unwrap().ranks.remove(0);
    assert_eq!(cmp(&rank, "0|0z"), Ordering::Greater);
    assert_ne!(rank, "0|hz", "no reseeding while anything is ranked");
    let empty = resolve_gap(None, None, &[], &[]).unwrap();
    assert_eq!(
        generate_in_gap(&empty, 1, '0', None).unwrap().ranks,
        vec!["0|hz"]
    );
}

#[test]
fn appending_after_the_last_sibling_stays_below_the_next_global_rank() {
    let set = rows(&["0|0a", "0|0b", "0|0z"]);
    let gap = slot_gap(
        &Slot::Root {
            before_id: Some("r1".into()),
            after_id: None,
        },
        &set,
        &[],
    )
    .unwrap();
    let rank = generate_in_gap(&gap, 1, '0', None).unwrap().ranks.remove(0);
    assert_eq!(cmp(&rank, "0|0b"), Ordering::Greater);
    assert_eq!(cmp(&rank, "0|0z"), Ordering::Less, "not in the next list");
}

#[test]
fn n_ranks_in_one_gap_are_strictly_increasing_and_inside() {
    let ranks = generate_ranks(Some("0|0a"), Some("0|0z"), 10, '0', None)
        .unwrap()
        .ranks;
    let mut prev = "0|0a".to_string();
    for rank in ranks {
        assert_eq!(cmp(&rank, &prev), Ordering::Greater, "{rank} > {prev}");
        assert_eq!(cmp(&rank, "0|0z"), Ordering::Less);
        prev = rank;
    }
}

#[test]
fn inverted_visible_bounds_fall_back_to_the_next_distinct_rank() {
    let set = rows(&["0|0a", "0|0m", "0|0z"]);
    let gap = resolve_gap(Some("0|0m"), Some("0|0b"), &set, &[]).unwrap();
    assert_eq!(gap.lo.as_deref(), Some("0|0m"));
    assert_eq!(gap.hi.as_deref(), Some("0|0z"));
}

#[test]
fn insert_at_the_top_stays_below_the_first_global_rank() {
    let set = rows(&["0|0m", "0|0z"]);
    let gap = resolve_gap(None, Some("0|0m"), &set, &[]).unwrap();
    assert_eq!(gap.kind, GapKind::Head);
    let rank = generate_in_gap(&gap, 1, '0', None).unwrap().ranks.remove(0);
    assert_eq!(cmp(&rank, "0|0m"), Ordering::Less);
}

#[test]
fn sequences_drop_unranked_rows_and_sort_by_value() {
    let set = vec![
        RankRow::new("a", Some("0|0z")),
        RankRow::new("b", None),
        RankRow::new("c", Some("")),
        RankRow::new("d", Some("0|0a")),
        RankRow::new("e", Some("0|hz0")),
    ];
    let ranks: Vec<String> = sequence_of(&set, &[])
        .into_iter()
        .filter_map(|r| r.rank)
        .collect();
    assert_eq!(ranks, vec!["0|0a", "0|0z", "0|hz"]);
}

#[test]
fn batch_guard_separates_colliding_writes() {
    let guarded = guard_ranks(
        &[
            RankWrite {
                id: "x".into(),
                rank: "0|k".into(),
            },
            RankWrite {
                id: "y".into(),
                rank: "0|k".into(),
            },
        ],
        &rows(&["0|a", "0|z"]),
        None,
    )
    .unwrap();
    assert_eq!(guarded[0].rank, "0|k");
    assert_eq!(cmp(&guarded[1].rank, "0|k"), Ordering::Greater);
    assert_eq!(cmp(&guarded[1].rank, "0|z"), Ordering::Less);
}
