//! Which Irkless backend a profile talks to (prod, qa, dev) and its API
//! base URL.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Environment variable that overrides the dev API base URL.
///
/// Dev normally runs on this machine (`docker compose up` in `app/`), but the
/// same stack can also be reached remotely, e.g. through a tunnel in front of
/// the Vite dev server, whose `/api` proxy forwards to the backend.
/// Pointing the CLI at a different dev host is therefore a URL swap, not a code
/// change:
///
/// ```text
/// IRKLESS_DEV_API_URL=https://dev.example.com/api irkless --dev status
/// ```
pub(crate) const DEV_API_URL_ENV: &str = "IRKLESS_DEV_API_URL";

/// Default dev API base URL — the local Docker stack's nginx (`irkless_web`).
pub(crate) const DEFAULT_DEV_API_URL: &str = "http://localhost:8080/api";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Environment {
    Prod,
    Qa,
    /// The local development stack (`app/docker-compose.yml`), with AWS
    /// emulated by Floci.
    Dev,
}

impl Environment {
    pub(crate) fn base_url(&self) -> String {
        match self {
            Self::Prod => "https://api.irkless.com/api".to_string(),
            Self::Qa => "https://api.qa.irkless.com/api".to_string(),
            Self::Dev => dev_base_url(),
        }
    }

    pub(crate) const fn label(&self) -> &'static str {
        match self {
            Self::Prod => "prod",
            Self::Qa => "qa",
            Self::Dev => "dev",
        }
    }
}

/// Resolve the dev API base URL: `IRKLESS_DEV_API_URL` if set and non-empty,
/// otherwise the local stack. Trailing slashes are trimmed so callers can
/// keep appending `/tasks`-style paths.
fn dev_base_url() -> String {
    resolve_dev_base_url(std::env::var(DEV_API_URL_ENV).ok())
}

/// Pure half of [`dev_base_url`] — kept separate so it is testable without
/// mutating process environment from parallel test threads.
fn resolve_dev_base_url(override_url: Option<String>) -> String {
    match override_url {
        Some(url) if !url.trim().is_empty() => url.trim().trim_end_matches('/').to_string(),
        _ => DEFAULT_DEV_API_URL.to_string(),
    }
}

impl fmt::Display for Environment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.label())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_environment_base_urls() {
        assert!(Environment::Prod.base_url().contains("api.irkless.com"));
        assert!(Environment::Qa.base_url().contains("qa.irkless.com"));
        assert!(Environment::Dev.base_url().contains("localhost"));
    }
    #[test]
    fn test_environment_labels() {
        assert_eq!(Environment::Prod.label(), "prod");
        assert_eq!(Environment::Qa.label(), "qa");
        assert_eq!(Environment::Dev.label(), "dev");
    }
    #[test]
    fn dev_base_url_honours_override_and_trims() {
        assert_eq!(
            resolve_dev_base_url(Some("https://irkless-dev.example.net/api/".to_string())),
            "https://irkless-dev.example.net/api"
        );
        assert_eq!(resolve_dev_base_url(None), DEFAULT_DEV_API_URL);
        assert_eq!(
            resolve_dev_base_url(Some("   ".to_string())),
            DEFAULT_DEV_API_URL
        );
    }
    #[test]
    fn dev_environment_round_trips_as_dev() {
        let env: Environment = serde_json::from_str("\"dev\"").unwrap();
        assert_eq!(env, Environment::Dev);
        assert_eq!(serde_json::to_string(&Environment::Dev).unwrap(), "\"dev\"");
    }
    #[test]
    fn test_environment_display() {
        assert_eq!(format!("{}", Environment::Prod), "prod");
    }
}
