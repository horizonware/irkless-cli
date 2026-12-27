//! Shared recurrence conformance suite. Runs every case of every ported op
//! through the CLI engine, mirroring the reference dispatcher
//! (`frontend/src/utils/recurrence/conformance.ts`).
//!
//! - the vendored copy (`tests/fixtures/conformance/recurrence/`) is pinned by
//!   its `SHA256SUMS`;
//! - it must equal the backend's canonical copy
//!   (`../app/tests/Fixtures/conformance/recurrence/`) whenever that sibling
//!   checkout is present (skipped otherwise, e.g. in CI).
//!
//! Port conventions: an absent or null optional key is "not given";
//! `expected.error` = the op refuses with that code. The engine takes
//! integers, so a non-integer JSON number where the reference wants an
//! integer is refused here with the code the reference uses for it
//! (`invalidArgument` for `limit` / `offsetDays` / `offset` / `cap`,
//! `invalidValue` for rule parts); an unknown weekday or `freq` in a `format`
//! rule object is refused while decoding (`invalidValue` / `unsupportedFreq`).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::error::{ErrorCode, RecurrenceError, Result};
use super::{
    ByDay, Freq, MaterialiseInput, Rule, Window, dates_for, format_iso, format_rule,
    initial_materialised_through, next_after_completion, next_projected_slot, occurrences,
    parse_anchor, parse_iso, parse_rule, rebase, slots_to_materialise,
};
use crate::core::recurrence::engine::rule::weekday_from_code;

/// Ops whose every case runs.
const OPS: [&str; 6] = [
    "parse",
    "format",
    "occurrences",
    "afterCompletion",
    "datesFor",
    "materialise",
];

/// Fixture files deliberately not run, with the reason.
const SKIPPED: [(&str, &str); 1] = [(
    "identity",
    "UUIDv5 needs SHA-1 (no such dependency); only the server mints occurrence ids",
)];

fn vendored_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/conformance/recurrence")
}

fn app_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../app/tests/Fixtures/conformance/recurrence")
}

fn all_files() -> Vec<String> {
    OPS.iter()
        .copied()
        .chain(SKIPPED.iter().map(|(op, _)| *op))
        .map(|op| format!("{op}.json"))
        .collect()
}

// ─── input decoding ─────────────────────────────────────────────────────────

fn err(code: ErrorCode, message: &str) -> RecurrenceError {
    RecurrenceError::new(code, message)
}

fn given(v: &Value, key: &str) -> Option<Value> {
    v.get(key).filter(|x| !x.is_null()).cloned()
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key]
        .as_str()
        .unwrap_or_else(|| panic!("fixture field {key} is not a string: {v}"))
}

fn date(v: &Value, key: &str) -> Result<NaiveDate> {
    parse_iso(text(v, key))
}

fn opt_date(v: &Value, key: &str) -> Result<Option<NaiveDate>> {
    given(v, key)
        .map(|x| parse_iso(x.as_str().expect("fixture date is a string")))
        .transpose()
}

fn dates(v: &Value, key: &str) -> Result<Vec<NaiveDate>> {
    given(v, key)
        .map(|x| {
            x.as_array()
                .expect("fixture date list")
                .iter()
                .map(|d| parse_iso(d.as_str().expect("fixture date is a string")))
                .collect()
        })
        .unwrap_or_else(|| Ok(Vec::new()))
}

/// An optional integer argument; a non-integer number is `code`.
fn opt_int(v: &Value, key: &str, code: ErrorCode) -> Result<Option<i64>> {
    given(v, key)
        .map(|x| x.as_i64().ok_or_else(|| err(code, "not an integer")))
        .transpose()
}

fn rule_text(v: &Value) -> Result<Rule> {
    parse_rule(text(v, "rule"))
}

/// A `format` rule object → [`Rule`] (unvalidated; `format_rule` validates).
fn rule_object(v: &Value) -> Result<Rule> {
    let freq = Freq::from_code(text(v, "freq"))
        .ok_or_else(|| err(ErrorCode::UnsupportedFreq, "unsupported FREQ"))?;
    let num = |key: &str| opt_int(v, key, ErrorCode::InvalidValue);
    let by_day = v["byDay"]
        .as_array()
        .expect("fixture byDay list")
        .iter()
        .map(|e| {
            let day = weekday_from_code(text(e, "day"))
                .ok_or_else(|| err(ErrorCode::InvalidValue, "unknown weekday"))?;
            Ok(ByDay {
                n: opt_int(e, "n", ErrorCode::InvalidValue)?,
                day,
            })
        })
        .collect::<Result<Vec<ByDay>>>()?;
    let until = given(v, "until")
        .map(|u| {
            super::date::try_parse_iso(u.as_str().unwrap_or(""))
                .ok_or_else(|| err(ErrorCode::InvalidValue, "UNTIL must be a date"))
        })
        .transpose()?;
    Ok(Rule {
        freq,
        interval: num("interval")?.unwrap_or(1),
        by_day,
        by_month_day: num("byMonthDay")?,
        by_month: num("byMonth")?,
        by_set_pos: num("bySetPos")?,
        count: num("count")?,
        until,
    })
}

// ─── output encoding ────────────────────────────────────────────────────────

fn iso_list(list: &[NaiveDate]) -> Value {
    json!(list.iter().map(|d| format_iso(*d)).collect::<Vec<_>>())
}

fn opt_iso(date: Option<NaiveDate>) -> Value {
    date.map_or(Value::Null, |d| json!(format_iso(d)))
}

fn rule_json(rule: &Rule) -> Value {
    let by_day: Vec<Value> = rule
        .by_day
        .iter()
        .map(|e| json!({ "n": e.n, "day": super::rule::weekday_code(e.day) }))
        .collect();
    json!({
        "freq": rule.freq.as_str(),
        "interval": rule.interval,
        "byDay": by_day,
        "byMonthDay": rule.by_month_day,
        "byMonth": rule.by_month,
        "bySetPos": rule.by_set_pos,
        "count": rule.count,
        "until": opt_iso(rule.until),
    })
}

// ─── runners ────────────────────────────────────────────────────────────────

fn run_parse(input: &Value) -> Result<Value> {
    let rule = rule_text(input)?;
    Ok(json!({ "rule": rule_json(&rule), "canonical": format_rule(&rule)? }))
}

fn run_format(input: &Value) -> Result<Value> {
    Ok(json!({ "canonical": format_rule(&rule_object(&input["rule"])?)? }))
}

fn run_occurrences(input: &Value) -> Result<Value> {
    let rule = rule_text(input)?;
    let dtstart = date(input, "dtstart")?;
    let window = Window {
        limit: opt_int(input, "limit", ErrorCode::InvalidArgument)?,
        from: opt_date(input, "from")?,
        after: opt_date(input, "after")?,
        to: opt_date(input, "to")?,
        exdates: dates(input, "exdates")?,
    };
    Ok(json!({ "dates": iso_list(&occurrences(&rule, dtstart, &window)?) }))
}

fn run_after_completion(input: &Value) -> Result<Value> {
    let rule = rule_text(input)?;
    let next = next_after_completion(&rule, date(input, "completedOn")?)?;
    Ok(json!({ "next": opt_iso(next) }))
}

fn run_dates_for(input: &Value) -> Result<Value> {
    let anchor = parse_anchor(text(input, "anchor"))?;
    let offset = opt_int(input, "offsetDays", ErrorCode::InvalidArgument)?;
    let out = dates_for(date(input, "slot")?, anchor, offset)?;
    Ok(json!({
        "start": opt_iso(out.start),
        "due": opt_iso(out.due),
        "show": opt_iso(out.show()),
    }))
}

fn run_materialise(input: &Value) -> Result<Value> {
    match text(input, "fn") {
        "slotsToMaterialise" => {
            let out = slots_to_materialise(&MaterialiseInput {
                rule: rule_text(input)?,
                dtstart: date(input, "dtstart")?,
                exdates: dates(input, "exdates")?,
                materialised_through: opt_date(input, "materialisedThrough")?,
                local_today: date(input, "localToday")?,
                anchor: parse_anchor(text(input, "anchor"))?,
                offset: opt_int(input, "offset", ErrorCode::InvalidArgument)?,
                existing_slots: dates(input, "existingSlots")?,
                cap: opt_int(input, "cap", ErrorCode::InvalidArgument)?,
            })?;
            Ok(json!({
                "slots": iso_list(&out.slots),
                "newExdates": iso_list(&out.new_exdates),
                "materialisedThrough": format_iso(out.materialised_through),
            }))
        }
        "initialMaterialisedThrough" => {
            let cursor = initial_materialised_through(
                opt_date(input, "filledSlot")?,
                date(input, "next")?,
                date(input, "localToday")?,
            )?;
            Ok(json!({ "materialisedThrough": format_iso(cursor) }))
        }
        "nextProjectedSlot" => {
            let next = next_projected_slot(
                &rule_text(input)?,
                date(input, "dtstart")?,
                &dates(input, "exdates")?,
                opt_date(input, "latestRealSlot")?,
            )?;
            Ok(json!({ "next": opt_iso(next) }))
        }
        "rebase" => {
            let out = rebase(
                &rule_text(input)?,
                date(input, "dtstart")?,
                &dates(input, "exdates")?,
                date(input, "next")?,
            )?;
            Ok(match out {
                None => json!({ "ended": true }),
                Some(r) => json!({
                    "rule": format_rule(&r.rule)?,
                    "dtstart": format_iso(r.dtstart),
                    "exdates": iso_list(&r.exdates),
                }),
            })
        }
        other => panic!("unknown materialise fn: {other}"),
    }
}

/// Run one case; a refusal becomes `{ "error": code }`.
fn run_case(op: &str, input: &Value) -> Value {
    let result = match op {
        "parse" => run_parse(input),
        "format" => run_format(input),
        "occurrences" => run_occurrences(input),
        "afterCompletion" => run_after_completion(input),
        "datesFor" => run_dates_for(input),
        "materialise" => run_materialise(input),
        other => panic!("no runner for op {other}"),
    };
    result.unwrap_or_else(|e| json!({ "error": e.code.as_str() }))
}

fn load(op: &str) -> Value {
    let path = vendored_dir().join(format!("{op}.json"));
    let bytes = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let file: Value = serde_json::from_slice(&bytes).expect("fixture JSON");
    assert_eq!(file["op"], op, "{op}.json names its op");
    assert_eq!(file["version"], 1, "{op}.json fixture version");
    file
}

/// Runs every case of `op`; returns the case count. Fails listing every
/// differing case.
fn run_op(op: &str) -> usize {
    let file = load(op);
    let cases = file["cases"].as_array().expect("cases array");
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
    conformance_parse => "parse", 67;
    conformance_format => "format", 17;
    conformance_occurrences => "occurrences", 112;
    conformance_after_completion => "afterCompletion", 30;
    conformance_dates_for => "datesFor", 18;
    conformance_materialise => "materialise", 50;
}

#[test]
fn skipped_ops_are_named_and_still_loadable() {
    for (op, reason) in SKIPPED {
        assert!(!reason.is_empty(), "{op} needs a skip reason");
        let file = load(op);
        assert!(
            !file["cases"].as_array().expect("cases array").is_empty(),
            "{op}.json has cases"
        );
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn every_vendored_fixture_file_is_run_or_skipped() {
    let files: BTreeSet<String> = fs::read_dir(vendored_dir())
        .expect("vendored fixture dir")
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            name.ends_with(".json").then_some(name)
        })
        .collect();
    let accounted: BTreeSet<String> = all_files().into_iter().collect();
    assert_eq!(
        files, accounted,
        "every fixture file is in OPS or SKIPPED, and vice versa"
    );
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
    let expected: BTreeSet<String> = all_files().into_iter().collect();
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
    let mut names = all_files();
    names.push("SHA256SUMS".to_string());
    for name in names {
        let ours = fs::read(vendored_dir().join(&name)).expect("vendored file");
        let theirs = fs::read(app.join(&name))
            .unwrap_or_else(|e| panic!("backend copy of {name} missing: {e}"));
        assert!(
            ours == theirs,
            "vendored {name} differs from ../app — re-vendor the fixtures (cp ../app/tests/Fixtures/conformance/recurrence/* tests/fixtures/conformance/recurrence/)"
        );
    }
}
