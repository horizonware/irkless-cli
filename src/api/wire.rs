//! Endpoint-specific request/response shapes: the `/sync/changes` payload
//! and the auth replies. Entities themselves are in `models`.

use serde::Deserialize;

use crate::models::{Area, Collection, Plan, Project, Tag, Task};

/// Response from `/api/sync/changes` and `/api/sync/full` — returns all
/// entities in one call (matches the frontend's fetch pattern). A delta may
/// leave any key out; a full snapshot goes through [`SyncData::require_full`].
#[derive(Debug, Default, Deserialize, Clone)]
#[serde(from = "RawSyncData")]
pub(crate) struct SyncData {
    pub tasks: Vec<Task>,
    pub projects: Vec<Project>,
    pub areas: Vec<Area>,
    pub tags: Vec<Tag>,
    pub collections: Vec<Collection>,
    /// The plans capability gate (`cli-plans` D1): `None` when the payload
    /// has no `plans` key (a server without Plans) — no plan feature, no plan
    /// push. `Some(_)`, even empty, enables plans.
    pub plans: Option<Vec<Plan>>,
    pub server_time: Option<String>,
    /// A delta cut off at the server's cap: the rest is asked for from
    /// `next_since`.
    pub truncated: bool,
    pub next_since: Option<String>,
    /// The keys every full snapshot carries that this payload didn't.
    pub missing: Vec<&'static str>,
}

/// The payload as sent, telling an absent list from an empty one.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSyncData {
    #[serde(default, deserialize_with = "present")]
    tasks: Option<Vec<Task>>,
    #[serde(default, deserialize_with = "present")]
    projects: Option<Vec<Project>>,
    #[serde(default, deserialize_with = "present")]
    areas: Option<Vec<Area>>,
    #[serde(default, deserialize_with = "present")]
    tags: Option<Vec<Tag>>,
    #[serde(default)]
    collections: Vec<Collection>,
    #[serde(default)]
    plans: Option<Vec<Plan>>,
    #[serde(default)]
    server_time: Option<String>,
    #[serde(default)]
    truncated: bool,
    #[serde(default)]
    next_since: Option<String>,
}

/// A key that is there must hold a list: `null` is an error, not "absent".
fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

impl From<RawSyncData> for SyncData {
    fn from(raw: RawSyncData) -> Self {
        let missing = [
            ("tasks", raw.tasks.is_none()),
            ("projects", raw.projects.is_none()),
            ("areas", raw.areas.is_none()),
            ("tags", raw.tags.is_none()),
            ("serverTime", raw.server_time.is_none()),
        ]
        .into_iter()
        .filter_map(|(key, absent)| absent.then_some(key))
        .collect();
        Self {
            tasks: raw.tasks.unwrap_or_default(),
            projects: raw.projects.unwrap_or_default(),
            areas: raw.areas.unwrap_or_default(),
            tags: raw.tags.unwrap_or_default(),
            collections: raw.collections,
            plans: raw.plans,
            server_time: raw.server_time,
            truncated: raw.truncated,
            next_since: raw.next_since,
            missing,
        }
    }
}

impl SyncData {
    /// Accept this payload as the whole workspace. Merging a snapshot drops
    /// the synced rows it lacks, so a list the server didn't send must not
    /// read as an empty one.
    pub(crate) fn require_full(self) -> anyhow::Result<Self> {
        anyhow::ensure!(
            self.missing.is_empty(),
            "The server sent an incomplete snapshot (no {}); nothing was changed",
            self.missing.join(", ")
        );
        Ok(self)
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct CognitoLoginResponse {
    pub access_token: String,
    #[serde(default)]
    pub id_token: Option<String>,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_in: Option<i64>,
}

/// Result of `POST /api/auth/sign-out-everywhere`.
///
/// Every field defaults: a sign-out must not fail because the server grew or
/// dropped a field. The user asked to end their sessions, and the server has
/// already done so by the time this is parsed.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct SignOutEverywhereResult {
    #[serde(default)]
    pub sessions_revoked: i64,
    #[serde(default)]
    pub cognito_signed_out: bool,
    /// Connected apps that were disconnected too. Absent on servers that
    /// don't do that yet; anything but a count reads as absent.
    #[serde(default, deserialize_with = "count_or_absent")]
    pub mcp_grants_revoked: Option<u64>,
}

fn count_or_absent<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u64>, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)?.as_u64())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sync_data_deserialize() {
        let json = serde_json::json!({
            "tasks": [{"id": "t1", "title": "A"}],
            "projects": [{"id": "p1", "name": "P"}],
            "areas": [],
            "tags": [],
            "serverTime": "2025-01-01T00:00:00Z"
        });
        let sync: SyncData = serde_json::from_value(json).unwrap();
        assert_eq!(sync.tasks.len(), 1);
        assert_eq!(sync.projects.len(), 1);
        assert!(sync.areas.is_empty());
    }
    #[test]
    fn disconnected_apps_are_optional_and_never_fail_the_reply() {
        for (body, expected) in [
            (r#"{"cognito_signed_out":true}"#, None),
            (
                r#"{"cognito_signed_out":true,"mcp_grants_revoked":2}"#,
                Some(2),
            ),
            (
                r#"{"cognito_signed_out":true,"mcp_grants_revoked":null}"#,
                None,
            ),
            (
                r#"{"cognito_signed_out":true,"mcp_grants_revoked":true}"#,
                None,
            ),
        ] {
            let result: SignOutEverywhereResult = serde_json::from_str(body).unwrap();
            assert!(result.cognito_signed_out);
            assert_eq!(result.mcp_grants_revoked, expected, "{body}");
        }
    }
    #[test]
    fn test_sync_data_empty_response() {
        // Empty JSON should deserve gracefully with all defaults
        let json = serde_json::json!({});
        let sync: SyncData = serde_json::from_value(json).unwrap();
        assert!(sync.tasks.is_empty());
        assert!(sync.projects.is_empty());
        assert!(sync.areas.is_empty());
        assert!(sync.tags.is_empty());
        assert!(sync.collections.is_empty());
    }
    #[test]
    fn test_sync_data_with_collections() {
        let json = serde_json::json!({
            "tasks": [],
            "collections": [{"id": "c1", "name": "Focus"}]
        });
        let sync: SyncData = serde_json::from_value(json).unwrap();
        assert_eq!(sync.collections.len(), 1);
        assert_eq!(sync.collections[0].name, "Focus");
    }
    #[test]
    fn sync_data_without_plans_key_leaves_the_gate_closed() {
        let sync: SyncData = serde_json::from_value(serde_json::json!({"tasks": []})).unwrap();
        assert!(sync.plans.is_none());
        let sync: SyncData =
            serde_json::from_value(serde_json::json!({"tasks": [], "plans": []})).unwrap();
        assert_eq!(sync.plans.map(|p| p.len()), Some(0));
    }

    #[test]
    fn a_full_snapshot_needs_every_list_and_the_server_time() {
        let full = serde_json::json!({
            "tasks": [], "projects": [], "areas": [], "tags": [],
            "serverTime": "2026-01-01T00:00:00Z"
        });
        let parse = |json: &serde_json::Value| -> SyncData {
            serde_json::from_value(json.clone()).unwrap()
        };
        // Collections and plans are optional; an empty account is complete.
        assert!(parse(&full).require_full().is_ok());
        for key in ["tasks", "projects", "areas", "tags", "serverTime"] {
            let mut partial = full.clone();
            partial.as_object_mut().unwrap().remove(key);
            let err = parse(&partial).require_full().unwrap_err().to_string();
            assert!(err.contains(key), "{err}");
        }
        assert!(parse(&serde_json::json!({})).require_full().is_err());
    }

    #[test]
    fn a_cut_off_delta_says_where_to_go_on() {
        let cut: SyncData = serde_json::from_value(serde_json::json!({
            "tasks": [], "truncated": true, "nextSince": "2026-01-01T00:00:00+00:00"
        }))
        .unwrap();
        assert!(cut.truncated);
        assert_eq!(cut.next_since.as_deref(), Some("2026-01-01T00:00:00+00:00"));
        let whole: SyncData = serde_json::from_value(serde_json::json!({"tasks": []})).unwrap();
        assert!(!whole.truncated && whole.next_since.is_none());
    }

    #[test]
    fn a_null_list_is_an_error() {
        let null = serde_json::json!({"tasks": null});
        assert!(serde_json::from_value::<SyncData>(null).is_err());
    }
}
