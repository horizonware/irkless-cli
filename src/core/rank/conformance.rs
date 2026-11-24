//! Shared LexoRank conformance suite (spec "Shared Rank Conformance
//! Fixtures"; design.md → Fixture format). Runs every case of every vendored
//! fixture file through the CLI port with the splay OFF, mirroring the
//! reference dispatcher `frontend/src/utils/rank/conformance.ts` exactly.
//!
//! - the vendored copy (`tests/fixtures/conformance/lexorank/`) is pinned by
//!   its `SHA256SUMS`;
//! - it must equal the backend's canonical copy
//!   (`../app/tests/Fixtures/conformance/lexorank/`) whenever that sibling
//!   checkout is present (skipped otherwise, e.g. in CI).
//!
//! Port conventions: a missing `parentId` / `createdAt` is null; a null
//! `createdAt` sorts as the empty string; `expected.error` = the operation
//! refuses with that code.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::assess::assess_sequence;
use super::carry::rank_move;
use super::gap::{RankRow, Slot, instance_gap, resolve_gap, slot_gap};
use super::generate::{Gap, generate_ranks};
use super::guard::{RankWrite, guard_ranks};
use super::key::{Bucket, RankError, canonicalise, compare_ranks};
use super::rebalance::{
    RemapEntry, StaleWrite, TranslateStaleInput, TranslateStaleWritesInput, rebalance_layout_key,
    rebalance_layout_precision, rebalance_sequence, staleness_of, translate_stale,
    translate_stale_writes,
};

const OPS: [&str; 14] = [
    "canonicalise",
    "compare",
    "resolveGap",
    "generate",
    "preOrderGap",
    "parentCarry",
    "instancePlacement",
    "writeGuard",
    "rebalance",
    "rebalanceLayout",
    "staleness",
    "translateStale",
    "translateStaleWrites",
    "assess",
];

fn vendored_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/conformance/lexorank")
}

fn app_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../app/tests/Fixtures/conformance/lexorank")
}

// ─── input decoding ─────────────────────────────────────────────────────────

fn opt_str(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string)
}

fn str_of<'a>(v: &'a Value, field: &str) -> &'a str {
    v[field]
        .as_str()
        .unwrap_or_else(|| panic!("fixture field {field} is not a string: {v}"))
}

fn bucket_of(v: &Value) -> Bucket {
    str_of_value(v).chars().next().expect("bucket")
}

fn str_of_value(v: &Value) -> &str {
    v.as_str().expect("string")
}

fn rows(v: &Value) -> Vec<RankRow> {
    v.as_array()
        .expect("sequence array")
        .iter()
        .map(|row| RankRow {
            id: str_of(row, "id").to_string(),
            rank: opt_str(&row["rank"]),
            parent_id: opt_str(&row["parentId"]),
            created_at: opt_str(&row["createdAt"]),
        })
        .collect()
}

fn ids(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().map(|s| str_of_value(s).to_string()).collect())
        .unwrap_or_default()
}

fn slot(v: &Value) -> Slot {
    match str_of(v, "type") {
        "root" => Slot::Root {
            before_id: opt_str(&v["beforeId"]),
            after_id: opt_str(&v["afterId"]),
        },
        "nestAppend" => Slot::NestAppend {
            parent_id: str_of(v, "parentId").to_string(),
        },
        "nestAt" => Slot::NestAt {
            parent_id: str_of(v, "parentId").to_string(),
            before_id: opt_str(&v["beforeId"]),
            after_id: opt_str(&v["afterId"]),
        },
        other => panic!("unknown slot type {other}"),
    }
}

fn remap(v: &Value) -> Vec<RemapEntry> {
    v.as_array()
        .expect("remap array")
        .iter()
        .map(|e| RemapEntry {
            id: str_of(e, "id").to_string(),
            old_rank: opt_str(&e["oldRank"]),
            new_rank: str_of(e, "newRank").to_string(),
        })
        .collect()
}

// ─── output encoding ────────────────────────────────────────────────────────

fn gap_json(gap: &Gap) -> Value {
    json!({ "kind": gap.kind.as_str(), "lo": gap.lo, "hi": gap.hi })
}

fn slot_json(slot: &Slot) -> Value {
    match slot {
        Slot::Root {
            before_id,
            after_id,
        } => json!({ "type": "root", "beforeId": before_id, "afterId": after_id }),
        Slot::NestAppend { parent_id } => json!({ "type": "nestAppend", "parentId": parent_id }),
        Slot::NestAt {
            parent_id,
            before_id,
            after_id,
        } => json!({
            "type": "nestAt", "parentId": parent_id, "beforeId": before_id, "afterId": after_id
        }),
    }
}

fn pairs_json(pairs: &[(String, String)]) -> Value {
    Value::Array(
        pairs
            .iter()
            .map(|(id, rank)| json!({ "id": id, "rank": rank }))
            .collect(),
    )
}

fn refuse(run: impl FnOnce() -> Result<Value, RankError>) -> Value {
    run().unwrap_or_else(|e| json!({ "error": e.code.as_str() }))
}

// ─── dispatcher (mirrors `runLexorankCase`) ─────────────────────────────────

fn run_case(op: &str, input: &Value) -> Value {
    match op {
        "canonicalise" => json!({ "rank": canonicalise(str_of(input, "rank")) }),
        "compare" => {
            let ord = compare_ranks(str_of(input, "a"), str_of(input, "b")).expect("valid ranks");
            json!({ "result": ord as i8 })
        }
        "resolveGap" => refuse(|| {
            let gap = resolve_gap(
                input["before"].as_str(),
                input["after"].as_str(),
                &rows(&input["sequence"]),
                &ids(&input["exclude"]),
            )?;
            Ok(gap_json(&gap))
        }),
        "generate" => refuse(|| {
            let bucket = input.get("bucket").map_or('0', bucket_of);
            let n = input["n"].as_u64().expect("n") as usize;
            let result =
                generate_ranks(input["lo"].as_str(), input["hi"].as_str(), n, bucket, None)?;
            Ok(json!({ "ranks": result.ranks, "clamped": result.clamped }))
        }),
        "preOrderGap" => refuse(|| {
            let gap = slot_gap(
                &slot(&input["slot"]),
                &rows(&input["sequence"]),
                &ids(&input["exclude"]),
            )?;
            let rank = generate_ranks(gap.lo.as_deref(), gap.hi.as_deref(), 1, '0', None)?
                .ranks
                .remove(0);
            Ok(json!({ "gap": gap_json(&gap), "rank": rank }))
        }),
        "parentCarry" => refuse(|| {
            let result = rank_move(
                &ids(&input["moved"]),
                &slot(&input["slot"]),
                &rows(&input["sequence"]),
                '0',
                None,
            )?;
            Ok(json!({ "moves": pairs_json(&result.moves), "clamped": result.clamped }))
        }),
        "instancePlacement" => refuse(|| {
            let gap = instance_gap(str_of(input, "predecessorId"), &rows(&input["sequence"]))?;
            let count = input["count"].as_u64().expect("count") as usize;
            let ranks =
                generate_ranks(gap.lo.as_deref(), gap.hi.as_deref(), count, '0', None)?.ranks;
            Ok(json!({ "gap": gap_json(&gap), "ranks": ranks }))
        }),
        "writeGuard" => refuse(|| {
            let writes: Vec<RankWrite> = input["writes"]
                .as_array()
                .expect("writes")
                .iter()
                .map(|w| RankWrite {
                    id: str_of(w, "id").to_string(),
                    rank: str_of(w, "rank").to_string(),
                })
                .collect();
            let guarded = guard_ranks(&writes, &rows(&input["sequence"]), None)?;
            let pairs: Vec<(String, String)> =
                guarded.into_iter().map(|w| (w.id, w.rank)).collect();
            Ok(json!({ "writes": pairs_json(&pairs) }))
        }),
        "rebalance" => {
            let result = rebalance_sequence(&rows(&input["sequence"]), bucket_of(&input["epoch"]));
            json!({
                "epoch": result.epoch.to_string(),
                "ranks": pairs_json(&result.ranks),
                "remap": result.remap.iter().map(|e| json!({
                    "id": e.id, "oldRank": e.old_rank, "newRank": e.new_rank
                })).collect::<Vec<_>>(),
            })
        }
        "rebalanceLayout" => {
            let count = input["count"].as_u64().expect("count") as usize;
            let precision = rebalance_layout_precision(count);
            let key = |i: usize| rebalance_layout_key(count, precision, i);
            json!({
                "precision": precision,
                "first": key(0),
                "centre": key(count / 2),
                "last": key(count - 1),
            })
        }
        "staleness" => {
            let staleness = staleness_of(str_of(input, "rank"), bucket_of(&input["epoch"]))
                .expect("valid rank");
            json!({ "staleness": staleness.as_str() })
        }
        "translateStale" => refuse(|| {
            let remap = remap(&input["remap"]);
            let sequence = rows(&input["sequence"]);
            let translated = translate_stale(
                &TranslateStaleInput {
                    rank: str_of(input, "rank"),
                    row_id: str_of(input, "rowId"),
                    parent_id: input["parentId"].as_str(),
                    remap: &remap,
                    rows: &sequence,
                },
                None,
            )?;
            Ok(json!({
                "slot": slot_json(&translated.slot),
                "gap": gap_json(&translated.gap),
                "rank": translated.rank,
            }))
        }),
        "translateStaleWrites" => refuse(|| {
            let remap = remap(&input["remap"]);
            let sequence = rows(&input["sequence"]);
            let writes: Vec<StaleWrite> = input["writes"]
                .as_array()
                .expect("writes")
                .iter()
                .map(|w| StaleWrite {
                    rank: str_of(w, "rank").to_string(),
                    row_id: str_of(w, "rowId").to_string(),
                    parent_id: opt_str(&w["parentId"]),
                })
                .collect();
            let result = translate_stale_writes(
                &TranslateStaleWritesInput {
                    remap: &remap,
                    rows: &sequence,
                    writes: &writes,
                },
                None,
            )?;
            Ok(json!({ "ranks": result.ranks }))
        }),
        "assess" => {
            let a = assess_sequence(&rows(&input["sequence"]), bucket_of(&input["epoch"]));
            json!({
                "duplicates": a.duplicates,
                "invalid": a.invalid,
                "wrongBucket": a.wrong_bucket,
                "preOrder": a.pre_order,
                "maxLength": a.max_length,
                "headroom": a.headroom.map(|h| json!({ "head": h.head, "tail": h.tail })),
                "reasons": a.reasons,
                "rebalance": a.rebalance,
            })
        }
        other => panic!("no dispatcher for op {other}"),
    }
}

// ─── runners ────────────────────────────────────────────────────────────────

/// Run every case of one op file; returns the number of cases run.
fn run_op(op: &str) -> usize {
    let path = vendored_dir().join(format!("{op}.json"));
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let file: Value = serde_json::from_str(&text).expect("fixture JSON");
    assert_eq!(file["op"], op, "{op}.json declares its op");
    assert_eq!(file["version"], 1, "{op}.json fixture version");
    let cases = file["cases"].as_array().expect("cases");
    assert!(!cases.is_empty(), "{op}.json has cases");
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|case| {
            let name = case["name"].as_str().unwrap_or("?");
            let actual = run_case(op, &case["input"]);
            (actual != case["expected"]).then(|| {
                format!(
                    "  {op} / {name}\n    expected {}\n    actual   {actual}",
                    case["expected"]
                )
            })
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} {op} cases differ from the contract:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
    cases.len()
}

macro_rules! op_tests {
    ($($name:ident => $op:literal, $count:literal;)*) => {
        $(
            #[test]
            fn $name() {
                assert_eq!(run_op($op), $count, "{} case count", $op);
            }
        )*
    };
}

op_tests! {
    conformance_canonicalise => "canonicalise", 20;
    conformance_compare => "compare", 8;
    conformance_resolve_gap => "resolveGap", 14;
    conformance_generate => "generate", 24;
    conformance_pre_order_gap => "preOrderGap", 16;
    conformance_parent_carry => "parentCarry", 8;
    conformance_instance_placement => "instancePlacement", 5;
    conformance_write_guard => "writeGuard", 8;
    conformance_rebalance => "rebalance", 11;
    conformance_rebalance_layout => "rebalanceLayout", 9;
    conformance_staleness => "staleness", 5;
    conformance_translate_stale => "translateStale", 11;
    conformance_translate_stale_writes => "translateStaleWrites", 6;
    conformance_assess => "assess", 14;
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn every_vendored_fixture_file_is_run() {
    let files: BTreeSet<String> = fs::read_dir(vendored_dir())
        .expect("vendored fixture dir")
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            name.strip_suffix(".json").map(str::to_string)
        })
        .collect();
    let ops: BTreeSet<String> = OPS.iter().map(|op| (*op).to_string()).collect();
    assert_eq!(files, ops, "every fixture file has a runner and vice versa");
}

#[test]
fn vendored_fixtures_match_their_sha256sums() {
    let dir = vendored_dir();
    let sums = fs::read_to_string(dir.join("SHA256SUMS")).expect("SHA256SUMS");
    let mut pinned = BTreeSet::new();
    for line in sums.lines().filter(|l| !l.trim().is_empty()) {
        let (hash, name) = line.split_once("  ").expect("`<sha256>  <file>` line");
        let bytes = fs::read(dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            sha256_hex(&bytes),
            hash,
            "{name} differs from its pinned SHA-256"
        );
        pinned.insert(name.to_string());
    }
    let expected: BTreeSet<String> = OPS.iter().map(|op| format!("{op}.json")).collect();
    assert_eq!(pinned, expected, "SHA256SUMS pins every fixture file");
}

#[test]
fn vendored_fixtures_match_the_backend_copy_when_present() {
    let app = app_dir();
    if !app.is_dir() {
        eprintln!(
            "skipping drift check: {} not present (no sibling app checkout)",
            app.display()
        );
        return;
    }
    let mut names: Vec<String> = OPS.iter().map(|op| format!("{op}.json")).collect();
    names.push("SHA256SUMS".to_string());
    for name in names {
        let ours = fs::read(vendored_dir().join(&name)).expect("vendored file");
        let theirs = fs::read(app.join(&name))
            .unwrap_or_else(|e| panic!("backend copy of {name} missing: {e}"));
        assert!(
            ours == theirs,
            "vendored {name} differs from ../app — re-vendor the fixtures (cp ../app/tests/Fixtures/conformance/lexorank/* tests/fixtures/conformance/lexorank/)"
        );
    }
}
