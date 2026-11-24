use super::*;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

fn vendored_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/conformance/billing")
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn vendored_billing_fixture_matches_its_sha256sum() {
    let dir = vendored_dir();
    let sums = fs::read_to_string(dir.join("SHA256SUMS")).expect("SHA256SUMS");
    let line = sums
        .lines()
        .find(|l| l.ends_with("  summary.json"))
        .expect("summary.json is pinned");
    let (hash, _) = line.split_once("  ").expect("`<sha256>  <file>` line");
    let bytes = fs::read(dir.join("summary.json")).expect("summary.json");
    assert_eq!(
        sha256_hex(&bytes),
        hash,
        "summary.json differs from its pin"
    );
}

#[test]
fn vendored_billing_fixture_matches_the_backend_copy_when_present() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../app/tests/Fixtures/conformance/billing/summary.json");
    if !app.is_file() {
        eprintln!("skipping drift check: {} not present", app.display());
        return;
    }
    let ours = fs::read(vendored_dir().join("summary.json")).expect("vendored file");
    let theirs = fs::read(&app).expect("backend copy");
    assert!(
        ours == theirs,
        "vendored billing/summary.json differs from ../app — re-vendor it and re-pin SHA256SUMS"
    );
}

/// Every fixture case: `entitlement: none` ⇔ not full (the write gate 402s).
#[test]
fn billing_fixture_cases_map_entitlement_to_standing() {
    let raw = fs::read_to_string(vendored_dir().join("summary.json")).expect("summary.json");
    let fixture: Value = serde_json::from_str(&raw).expect("fixture JSON");
    let cases = fixture["cases"].as_array().expect("cases");
    assert!(!cases.is_empty());
    for case in cases {
        let payload = &case["payload"];
        let standing = AccountStanding::from_billing(payload)
            .unwrap_or_else(|| panic!("{}: standing unknown", case["name"]));
        let lapsed = payload["entitlement"] == "none";
        assert_eq!(
            standing.allows_writes(),
            !lapsed,
            "case {}: entitlement {} → {standing:?}",
            case["name"],
            payload["entitlement"]
        );
    }
}

#[test]
fn access_standing_wins_over_entitlement() {
    let body = json!({
        "entitlement": "none",
        "access": {"standing": "locked", "reason": "trial_expired"}
    });
    assert_eq!(
        AccountStanding::from_billing(&body),
        Some(AccountStanding::Locked)
    );
    let body = json!({
        "entitlement": "none",
        "access": {"standing": "read_only", "readOnlyUntil": "2026-10-29T10:00:00+00:00"}
    });
    assert_eq!(
        AccountStanding::from_billing(&body),
        Some(AccountStanding::ReadOnly {
            until: Some("2026-10-29T10:00:00+00:00".to_string())
        })
    );
    let body = json!({"entitlement": "active", "access": {"standing": "full"}});
    assert_eq!(
        AccountStanding::from_billing(&body),
        Some(AccountStanding::Full)
    );
}

#[test]
fn a_failed_payment_is_full_with_a_grace_warning() {
    let body = json!({
        "entitlement": "active",
        "access": {"standing": "full", "reason": null,
                   "graceEndsAt": "2026-11-11T10:00:00+00:00", "readOnlyUntil": null}
    });
    let grace = AccountStanding::from_billing(&body).expect("known");
    assert_eq!(
        grace,
        AccountStanding::Grace {
            ends: "2026-11-11T10:00:00+00:00".to_string()
        }
    );
    assert!(grace.allows_writes() && grace.allows_pull() && grace.in_grace());
    assert_eq!(grace.label(), None, "the sync state stays visible");
    let notice = grace.notice().expect("notice");
    assert!(notice.starts_with("Payment failed"), "{notice}");
    assert!(
        notice.contains("2026") && notice.contains("web app"),
        "{notice}"
    );

    let body = json!({"access": {"standing": "full", "graceEndsAt": null}});
    assert_eq!(
        AccountStanding::from_billing(&body),
        Some(AccountStanding::Full),
        "null graceEndsAt: no warning"
    );
}

#[test]
fn an_unknown_standing_never_reads_as_full() {
    let body = json!({"access": {"standing": "suspended"}});
    let standing = AccountStanding::from_billing(&body).expect("known");
    assert!(!standing.allows_writes());
}

#[test]
fn a_billing_body_without_either_key_is_unknown() {
    assert_eq!(
        AccountStanding::from_billing(&json!({"userType": "trial"})),
        None
    );
}

#[test]
fn refusal_codes_map_to_standings() {
    let expired = json!({
        "error": "account_expired",
        "message": "Your trial has ended",
        "access": {"standing": "read_only", "readOnlyUntil": "2026-10-29T10:00:00+00:00"}
    })
    .to_string();
    assert_eq!(
        AccountStanding::from_refusal(&expired, false),
        Some(AccountStanding::ReadOnly {
            until: Some("2026-10-29T10:00:00+00:00".to_string())
        })
    );
    let locked = json!({"error": "account_locked", "message": "Locked"}).to_string();
    assert_eq!(
        AccountStanding::from_refusal(&locked, false),
        Some(AccountStanding::Locked)
    );
}

#[test]
fn a_truncated_refusal_body_still_names_its_code() {
    let truncated = r#"{"error": "account_expired", "message": "Your trial ended…"#;
    assert_eq!(
        AccountStanding::from_refusal(truncated, false),
        Some(AccountStanding::ReadOnly { until: None })
    );
}

#[test]
fn a_bodyless_402_on_a_read_means_locked() {
    assert_eq!(
        AccountStanding::from_refusal("", true),
        Some(AccountStanding::Locked)
    );
    // On a write, a 402 with no account code is not an account refusal.
    assert_eq!(AccountStanding::from_refusal("", false), None);
    let declined = json!({"error": "payment_declined"}).to_string();
    assert_eq!(AccountStanding::from_refusal(&declined, false), None);
}

#[test]
fn only_full_allows_writes_and_only_locked_stops_pulls() {
    let read_only = AccountStanding::ReadOnly { until: None };
    assert!(AccountStanding::Full.allows_writes());
    assert!(!read_only.allows_writes());
    assert!(!AccountStanding::Locked.allows_writes());
    assert!(read_only.allows_pull());
    assert!(!AccountStanding::Locked.allows_pull());
}

#[test]
fn notices_say_why_and_point_at_the_web_app() {
    assert_eq!(AccountStanding::Full.notice(), None);
    let read_only = AccountStanding::ReadOnly {
        until: Some("2026-10-29T10:00:00+00:00".to_string()),
    }
    .notice()
    .expect("notice");
    assert!(read_only.starts_with("Read-only"));
    assert!(read_only.contains("2026"), "{read_only}");
    assert!(read_only.contains("web app"));
    let locked = AccountStanding::Locked.notice().expect("notice");
    assert!(locked.contains("kept") && locked.contains("web app"));
}
