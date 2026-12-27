//! `irkless logout`.
//!
//! The credential leaves this device first, before anything touches the
//! network: signing out must not depend on a server answering, and someone who
//! presses Ctrl-C at a hung request must already be signed out here. Only then
//! is the server asked to end the credential, for a bounded time and through a
//! client that cannot write a session back to disk. Which of the two happened
//! is always said: they differ exactly when the reason for signing out is a
//! lost laptop.

use anyhow::Result;
use log::warn;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use crate::api::Client;
use crate::api::token_store::{AuthSession, TokenStore};
use crate::api::wire::SignOutEverywhereResult;
use crate::core::sanitize::sanitize_line;
use crate::environment::Environment;
use crate::profile::ResolvedProfile;

/// The longest wait for the server, per step: signing out everywhere, and
/// signing out this device.
const SERVER_WAIT: Duration = Duration::from_secs(15);

/// Sign out of the active profile + environment.
pub(crate) async fn handle_logout(profile: &ResolvedProfile, everywhere: bool) -> Result<()> {
    let store = TokenStore::at(profile.root_dir.clone());
    let sign_out = SignOut {
        base_url: profile.environment.base_url(),
        env: profile.environment,
        profile: &sanitize_line(profile.display_name()),
        data_dir: &profile.data_dir,
        store: &store,
        everywhere,
        wait: SERVER_WAIT,
    };
    sign_out
        .run(&mut std::io::stdout(), &mut std::io::stderr())
        .await
}

struct SignOut<'a> {
    base_url: String,
    env: Environment,
    profile: &'a str,
    data_dir: &'a Path,
    store: &'a TokenStore,
    everywhere: bool,
    wait: Duration,
}

impl SignOut<'_> {
    /// Output that can't be written (a closed pipe) is dropped: it must not
    /// stop the server from being asked.
    async fn run(self, out: &mut dyn Write, err: &mut dyn Write) -> Result<()> {
        let (out, err) = (&mut BestEffort(out), &mut BestEffort(err));
        let taken = self.store.take(&self.env)?;
        let session = match taken.session {
            Ok(None) => {
                taken.removed?;
                writeln!(
                    out,
                    "Not signed in to {} (profile: {}). Nothing to do.",
                    self.env, self.profile
                )?;
                return Ok(());
            }
            Ok(Some(session)) => Some(session),
            Err(e) => {
                warn!("Signing out with an unreadable session file: {e:#}");
                None
            }
        };
        if taken.removed.is_ok() {
            writeln!(
                out,
                "✓ Signed out of {} on this device (profile: {}).",
                self.env, self.profile
            )?;
        }

        match session {
            Some(session) => self.tell_server(session, out, err).await?,
            None => {
                writeln!(
                    err,
                    "! The saved sign-in was damaged, so the credential couldn't be revoked."
                )?;
                write_still_valid(err)?;
            }
        }

        if has_entries(self.data_dir) {
            writeln!(
                out,
                "Your cached tasks are still on this computer, readable without signing in: {}",
                sanitize_line(&self.data_dir.to_string_lossy())
            )?;
        }
        // Last, so a file that can't be deleted doesn't stop the server from
        // being asked: that is when ending the credential matters most.
        taken.removed
    }

    async fn tell_server(
        &self,
        session: AuthSession,
        out: &mut dyn Write,
        err: &mut dyn Write,
    ) -> Result<()> {
        let refresh_token = session.refresh_token.clone();
        let client = Client::detached(self.base_url.clone(), self.env, session);

        if self.everywhere && self.sign_out_everywhere(&client, out, err).await? {
            return Ok(());
        }

        match within(self.wait, client.logout(refresh_token.as_deref())).await {
            // Not "revoked": the server answers the same when the identity
            // provider refused.
            Ok(true) => writeln!(out, "✓ The server was asked to sign this device out.")?,
            Ok(false) => writeln!(
                out,
                "  No long-lived credential was stored, so there was nothing for the server to end."
            )?,
            Err(e) => {
                writeln!(
                    err,
                    "! The server couldn't be asked to sign this device out: {e:#}"
                )?;
                write_still_valid(err)?;
            }
        }
        Ok(())
    }

    /// `true`: done, including this device's own credential.
    async fn sign_out_everywhere(
        &self,
        client: &Client,
        out: &mut dyn Write,
        err: &mut dyn Write,
    ) -> Result<bool> {
        match within(self.wait, client.sign_out_everywhere()).await {
            // Only a completed sign-out at the identity provider ends THIS
            // device's credential. The route answers 200 even when that was
            // refused, so any other 200 must still sign this device out.
            Ok(result) if result.cognito_signed_out => {
                writeln!(out, "✓ Signed out everywhere: {}.", what_ended(&result))?;
                Ok(true)
            }
            Ok(result) => {
                writeln!(
                    err,
                    "! {}, but the server could not sign out every device.",
                    what_ended(&result)
                )?;
                writeln!(err, "  Other devices may still be signed in.")?;
                Ok(false)
            }
            Err(e) => {
                writeln!(err, "! Sign out everywhere failed: {e:#}")?;
                writeln!(err, "  Other devices may still be signed in.")?;
                Ok(false)
            }
        }
    }
}

/// A writer whose failures are ignored.
struct BestEffort<'a>(&'a mut dyn Write);

impl Write for BestEffort<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = self.0.write_all(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let _ = self.0.flush();
        Ok(())
    }
}

fn what_ended(result: &SignOutEverywhereResult) -> String {
    let sessions = format!("{} session(s) ended", result.sessions_revoked);
    match result.mcp_grants_revoked {
        Some(apps) => format!("{sessions}, {apps} connected app(s) disconnected"),
        None => sessions,
    }
}

fn write_still_valid(err: &mut dyn Write) -> std::io::Result<()> {
    writeln!(
        err,
        "  It may stay valid on the server until it expires. To end it now, run `irkless login`, then `irkless logout --everywhere`."
    )
}

async fn within<T>(wait: Duration, call: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(wait, call)
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("no answer after {} s", wait.as_secs())))
}

fn has_entries(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::test_server::{serve_nothing, serve_seq, serve_status_after};
    use std::time::Instant;

    /// Refuses instantly: a stand-in for "the server is not there".
    const UNREACHABLE: &str = "http://127.0.0.1:1";
    const DONE: &str = r#"{"message":"Logged out successfully"}"#;

    struct Fixture {
        dir: tempfile::TempDir,
        store: TokenStore,
    }

    impl Fixture {
        fn signed_in(expires_in: i64) -> Self {
            let dir = tempfile::TempDir::new().unwrap();
            let store = TokenStore::at(dir.path().join("profile"));
            let session = AuthSession {
                email: "me@example.com".to_string(),
                access_token: "acc".to_string(),
                id_token: Some("idtok".to_string()),
                refresh_token: Some("stored-refresh".to_string()),
                expires_at: chrono::Utc::now().timestamp() + expires_in,
            };
            store.save_auth_session(&Environment::Qa, &session).unwrap();
            store
                .save_auth_session(&Environment::Prod, &session)
                .unwrap();
            std::fs::create_dir(dir.path().join("data")).unwrap();
            std::fs::write(dir.path().join("data/tasks.json"), "[]").unwrap();
            Self { dir, store }
        }

        fn auth_file(&self) -> std::path::PathBuf {
            self.dir.path().join("profile/auth.qa.json")
        }

        /// Runs the sign-out; returns everything printed (stdout, stderr).
        async fn sign_out(&self, base_url: &str, everywhere: bool) -> (String, String) {
            let data_dir = self.dir.path().join("data");
            let (mut out, mut err) = (Vec::new(), Vec::new());
            SignOut {
                base_url: base_url.to_string(),
                env: Environment::Qa,
                profile: "Default",
                data_dir: &data_dir,
                store: &self.store,
                everywhere,
                wait: Duration::from_secs(2),
            }
            .run(&mut out, &mut err)
            .await
            .expect("signing out succeeds locally whatever the server does");
            assert!(!self.auth_file().exists(), "the credential must be gone");
            (
                String::from_utf8(out).unwrap(),
                String::from_utf8(err).unwrap(),
            )
        }
    }

    #[tokio::test]
    async fn an_unreachable_server_does_not_stop_the_sign_out() {
        for everywhere in [false, true] {
            let f = Fixture::signed_in(3600);
            let (out, err) = f.sign_out(UNREACHABLE, everywhere).await;
            assert!(out.contains("Signed out of qa on this device"), "{out}");
            assert!(err.contains("may stay valid on the server"), "{err}");
            assert_eq!(err.contains("Other devices"), everywhere, "{err}");
        }
    }

    #[tokio::test]
    async fn a_hanging_server_is_given_up_on() {
        for everywhere in [false, true] {
            let (base, _server) = serve_nothing().await;
            let f = Fixture::signed_in(3600);
            let started = Instant::now();
            let (_, err) = f.sign_out(&base, everywhere).await;
            assert!(started.elapsed() < Duration::from_secs(15));
            assert!(err.contains("no answer after 2 s"), "{err}");
        }
    }

    #[tokio::test]
    async fn the_credential_is_gone_before_the_server_answers() {
        let (base, received, answer) = serve_status_after("200 OK", DONE).await;
        let f = Fixture::signed_in(3600);
        tokio::join!(f.sign_out(&base, false), async {
            received.await.unwrap();
            assert!(!f.auth_file().exists());
            answer.send(()).unwrap();
        });
    }

    #[tokio::test]
    async fn signing_out_everywhere_never_stores_the_refreshed_session() {
        let (base, server) = serve_seq(vec![
            r#"{"access_token":"fresh","id_token":"fresh-id","expires_in":3600}"#,
            r#"{"sessions_revoked":1,"cognito_signed_out":true}"#,
        ])
        .await;
        let f = Fixture::signed_in(-10);
        f.sign_out(&base, true).await;
        let seen = server.await.unwrap();
        assert_eq!(seen.len(), 2, "a refresh, then the sign-out: {seen:?}");
        assert!(seen[1].contains("fresh"), "{}", seen[1]);
    }

    #[tokio::test]
    async fn a_damaged_file_is_removed_and_explained() {
        let f = Fixture::signed_in(3600);
        let text = std::fs::read_to_string(f.auth_file()).unwrap();
        std::fs::write(f.auth_file(), &text[..text.len() - 3]).unwrap();
        let (out, err) = f.sign_out(UNREACHABLE, false).await;
        assert!(out.contains("Signed out of qa on this device"), "{out}");
        assert!(err.contains("couldn't be revoked"), "{err}");
    }

    #[tokio::test]
    async fn a_refused_global_sign_out_still_signs_this_device_out() {
        let (base, server) = serve_seq(vec![
            r#"{"sessions_revoked":0,"cognito_signed_out":false}"#,
            DONE,
        ])
        .await;
        let f = Fixture::signed_in(3600);
        let (out, err) = f.sign_out(&base, true).await;
        let seen = server.await.unwrap();
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert!(seen[1].starts_with("POST /auth/logout"), "{}", seen[1]);
        assert!(seen[1].contains("stored-refresh"), "{}", seen[1]);
        assert!(err.contains("Other devices may still"), "{err}");
        assert!(!out.contains("everywhere"), "{out}");
    }

    #[tokio::test]
    async fn a_completed_global_sign_out_needs_no_second_request() {
        let (base, server) =
            serve_seq(vec![r#"{"sessions_revoked":3,"cognito_signed_out":true}"#]).await;
        let f = Fixture::signed_in(3600);
        let (out, err) = f.sign_out(&base, true).await;
        assert_eq!(server.await.unwrap().len(), 1);
        assert!(out.contains("Signed out everywhere: 3 session(s)"), "{out}");
        assert_eq!(err, "");
    }

    #[tokio::test]
    async fn the_server_is_asked_even_when_nothing_can_be_printed() {
        struct Closed;
        impl Write for Closed {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
        }
        let (base, server) = serve_seq(vec![DONE]).await;
        let f = Fixture::signed_in(3600);
        SignOut {
            base_url: base,
            env: Environment::Qa,
            profile: "Default",
            data_dir: f.dir.path(),
            store: &f.store,
            everywhere: false,
            wait: Duration::from_secs(5),
        }
        .run(&mut Closed, &mut Closed)
        .await
        .unwrap();
        assert_eq!(server.await.unwrap().len(), 1);
        assert!(!f.auth_file().exists());
    }

    /// macOS: an immutable directory refuses the chmod and the delete.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn the_server_is_asked_even_when_the_folder_cannot_be_changed() {
        let chflags = |flag: &str, path: &Path| {
            let done = std::process::Command::new("chflags")
                .arg(flag)
                .arg(path)
                .status();
            assert!(done.unwrap().success());
        };
        let (base, server) = serve_seq(vec![DONE]).await;
        let f = Fixture::signed_in(3600);
        let folder = f.dir.path().join("profile");
        // Not private yet, so a chmod would be attempted.
        let open = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&folder, open).unwrap();
        chflags("uchg", &folder);
        let result = SignOut {
            base_url: base,
            env: Environment::Qa,
            profile: "Default",
            data_dir: f.dir.path(),
            store: &f.store,
            everywhere: false,
            wait: Duration::from_secs(5),
        }
        .run(&mut Vec::new(), &mut Vec::new())
        .await;
        chflags("nouchg", &folder);

        assert_eq!(server.await.unwrap().len(), 1, "the server is asked");
        let err = result.unwrap_err().to_string();
        assert!(err.contains("Failed to remove"), "still reported: {err}");
    }

    #[tokio::test]
    async fn an_accepted_sign_out_does_not_claim_a_revocation() {
        let (base, _server) = serve_seq(vec![DONE]).await;
        let f = Fixture::signed_in(3600);
        let (out, err) = f.sign_out(&base, false).await;
        assert!(out.contains("asked to sign this device out"), "{out}");
        assert!(!out.contains("revoked"), "{out}");
        assert_eq!(err, "");
    }

    #[tokio::test]
    async fn disconnected_apps_are_reported_when_the_server_says_so() {
        let (base, _server) = serve_seq(vec![
            r#"{"sessions_revoked":3,"cognito_signed_out":true,"mcp_grants_revoked":2}"#,
        ])
        .await;
        let f = Fixture::signed_in(3600);
        let (out, _) = f.sign_out(&base, true).await;
        assert!(
            out.contains("3 session(s) ended, 2 connected app(s) disconnected."),
            "{out}"
        );
    }

    #[tokio::test]
    async fn the_output_says_where_the_cached_tasks_are() {
        let f = Fixture::signed_in(3600);
        let (out, _) = f.sign_out(UNREACHABLE, false).await;
        let data_dir = f.dir.path().join("data");
        assert!(out.contains(&data_dir.display().to_string()), "{out}");
        assert!(data_dir.join("tasks.json").exists(), "nothing is purged");
    }

    #[tokio::test]
    async fn other_environments_stay_signed_in_and_a_second_sign_out_is_a_no_op() {
        let f = Fixture::signed_in(3600);
        f.sign_out(UNREACHABLE, false).await;
        let prod = f.store.load_auth_session(&Environment::Prod).unwrap();
        assert!(prod.is_some());
        let (out, err) = f.sign_out(UNREACHABLE, false).await;
        assert!(out.contains("Not signed in to qa"), "{out}");
        assert_eq!(err, "");
    }
}
