//! Token and auth-session persistence for API clients.

use super::Client;
use crate::environment::Environment;
use crate::fs_security::{ensure_private_dir, remove_leftover_temps, replace_private_file};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct AuthSession {
    pub email: String,
    pub access_token: String,
    #[serde(default)]
    pub id_token: Option<String>,
    /// Cognito does not always return a refresh token; absent → no
    /// auto-refresh, the access/id tokens just expire (~1h) and the user
    /// re-logs in. Persisted regardless so the bearer survives across runs.
    #[serde(default)]
    pub refresh_token: Option<String>,
    pub expires_at: i64,
}

impl AuthSession {
    /// The access token is still accepted at `now` (unix seconds). The one
    /// expiry rule, shared by the client's bearer and `healthcheck`.
    pub(crate) const fn is_live_at(&self, now: i64) -> bool {
        self.expires_at > now
    }
}

pub(crate) struct TokenStore {
    token_dir: Option<PathBuf>,
}

impl TokenStore {
    pub(crate) const fn default() -> Self {
        Self { token_dir: None }
    }

    pub(crate) const fn at(token_dir: PathBuf) -> Self {
        Self {
            token_dir: Some(token_dir),
        }
    }

    pub(crate) fn save_auth_session(&self, env: &Environment, session: &AuthSession) -> Result<()> {
        let token_dir = self.resolved_token_dir()?;
        save_auth_session_at(&token_dir, env, session)
    }

    pub(crate) fn load_auth_session(&self, env: &Environment) -> Result<Option<AuthSession>> {
        let token_dir = self.resolved_token_dir()?;
        load_auth_session_at(&token_dir, env)
    }

    /// Forget the stored session for `env`. Idempotent — signing out of an
    /// environment that was never signed in to is not an error.
    pub(crate) fn delete_auth_session(&self, env: &Environment) -> Result<()> {
        let token_dir = self.resolved_token_dir()?;
        delete_auth_session_at(&token_dir, env)
    }

    fn resolved_token_dir(&self) -> Result<PathBuf> {
        if let Some(dir) = &self.token_dir {
            ensure_secret_dir(dir)?;
            Ok(dir.clone())
        } else {
            default_token_dir()
        }
    }
}

pub(crate) fn load_client_auth(client: &Client, env: &Environment) -> Result<bool> {
    let Some(session) = client.token_store.load_auth_session(env)? else {
        return Ok(false);
    };
    client.apply_stored_session(session);
    Ok(true)
}

pub(crate) fn load_auth_session_at(
    token_dir: &Path,
    env: &Environment,
) -> Result<Option<AuthSession>> {
    let path = auth_path_in(token_dir, env)?;
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path)?;
    let session = serde_json::from_str(&text)
        .with_context(|| format!("Failed to parse auth session: {}", path.display()))?;
    Ok(Some(session))
}

/// Remove the stored session for `env`, leaving other environments' sessions
/// and the rest of the profile directory untouched. A missing file is success:
/// the caller asked for the session to be gone, and it is.
pub(crate) fn delete_auth_session_at(token_dir: &Path, env: &Environment) -> Result<()> {
    let path = auth_path_in(token_dir, env)?;
    if path.exists() {
        fs::remove_file(&path)
            .with_context(|| format!("Failed to remove auth session: {}", path.display()))?;
    }
    remove_leftover_temps(&path);
    Ok(())
}

pub(crate) fn save_auth_session_at(
    token_dir: &Path,
    env: &Environment,
    session: &AuthSession,
) -> Result<()> {
    let path = auth_path_in(token_dir, env)?;
    write_secret(&path, serde_json::to_string_pretty(session)?)
}

fn default_token_dir() -> Result<PathBuf> {
    let mut path = dirs::home_dir().context("Could not find home directory")?;
    path.push(".irkless");
    ensure_secret_dir(&path)?;
    Ok(path)
}

/// Where the profile's auth session for `env` is (or would be) stored.
pub(crate) fn auth_session_path(dir: &Path, env: &Environment) -> Result<PathBuf> {
    auth_path_in(dir, env)
}

fn auth_path_in(dir: &Path, env: &Environment) -> Result<PathBuf> {
    ensure_secret_dir(dir)?;
    Ok(dir.join(format!("auth.{}.json", env.label())))
}

fn ensure_secret_dir(path: &Path) -> Result<()> {
    ensure_private_dir(path)
}

fn write_secret(path: &Path, contents: impl AsRef<[u8]>) -> Result<()> {
    replace_private_file(path, contents)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_auth_session_round_trips() {
        let dir = tempfile::TempDir::new().unwrap();
        let new_access = ["new", "access"].join("-");
        let session = AuthSession {
            email: "me@example.com".to_string(),
            access_token: new_access.clone(),
            id_token: Some("id-token".to_string()),
            refresh_token: Some("refresh".to_string()),
            expires_at: 12345,
        };

        save_auth_session_at(dir.path(), &Environment::Qa, &session).unwrap();

        let loaded = load_auth_session_at(dir.path(), &Environment::Qa)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.email, "me@example.com");
        assert_eq!(loaded.access_token, new_access);
        assert_eq!(loaded.refresh_token.as_deref(), Some("refresh"));
    }

    #[test]
    fn session_without_refresh_token_round_trips() {
        let dir = tempfile::TempDir::new().unwrap();
        let session = AuthSession {
            email: "me@example.com".to_string(),
            access_token: "acc".to_string(),
            id_token: Some("idtok".to_string()),
            refresh_token: None,
            expires_at: 12345,
        };

        save_auth_session_at(dir.path(), &Environment::Qa, &session).unwrap();

        let loaded = load_auth_session_at(dir.path(), &Environment::Qa)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.refresh_token, None);
        assert_eq!(loaded.id_token.as_deref(), Some("idtok"));
    }

    #[test]
    fn deleting_a_session_removes_only_that_environment() {
        let dir = tempfile::TempDir::new().unwrap();
        let session = AuthSession {
            email: "me@example.com".to_string(),
            access_token: "acc".to_string(),
            id_token: None,
            refresh_token: Some("refresh".to_string()),
            expires_at: 12345,
        };
        save_auth_session_at(dir.path(), &Environment::Dev, &session).unwrap();
        save_auth_session_at(dir.path(), &Environment::Prod, &session).unwrap();

        delete_auth_session_at(dir.path(), &Environment::Dev).unwrap();

        assert!(
            load_auth_session_at(dir.path(), &Environment::Dev)
                .unwrap()
                .is_none(),
            "the signed-out environment should be gone"
        );
        assert!(
            load_auth_session_at(dir.path(), &Environment::Prod)
                .unwrap()
                .is_some(),
            "signing out of dev must not touch prod"
        );
    }

    #[test]
    fn deleting_a_session_also_removes_interrupted_writes_of_it() {
        let dir = tempfile::TempDir::new().unwrap();
        let leftover = dir.path().join(".auth.qa.json.123-0.tmp");
        fs::write(&leftover, r#"{"refresh_token":"secret"}"#).unwrap();

        delete_auth_session_at(dir.path(), &Environment::Qa).unwrap();

        assert!(!leftover.exists());
    }

    #[test]
    fn deleting_an_absent_session_succeeds() {
        let dir = tempfile::TempDir::new().unwrap();

        delete_auth_session_at(dir.path(), &Environment::Dev).unwrap();
        // Idempotent: a second delete is still not an error.
        delete_auth_session_at(dir.path(), &Environment::Dev).unwrap();
    }

    #[test]
    fn dev_auth_session_round_trips_without_mirroring_a_plain_token() {
        let dir = tempfile::TempDir::new().unwrap();
        let session = AuthSession {
            email: "me@example.com".to_string(),
            access_token: "acc".to_string(),
            id_token: Some("idtok".to_string()),
            refresh_token: Some("refresh".to_string()),
            expires_at: 12345,
        };

        save_auth_session_at(dir.path(), &Environment::Dev, &session).unwrap();

        let loaded = load_auth_session_at(dir.path(), &Environment::Dev)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.id_token.as_deref(), Some("idtok"));
        assert!(!dir.path().join("token.dev").exists());
    }

    #[cfg(unix)]
    #[test]
    fn auth_files_and_directory_are_private() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::TempDir::new().unwrap();
        let session = AuthSession {
            email: "me@example.com".to_string(),
            access_token: "access".to_string(),
            id_token: None,
            refresh_token: Some("refresh".to_string()),
            expires_at: 12345,
        };
        save_auth_session_at(dir.path(), &Environment::Qa, &session).unwrap();

        let dir_mode = fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777;
        let auth_mode = fs::metadata(dir.path().join("auth.qa.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;

        assert_eq!(dir_mode, 0o700);
        assert_eq!(auth_mode, 0o600);
    }

    #[test]
    fn saving_replaces_the_session_file_instead_of_rewriting_it() {
        // Rewriting in place truncates first, so a crash or a full disk
        // leaves half a session. A second name for the old file shows which
        // happened: replaced, it still holds the old session whole.
        let dir = tempfile::TempDir::new().unwrap();
        let mut session = AuthSession {
            email: "me@example.com".to_string(),
            access_token: "old-access".to_string(),
            id_token: None,
            refresh_token: None,
            expires_at: 1,
        };
        save_auth_session_at(dir.path(), &Environment::Qa, &session).unwrap();
        let old = dir.path().join("old");
        fs::hard_link(dir.path().join("auth.qa.json"), &old).unwrap();

        session.access_token = "new-access".to_string();
        save_auth_session_at(dir.path(), &Environment::Qa, &session).unwrap();

        assert!(fs::read_to_string(&old).unwrap().contains("old-access"));
        let now = load_auth_session_at(dir.path(), &Environment::Qa).unwrap();
        assert_eq!(now.unwrap().access_token, "new-access");
    }
}
