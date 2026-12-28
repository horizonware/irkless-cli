//! The signed-in session in memory and on disk: applying it, refreshing it,
//! and noticing that another process signed out or signed in meanwhile.
//!
//! The file decides. A client checks before every request, and again before
//! storing what a refresh returned, that the file still holds
//! the session it started from. If the file is gone, or belongs to another
//! account, this client is finished: it neither refreshes nor writes. Its stale session stays in memory on purpose, so every later
//! request is refused the same way instead of loading whoever signed in next.

use super::token_store::{AuthSession, Stored};
use super::wire::CognitoLoginResponse;
use super::{Client, body, shown_body};
use crate::environment::Environment;
use anyhow::Result;
use log::{debug, info, warn};
use std::future::poll_fn;
use std::pin::pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::Poll;
use std::time::{Duration, Instant};

/// Refresh this long before the token expires.
const REFRESH_MARGIN_SECS: i64 = 120;

/// How long a refused refresh waits for another process to store the session
/// that replaced ours. A refresh token can be good for one use only, and the
/// process that used it first may not have saved the new one yet. If it takes
/// longer, the next request finds it.
const REPLACEMENT_WAIT: Duration = Duration::from_secs(2);

/// Pause between two looks at a running refresh.
const REFRESH_PAUSE: Duration = Duration::from_millis(20);

/// How often one request follows a session another process keeps replacing.
const MAX_ADOPTIONS: usize = 3;

/// Why this client's sign-in is over. Callers tell the cases apart with
/// `err.downcast_ref::<SessionEnded>()`; the text is for the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionEnded {
    /// The profile's sign-in was removed from this device.
    SignedOut,
    /// The profile now holds another account's sign-in.
    OtherAccount,
    /// The server no longer accepts the session.
    Refused,
}

impl std::fmt::Display for SessionEnded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::SignedOut => {
                "You are signed out: this profile's sign-in was removed, for example by \
                 `irkless logout` in another window. Run `irkless login` to sign in again."
            }
            Self::OtherAccount => {
                "This profile was signed in to a different account in another window, so this \
                 session has stopped. Restart irkless to use that account, or run `irkless login`."
            }
            Self::Refused => {
                "Your session has been signed out: the server no longer accepts it. This happens \
                 after a password reset, or after signing out everywhere from another device. \
                 Run `irkless login` to sign in again."
            }
        })
    }
}

impl std::error::Error for SessionEnded {}

/// What one refresh leaves for the requests that waited for it. After a
/// success they find the new session; this is for a failure.
#[derive(Default)]
pub(super) struct RefreshTurn {
    /// When the last refresh failed without ending the session, and why.
    failed: Option<(Instant, String)>,
}

/// Counts a refresh in [`Client::is_refreshing`] until dropped.
struct Refreshing<'a>(&'a AtomicUsize);

impl<'a> Refreshing<'a> {
    fn start(running: &'a AtomicUsize) -> Self {
        running.fetch_add(1, Ordering::Relaxed);
        Self(running)
    }
}

impl Drop for Refreshing<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Client {
    /// Bearer token the Irkless API expects for a Cognito session.
    ///
    /// The backend only trusts the **`id_token`** (that's what the web app
    /// sends); access tokens are rejected with 401. So we present the
    /// `id_token`, falling back to the access token only if a session somehow
    /// lacks one.
    fn session_bearer(session: &AuthSession) -> String {
        session
            .id_token
            .clone()
            .unwrap_or_else(|| session.access_token.clone())
    }

    /// Store a new sign-in, replacing whatever the profile held.
    pub(super) fn save_auth_session(&self, env: &Environment, session: &AuthSession) -> Result<()> {
        self.token_store.save_auth_session(env, session)?;
        self.apply_stored_session(session.clone());
        Ok(())
    }

    pub(super) fn apply_stored_session(&self, session: AuthSession) {
        if let Ok(mut guard) = self.token.lock() {
            *guard = Some(Self::session_bearer(&session));
        }
        if let Ok(mut guard) = self.auth_session.lock() {
            *guard = Some(session);
        }
    }

    fn loaded_session(&self) -> Option<AuthSession> {
        self.auth_session.lock().ok()?.clone()
    }

    /// The CURRENT access token — read after any refresh, never before.
    pub(super) fn current_access_token(&self) -> Option<String> {
        Some(self.loaded_session()?.access_token)
    }

    /// The bearer, but only while it is still valid.
    ///
    /// Anywhere the endpoint is public, a stale bearer is worse than none: the
    /// authenticator rejects the request outright rather than falling through
    /// to the unauthenticated path.
    pub(super) fn unexpired_bearer(&self) -> Option<String> {
        let session = self.loaded_session()?;
        session
            .is_live_at(chrono::Utc::now().timestamp())
            .then(|| Self::session_bearer(&session))
    }

    /// Whether a request made through this client is refreshing its token. Its
    /// future must not be dropped then: the server may already have replaced
    /// the refresh token with one that isn't saved yet. Bounded by the
    /// refresh's own timeout.
    pub(crate) fn is_refreshing(&self) -> bool {
        self.refreshing.load(Ordering::Relaxed) > 0
    }

    /// Whether another process has signed this profile in to another account.
    pub(crate) fn is_replaced(&self) -> bool {
        self.environment
            .zip(self.loaded_session())
            .and_then(|(env, session)| self.token_store.compare(&env, &session).ok())
            .is_some_and(|stored| stored == Stored::OtherAccount)
    }

    /// The email this client signed in with.
    pub(crate) fn signed_in_email(&self) -> Option<String> {
        Some(self.loaded_session()?.email)
    }

    /// Run `call`, a request through this client, until it is done or `stop`
    /// is. `None`: stopped, and `call` was dropped, but not before a refresh
    /// it needed was saved.
    pub(crate) async fn run_until<T>(
        &self,
        call: impl Future<Output = T>,
        stop: impl Future<Output = ()>,
    ) -> Option<T> {
        unless_stopped(|| self.is_refreshing(), call, stop).await
    }

    /// Wait for a running refresh to end, before the program does. The
    /// refresh's own time limit bounds it.
    pub(crate) async fn refresh_finished(&self) {
        while self.is_refreshing() {
            tokio::time::sleep(REFRESH_PAUSE).await;
        }
    }

    /// The account whose stored session the server refused to renew.
    pub(crate) fn refused_account(&self) -> Option<String> {
        let refused = self.refused_session.lock().ok()?;
        Some(refused.as_ref()?.email.clone())
    }

    /// Sign the refused account in again. The new session is stored only over
    /// the refused one: a newer sign-in to the same account is used instead,
    /// and a sign-out or another account's sign-in meanwhile ends this client.
    pub(crate) async fn login_again(&self, password: &str) -> Result<()> {
        let refused = self.refused_session.lock().ok().and_then(|s| s.clone());
        let (Some(env), Some(refused)) = (self.environment, refused) else {
            anyhow::bail!("There is no refused session to replace");
        };
        self.token_store.check_can_store(&env)?;
        let reply = self.request_login(&refused.email, password).await?;
        let next = AuthSession {
            email: refused.email.clone(),
            access_token: reply.access_token,
            id_token: reply.id_token,
            // Never the old one: that is what the server refused.
            refresh_token: reply.refresh_token,
            expires_at: Self::expires_at_from_now(reply.expires_in),
        };
        let found = self.token_store.replace_if_current(&env, &refused, &next)?;
        self.apply_stored_session(still_ours(found)?.unwrap_or(next));
        Ok(())
    }

    /// Make sure the session is ours and lasts a while longer. One refresh at a
    /// time: a refresh token can be good for one use only. Dropping this while
    /// it waits its turn is harmless; see [`Self::is_refreshing`] for later.
    pub(crate) async fn refresh_token_if_due(&self) -> Result<()> {
        let asked = Instant::now();
        let mut turn = None;
        let Some(env) = self.environment else {
            return Ok(());
        };
        let mut session = match self.loaded_session() {
            Some(session) => session,
            None => {
                let Some(stored) = self.token_store.load_auth_session(&env)? else {
                    return Ok(());
                };
                self.apply_stored_session(stored.clone());
                stored
            }
        };
        // One more round: after waiting for the turn everything is looked at again.
        for _ in 0..=MAX_ADOPTIONS {
            let live = session.is_live_at(chrono::Utc::now().timestamp() + REFRESH_MARGIN_SECS);
            // One small file read per request, so a sign-out or a change of
            // account elsewhere ends this client at its next request.
            let found = match self.token_store.compare(&env, &session) {
                Err(e) if live => {
                    warn!("Could not check the stored session: {e:#}");
                    return Ok(());
                }
                found => still_ours(found?)?,
            };
            let replaced = match found {
                Some(newer) => Some(newer),
                None if live => return Ok(()),
                None if self.was_refused(&session) => return Err(SessionEnded::Refused.into()),
                None => {
                    let Some(token) = session.refresh_token.clone() else {
                        debug!("Session expired and has no refresh token; re-login required");
                        return Ok(());
                    };
                    let Some(turn) = &mut turn else {
                        let taken = self.refresh_turn.lock().await;
                        if let Some((at, why)) = &taken.failed
                            && *at > asked
                        {
                            anyhow::bail!("{why}");
                        }
                        turn = Some(taken);
                        session = self.loaded_session().unwrap_or(session);
                        continue;
                    };
                    let refreshed = self.refresh_access_token(&env, &session, &token).await;
                    turn.failed = refreshed
                        .as_ref()
                        .err()
                        .filter(|e| !e.is::<SessionEnded>())
                        .map(|e| (Instant::now(), format!("{e:#}")));
                    refreshed?
                }
            };
            let Some(newer) = replaced else {
                return Ok(());
            };
            debug!("Another process renewed the session; using that one");
            self.apply_stored_session(newer.clone());
            session = newer;
        }
        Ok(())
    }

    /// Exchange the refresh token for new tokens and store them.
    /// `Some`: another process stored a newer session for this account
    /// meanwhile; the caller uses that one instead.
    async fn refresh_access_token(
        &self,
        env: &Environment,
        session: &AuthSession,
        refresh_token: &str,
    ) -> Result<Option<AuthSession>> {
        self.token_store.check_can_store(env)?;
        let _running = Refreshing::start(&self.refreshing);
        let url = format!("{}/auth/cognito/refresh", self.base_url);
        info!("Refreshing the access token for {}", session.email);
        let body = serde_json::json!({
            "email": session.email,
            "refresh_token": refresh_token,
        });
        let resp = self.auth_request(&url)?.json(&body).send().await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = body::read_short_text(resp).await.unwrap_or_default();
            warn!("Token refresh failed: {status} - {}", shown_body(&body));

            // 401/403 is the server refusing the credential itself: revoked,
            // or otherwise dead. Say that signing in fixes it, and don't ask
            // the server again.
            //
            // Narrow on purpose: a 5xx, a timeout or an offline laptop must
            // NOT give up on a perfectly good credential.
            if status == reqwest::StatusCode::UNAUTHORIZED
                || status == reqwest::StatusCode::FORBIDDEN
            {
                return self.replacement_for_refused(env, session).await;
            }

            return Err(anyhow::anyhow!("Token refresh failed: {status}"));
        }

        let refreshed: CognitoLoginResponse = body::read_short_json(resp).await?;
        let next = AuthSession {
            email: session.email.clone(),
            access_token: refreshed.access_token,
            id_token: refreshed.id_token,
            // A server that issues a new refresh token retires the one we
            // just used; one that doesn't expects us to keep it.
            refresh_token: refreshed
                .refresh_token
                .filter(|token| !token.is_empty())
                .or_else(|| Some(refresh_token.to_string())),
            expires_at: Self::expires_at_from_now(refreshed.expires_in),
        };
        let found = self.token_store.replace_if_current(env, session, &next)?;
        if let Some(newer) = still_ours(found)? {
            return Ok(Some(newer));
        }
        self.apply_stored_session(next);
        info!("Token refresh successful");
        Ok(None)
    }

    /// The server refused `session`. The newer session of this account that
    /// another process has stored, or stores shortly; else the sign-in is over
    /// for this client. The file stays: a slower process may be about to
    /// replace the session in it, and does so only if it is still there.
    async fn replacement_for_refused(
        &self,
        env: &Environment,
        session: &AuthSession,
    ) -> Result<Option<AuthSession>> {
        let step = Duration::from_millis(100);
        let mut waited = Duration::ZERO;
        loop {
            match self.token_store.compare(env, session) {
                Ok(Stored::Same) if waited < REPLACEMENT_WAIT => {}
                Ok(Stored::Same) => break,
                Ok(other) => return still_ours(other),
                Err(e) => {
                    warn!("Could not check the stored session: {e:#}");
                    break;
                }
            }
            tokio::time::sleep(step).await;
            waited += step;
        }
        if let Ok(mut refused) = self.refused_session.lock() {
            *refused = Some(session.clone());
        }
        Err(SessionEnded::Refused.into())
    }

    fn was_refused(&self, session: &AuthSession) -> bool {
        self.refused_session
            .lock()
            .is_ok_and(|refused| refused.as_ref() == Some(session))
    }
}

/// `call`, dropped (`None`) once `stop` is done, but never while it renews the
/// sign-in: the server may have replaced the refresh token already, and losing
/// the new one signs the user out. It goes no further than that renewal, which
/// has its own time limit.
pub(crate) async fn unless_stopped<T>(
    refreshing: impl Fn() -> bool,
    call: impl Future<Output = T>,
    stop: impl Future<Output = ()>,
) -> Option<T> {
    let mut call = pin!(call);
    tokio::select! {
        biased;
        done = &mut call => return Some(done),
        () = stop => {}
    }
    while refreshing() {
        // Looked at after every poll, so nothing follows the renewal.
        let step = poll_fn(|cx| match call.as_mut().poll(cx) {
            Poll::Ready(done) => Poll::Ready(Some(done)),
            Poll::Pending if refreshing() => Poll::Pending,
            Poll::Pending => Poll::Ready(None),
        });
        tokio::select! {
            ended = step => return ended,
            // Another request's renewal doesn't wake this one.
            () = tokio::time::sleep(REFRESH_PAUSE) => {}
        }
    }
    None
}

/// `None`: the file still holds our session. `Some`: a newer one for the same
/// account. Error: this client's sign-in is over.
fn still_ours(stored: Stored) -> Result<Option<AuthSession>> {
    match stored {
        Stored::Same => Ok(None),
        Stored::Newer(session) => Ok(Some(session)),
        Stored::Gone => Err(SessionEnded::SignedOut.into()),
        Stored::OtherAccount => Err(SessionEnded::OtherAccount.into()),
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
