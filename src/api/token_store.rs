//! Token and auth-session persistence for API clients.

use super::Client;
use crate::environment::Environment;
use crate::fs_security::{ensure_private_dir, remove_leftover_temps, replace_private_file};
use anyhow::{Context, Result};
use log::warn;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

/// What the auth file holds, seen from a session loaded from it earlier.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Stored {
    /// That very session.
    Same,
    /// Another session of the same account: refreshed or signed in again by
    /// another process.
    Newer(AuthSession),
    /// Nothing: signed out.
    Gone,
    /// Another account's session.
    OtherAccount,
}

/// What signing out found and did to the auth file.
#[derive(Debug)]
pub(crate) struct Taken {
    /// The session that was stored; an error if the file couldn't be read.
    pub session: Result<Option<AuthSession>>,
    /// Whether the file is gone.
    pub removed: Result<()>,
}

#[derive(Debug)]
enum Place {
    DefaultDir,
    Dir(PathBuf),
    /// Nothing is read from or written to disk.
    Nowhere,
}

pub(crate) struct TokenStore {
    place: Place,
}

impl TokenStore {
    pub(crate) const fn default() -> Self {
        Self {
            place: Place::DefaultDir,
        }
    }

    pub(crate) const fn at(token_dir: PathBuf) -> Self {
        Self {
            place: Place::Dir(token_dir),
        }
    }

    /// For a client whose session lives in memory only: it holds no stored
    /// session, finds its own always current, and saves nothing.
    pub(crate) const fn nowhere() -> Self {
        Self {
            place: Place::Nowhere,
        }
    }

    /// Store a new sign-in over whatever is there.
    pub(crate) fn save_auth_session(&self, env: &Environment, session: &AuthSession) -> Result<()> {
        let Some(token_dir) = self.resolved_token_dir()? else {
            return Ok(());
        };
        let _lock = lock_auth(&token_dir, env)?;
        save_auth_session_at(&token_dir, env, session)
    }

    pub(crate) fn load_auth_session(&self, env: &Environment) -> Result<Option<AuthSession>> {
        let Some(token_dir) = self.resolved_token_dir()? else {
            return Ok(None);
        };
        load_auth_session_at(&token_dir, env)
    }

    /// How the stored session relates to `ours`.
    pub(crate) fn compare(&self, env: &Environment, ours: &AuthSession) -> Result<Stored> {
        let Some(token_dir) = self.resolved_token_dir()? else {
            return Ok(Stored::Same);
        };
        compare_at(&token_dir, env, ours)
    }

    /// Store `next`, but only if the file still holds `ours` (the answer is
    /// then [`Stored::Same`]); otherwise change nothing. Check and write are
    /// one step for every process using this lock.
    pub(crate) fn replace_if_current(
        &self,
        env: &Environment,
        ours: &AuthSession,
        next: &AuthSession,
    ) -> Result<Stored> {
        let Some(token_dir) = self.resolved_token_dir()? else {
            return Ok(Stored::Same);
        };
        let _lock = lock_auth(&token_dir, env)?;
        let stored = compare_at(&token_dir, env, ours)?;
        if stored == Stored::Same {
            save_auth_session_at(&token_dir, env, next)?;
        }
        Ok(stored)
    }

    /// Delete the stored session, but only if it is still `ours`.
    pub(crate) fn delete_if_current(
        &self,
        env: &Environment,
        ours: &AuthSession,
    ) -> Result<Stored> {
        let Some(token_dir) = self.resolved_token_dir()? else {
            return Ok(Stored::Same);
        };
        let _lock = lock_auth(&token_dir, env)?;
        let stored = compare_at(&token_dir, env, ours)?;
        if stored == Stored::Same {
            delete_auth_session_at(&token_dir, env)?;
        }
        Ok(stored)
    }

    /// Sign out on this device: read the stored session, then delete the file
    /// whether or not it could be read. A refresh in another process waits
    /// for the lock and then finds the file gone. Holding out for the lock is
    /// not worth leaving a credential behind, so this goes on without it.
    pub(crate) fn take(&self, env: &Environment) -> Result<Taken> {
        let Some(token_dir) = self.resolved_token_dir()? else {
            return Ok(Taken {
                session: Ok(None),
                removed: Ok(()),
            });
        };
        let _lock = lock_auth(&token_dir, env).unwrap_or_else(|e| {
            warn!("Signing out without the lock: {e:#}");
            None
        });
        Ok(Taken {
            session: load_auth_session_at(&token_dir, env),
            removed: delete_auth_session_at(&token_dir, env),
        })
    }

    /// `None`: this store keeps nothing on disk.
    fn resolved_token_dir(&self) -> Result<Option<PathBuf>> {
        Ok(match &self.place {
            Place::DefaultDir => Some(default_token_dir()?),
            Place::Dir(dir) => {
                ensure_secret_dir(dir)?;
                Some(dir.clone())
            }
            Place::Nowhere => None,
        })
    }
}

/// How long to wait for another process to finish with the auth file. It is
/// only ever locked for a read and a write, never across a network call.
const LOCK_WAIT: Duration = Duration::from_secs(2);

/// Take the lock that makes a check of the auth file and the change that
/// depends on it one step across processes. Released when the returned file
/// is dropped. The lock file itself is never deleted: a second one would be a
/// second lock. `None`: the file can't be opened or this filesystem has no
/// file locks. Going on is better than refusing to sign in or refresh: all it
/// risks is overwriting a change another process makes in the instant between
/// the check and the write.
fn lock_auth(token_dir: &Path, env: &Environment) -> Result<Option<File>> {
    let path = token_dir.join(format!("auth.{}.lock", env.label()));
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = match options.open(&path) {
        Ok(file) => file,
        Err(e) => {
            warn!("Going on without the lock {}: {e}", path.display());
            return Ok(None);
        }
    };
    let deadline = Instant::now() + LOCK_WAIT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(TryLockError::WouldBlock) => {
                anyhow::bail!(
                    "another irkless process is holding this profile's sign-in ({}); try again",
                    path.display()
                );
            }
            Err(TryLockError::Error(e)) => {
                warn!("No file lock on {}: {e}", path.display());
                return Ok(None);
            }
        }
    }
}

fn compare_at(token_dir: &Path, env: &Environment, ours: &AuthSession) -> Result<Stored> {
    Ok(match load_auth_session_at(token_dir, env)? {
        None => Stored::Gone,
        Some(stored) if stored == *ours => Stored::Same,
        Some(stored) if stored.email.eq_ignore_ascii_case(&ours.email) => Stored::Newer(stored),
        Some(_) => Stored::OtherAccount,
    })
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
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(e)
                .with_context(|| format!("Failed to read auth session: {}", path.display()));
        }
    };
    let session = serde_json::from_str(&text)
        .with_context(|| format!("Failed to parse auth session: {}", path.display()))?;
    Ok(Some(session))
}

/// Remove the stored session for `env`, leaving other environments' sessions
/// and the rest of the profile directory untouched. A missing file is success:
/// the caller asked for the session to be gone, and it is.
pub(crate) fn delete_auth_session_at(token_dir: &Path, env: &Environment) -> Result<()> {
    let path = auth_path_in(token_dir, env)?;
    remove_leftover_temps(&path);
    match fs::remove_file(&path) {
        Err(e) if e.kind() != ErrorKind::NotFound => {
            Err(e).with_context(|| format!("Failed to remove auth session: {}", path.display()))
        }
        _ => Ok(()),
    }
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

    fn session(email: &str, access: &str) -> AuthSession {
        AuthSession {
            email: email.to_string(),
            access_token: access.to_string(),
            id_token: None,
            refresh_token: Some("refresh".to_string()),
            expires_at: 1,
        }
    }

    #[test]
    fn conditional_changes_touch_only_the_session_they_were_based_on() {
        let env = Environment::Qa;
        let ours = session("me@example.com", "ours");
        let next = session("me@example.com", "next");
        let newer = session("ME@example.com", "newer");
        let other = session("you@example.com", "other");
        for (on_disk, expected) in [
            (None, Stored::Gone),
            (Some(&newer), Stored::Newer(newer.clone())),
            (Some(&other), Stored::OtherAccount),
        ] {
            let dir = tempfile::TempDir::new().unwrap();
            let store = TokenStore::at(dir.path().to_path_buf());
            if let Some(session) = on_disk {
                store.save_auth_session(&env, session).unwrap();
            }
            assert_eq!(store.compare(&env, &ours).unwrap(), expected);
            let replaced = store.replace_if_current(&env, &ours, &next).unwrap();
            assert_eq!(replaced, expected);
            assert_eq!(store.delete_if_current(&env, &ours).unwrap(), expected);
            assert_eq!(store.load_auth_session(&env).unwrap().as_ref(), on_disk);
        }

        let dir = tempfile::TempDir::new().unwrap();
        let store = TokenStore::at(dir.path().to_path_buf());
        store.save_auth_session(&env, &ours).unwrap();
        let replaced = store.replace_if_current(&env, &ours, &next).unwrap();
        assert_eq!(replaced, Stored::Same);
        assert_eq!(store.load_auth_session(&env).unwrap(), Some(next.clone()));
        assert_eq!(store.delete_if_current(&env, &next).unwrap(), Stored::Same);
        assert_eq!(store.load_auth_session(&env).unwrap(), None);
    }

    #[test]
    fn a_change_waits_for_the_lock_and_gives_up_in_bounded_time() {
        let env = Environment::Qa;
        let dir = tempfile::TempDir::new().unwrap();
        let store = TokenStore::at(dir.path().to_path_buf());
        let ours = session("me@example.com", "ours");
        store.save_auth_session(&env, &ours).unwrap();
        let held = lock_auth(dir.path(), &env).unwrap();
        assert!(held.is_some());

        let next = session("me@example.com", "next");
        let err = store.replace_if_current(&env, &ours, &next).unwrap_err();
        assert!(err.to_string().contains("another irkless process"), "{err}");
        assert_eq!(store.load_auth_session(&env).unwrap(), Some(ours.clone()));

        drop(held);
        store.replace_if_current(&env, &ours, &next).unwrap();
        assert_eq!(store.load_auth_session(&env).unwrap(), Some(next));
    }

    #[test]
    fn a_lock_file_that_cannot_be_opened_blocks_nothing() {
        let env = Environment::Qa;
        let dir = tempfile::TempDir::new().unwrap();
        // A directory in its place can't be opened for writing on any system.
        fs::create_dir(dir.path().join("auth.qa.lock")).unwrap();
        let store = TokenStore::at(dir.path().to_path_buf());
        let ours = session("me@example.com", "ours");
        let next = session("me@example.com", "next");

        store.save_auth_session(&env, &ours).unwrap();
        let replaced = store.replace_if_current(&env, &ours, &next).unwrap();
        assert_eq!(replaced, Stored::Same);
        assert_eq!(store.load_auth_session(&env).unwrap(), Some(next.clone()));
        assert_eq!(store.delete_if_current(&env, &next).unwrap(), Stored::Same);
        assert_eq!(store.load_auth_session(&env).unwrap(), None);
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
