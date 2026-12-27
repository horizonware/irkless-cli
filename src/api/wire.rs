//! Endpoint-specific request/response shapes: the `/sync/changes` payload
//! and the auth replies. Entities themselves are in `models`.

use serde::Deserialize;

use crate::models::{Area, Collection, Plan, Project, Tag, Task};

/// Response from /api/sync/changes — returns all entities in one call.
/// This is the primary data fetch mechanism (matches frontend pattern).
#[derive(Debug, Default, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncData {
    #[serde(default)]
    pub tasks: Vec<Task>,
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default)]
    pub areas: Vec<Area>,
    #[serde(default)]
    pub tags: Vec<Tag>,
    #[serde(default)]
    pub collections: Vec<Collection>,
    /// The plans capability gate (`cli-plans` D1): `None` when the payload
    /// has no `plans` key (a server without Plans) — no plan feature, no plan
    /// push. `Some(_)`, even empty, enables plans.
    #[serde(default)]
    pub plans: Option<Vec<Plan>>,
    #[serde(default)]
    pub server_time: Option<String>,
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
}
