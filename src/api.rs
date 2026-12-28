//! API client for the Irkless backend.
//!
//! Contains the HTTP client, authentication, and request methods.
//! Data models are in the `models` module.

mod attachments;
pub(crate) use attachments::{AttachmentMissing, AttachmentTooLarge, DownloadLimit};
mod body;
mod export;
pub(crate) use export::ExportBody;
mod http;
mod recurrence;
mod refusal;
pub(crate) mod session;
#[cfg(test)]
pub(crate) mod test_server;
pub(crate) mod token_store;
pub(crate) mod wire;

use crate::core::account::AccountStanding;
use crate::core::entity::EntityKind;
use crate::core::sanitize::sanitize_line;
use crate::environment::Environment;
use crate::models::{Area, Project, Tag, Task, User};
use anyhow::{Context, Result};
use http::{AUTH_TIMEOUT, Http, Lane};
use log::{debug, info, warn};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::fs;
use std::sync::Mutex;
use token_store::{AuthSession, TokenStore};
use wire::{CognitoLoginResponse, SignOutEverywhereResult, SyncData};

/// Response header on `HEAD /api/sync/status` carrying the server's trash
/// retention window in days (shipped by `add-trash-retention-purge`).
pub(crate) const TRASH_RETENTION_HEADER: &str = "x-irkless-trash-retention-days";

/// Response header on `/api/sync/status` (HEAD and GET) carrying the user's
/// data generation (app openspec `add-tutorial-sample-data`).
pub(crate) const DATA_GENERATION_HEADER: &str = "x-irkless-data-generation";

/// Request header on every API call carrying the user's local calendar day
/// (`YYYY-MM-DD`). The server materialises recurring occurrences on it
/// (`LocalDateResolver`); without it, on the UTC day (Parity
/// `recur-local-date`).
pub(crate) const LOCAL_DATE_HEADER: &str = "x-irkless-local-date";

/// Request header on every API call naming this client as `cli/<semver>`.
/// The server logs it per request and can refuse versions below a configured
/// minimum with 426 (`X-Irkless-Min-Version`). Identification, not security:
/// any HTTP client can send it.
pub(crate) const CLIENT_HEADER: &str = "x-irkless-client";

/// This build's `CLIENT_HEADER` value.
fn client_header_value() -> String {
    format!("cli/{}", env!("CARGO_PKG_VERSION"))
}

/// `irkless-cli/<ver> (<os>; <arch>)`, for server logs only (the server
/// gates on `CLIENT_HEADER`, never on this).
fn user_agent_value() -> String {
    format!(
        "irkless-cli/{} ({}; {})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

/// Today's local date in the `LOCAL_DATE_HEADER` format.
fn local_date_header_value() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// What one `HEAD /api/sync/status` probe told us.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SyncStatusProbe {
    pub etag: Option<String>,
    /// Present once the backend advertises the window; absent until then.
    pub trash_retention_days: Option<u32>,
    /// The user's rank epoch (`X-Irkless-Rank-Epoch`: bucket `0`/`1`/`2`);
    /// absent from an old backend or when a proxy stripped the header.
    pub rank_epoch: Option<char>,
    /// The user's data generation (`X-Irkless-Data-Generation`); absent from
    /// an old backend or when a proxy stripped the header.
    pub data_generation: Option<u64>,
}

/// A data generation is a non-negative integer; anything else is no value.
pub(crate) fn parse_data_generation(value: &str) -> Option<u64> {
    let text = value.trim();
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// `DELETE /api/trash/empty` reply: `{success, tasks, projects}`.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub(crate) struct EmptyTrashResult {
    #[serde(default)]
    pub success: bool,
    #[serde(default)]
    pub tasks: usize,
    #[serde(default)]
    pub projects: usize,
}

#[allow(clippy::struct_field_names)]
pub(crate) struct Client {
    base_url: String,
    /// `Err`: the HTTP clients couldn't be set up (no usable TLS); every
    /// request reports it.
    http: std::result::Result<Http, String>,
    environment: Option<Environment>,
    token: Mutex<Option<String>>,
    auth_session: Mutex<Option<AuthSession>>,
    token_store: TokenStore,
    /// The session the server last refused to refresh. Not asked again.
    refused_session: Mutex<Option<AuthSession>>,
    /// Token refreshes running now: see [`Client::is_refreshing`].
    refreshing: std::sync::atomic::AtomicUsize,
    /// Held during a token refresh, so requests at the same time share one.
    refresh_turn: tokio::sync::Mutex<session::RefreshTurn>,
}

impl Client {
    pub(crate) fn new(base_url: String) -> Self {
        Self {
            base_url,
            http: Http::new().map_err(|e| e.to_string()),
            environment: None,
            token: Mutex::new(None),
            auth_session: Mutex::new(None),
            token_store: TokenStore::default(),
            refused_session: Mutex::new(None),
            refreshing: std::sync::atomic::AtomicUsize::new(0),
            refresh_turn: tokio::sync::Mutex::default(),
        }
    }

    pub(crate) const fn with_environment(mut self, env: Environment) -> Self {
        self.environment = Some(env);
        self
    }

    pub(crate) fn with_token_dir(mut self, token_dir: std::path::PathBuf) -> Self {
        self.token_store = TokenStore::at(token_dir);
        self
    }

    /// A client for `session` that keeps it in memory only: it can refresh and
    /// sign out, and can never put a session back on disk.
    pub(crate) fn detached(base_url: String, env: Environment, session: AuthSession) -> Self {
        let mut client = Self::new(base_url).with_environment(env);
        client.token_store = TokenStore::nowhere();
        client.apply_stored_session(session);
        client
    }

    fn expires_at_from_now(expires_in: Option<i64>) -> i64 {
        chrono::Utc::now().timestamp() + expires_in.unwrap_or(3600)
    }

    /// Login via the backend's Cognito endpoint — the same flow in every
    /// environment.
    ///
    /// Dev used to sign in through Symfony's `json_login` (`POST /api/login`,
    /// lexik JWT). That path is dead: dev now emulates AWS with Floci, so
    /// `CognitoAuthenticator` is enabled locally and its `supports()` claims
    /// *every* `Bearer` request — a lexik JWT is taken as a Cognito token and
    /// rejected. Floci implements the pool, so the Cognito flow works locally
    /// end to end (login, refresh, JWKS validation) and dev is no longer a
    /// special case.
    pub(crate) async fn login(
        &mut self,
        email: &str,
        password: &str,
        env: &Environment,
    ) -> Result<()> {
        self.login_cognito(email, password, env).await
    }

    /// Cognito login via backend's /api/auth/cognito/login endpoint.
    async fn login_cognito(
        &mut self,
        email: &str,
        password: &str,
        env: &Environment,
    ) -> Result<()> {
        let cognito_resp = self.request_login(email, password).await?;

        // Cognito doesn't always hand back a refresh token. When it does,
        // use it. When it doesn't, carry over a previously-stored refresh
        // token for the *same* account so auto-refresh keeps working rather
        // than clobbering it. Either way persist the session — the id_token
        // authenticates for its ~1h lifetime, so persisting it lets a
        // separate `irkless <cmd>` run reuse the login instead of failing.
        let refresh_token = cognito_resp.refresh_token.clone().or_else(|| {
            self.token_store
                .load_auth_session(env)
                .ok()
                .flatten()
                .filter(|prev| prev.email == email)
                .and_then(|prev| prev.refresh_token)
        });
        if refresh_token.is_none() {
            warn!(
                "Cognito login returned no refresh token and none was stored; session will expire in ~1h with no auto-refresh"
            );
        }
        let session = AuthSession {
            email: email.to_string(),
            access_token: cognito_resp.access_token.clone(),
            id_token: cognito_resp.id_token.clone(),
            refresh_token,
            expires_at: Self::expires_at_from_now(cognito_resp.expires_in),
        };
        self.save_auth_session(env, &session)?;
        info!("Cognito login successful, session saved");
        Ok(())
    }

    /// Exchange a password for tokens; stores nothing.
    async fn request_login(&self, email: &str, password: &str) -> Result<CognitoLoginResponse> {
        let url = format!("{}/auth/cognito/login", self.base_url);
        info!("Attempting Cognito login for: {email}");
        let body = serde_json::json!({ "email": email, "password": password });
        let resp = self.auth_request(&url)?.json(&body).send().await?;

        if !resp.status().is_success() {
            // Only the wording: the typed cause would print the raw reply
            // under it.
            let refused = refusal::explained("Sign-in", resp).await;
            return Err(anyhow::anyhow!("{refused}"));
        }

        body::read_short_json(resp)
            .await
            .context("Failed to parse Cognito login response")
    }

    /// Ask the server to revoke this device's credential.
    ///
    /// Deliberately does NOT go through `authed_request_builder`: that would
    /// refresh the access token first, and this endpoint is `PUBLIC_ACCESS`
    /// precisely so it works when refreshing is impossible — an expired
    /// session, a revoked token, a network that only just came back. Refusing
    /// to revoke because we could not first refresh would fail exactly the
    /// user who most needs the revocation.
    ///
    /// A bearer is attached only when the loaded session has NOT expired. The
    /// route is `PUBLIC_ACCESS`, but `CognitoAuthenticator::supports()` claims
    /// every `Bearer` request, so presenting a stale `id_token` turns the public
    /// endpoint into a 401 before the controller ever runs — and revocation,
    /// the entire point of the call, silently does not happen. Verified live:
    /// an expired session produced `401 authentication_failed / Invalid token:
    /// Expired token`, and the refresh token was still valid afterwards.
    ///
    /// A fresh bearer is still worth sending: the server only deletes the
    /// stored session rows for an authenticated caller. Without one the Cognito
    /// token is still revoked, which is the part that matters.
    ///
    /// Returns whether a refresh token was actually presented. A success says
    /// only that the server took the request: it answers 200 even when the
    /// identity provider refused to revoke the token.
    pub(crate) async fn logout(&self, refresh_token: Option<&str>) -> Result<bool> {
        let url = format!("{}/auth/logout", self.base_url);
        let body = refresh_token.map_or_else(
            || serde_json::json!({}),
            |token| serde_json::json!({ "refresh_token": token }),
        );

        let mut request = self.auth_request(&url)?.json(&body);
        if let Some(token) = self.unexpired_bearer() {
            request = request.bearer_auth(token);
        }

        let resp = request.send().await?;
        if !resp.status().is_success() {
            return Err(anyhow::anyhow!("the server answered {}", resp.status()));
        }

        Ok(refresh_token.is_some())
    }

    /// End every session this user holds, on every device, and ask Cognito to
    /// do the same.
    ///
    /// The **access** token goes in the body and the `id_token` rides the
    /// `Authorization` header. They are not interchangeable: the route is
    /// authenticated, and `CognitoAuthenticator` trusts only an `id_token` — but
    /// Cognito's `globalSignOut` refuses one, so the body carries the access
    /// token it will accept. Sending either in the other's place fails with an
    /// error that does not name the cause.
    pub(crate) async fn sign_out_everywhere(&self) -> Result<SignOutEverywhereResult> {
        let url = format!("{}/auth/sign-out-everywhere", self.base_url);
        // Build the request FIRST: `authed_request_builder` may refresh, which
        // replaces the stored access token. Reading the token before that call
        // sends Cognito the one that just expired — it answers NotAuthorized,
        // the route still returns 200 with `cognito_signed_out: false`, and
        // nothing is revoked. Measured, not theorised.
        let request = self
            .authed_request_builder(reqwest::Method::POST, &url)
            .await?;
        let access_token = self
            .current_access_token()
            .ok_or_else(|| anyhow::anyhow!("no access token available; run irkless login"))?;
        let resp = request
            .timeout(AUTH_TIMEOUT)
            .json(&serde_json::json!({ "access_token": access_token }))
            .send()
            .await?;

        if !resp.status().is_success() {
            return Err(anyhow::anyhow!("the server answered {}", resp.status()));
        }

        // Missing fields default (see `SignOutEverywhereResult`), but a body
        // that isn't that object at all is an error, not a silent "0 sessions,
        // not signed out" that reads like the server's verdict.
        let body = body::read_short_text(resp).await?;
        serde_json::from_str(&body).map_err(|e| {
            warn!("sign-out-everywhere: unreadable 200 body: {e}");
            anyhow::anyhow!("the server's reply couldn't be read")
        })
    }

    pub(crate) async fn get_current_user(&self) -> Result<User> {
        let url = format!("{}/users/me", self.base_url);
        debug!("Fetching current user from: {url}");
        let resp = self
            .authed_request_builder(reqwest::Method::GET, &url)
            .await?
            .send()
            .await?;

        if !resp.status().is_success() {
            return Err(anyhow::anyhow!(
                "Failed to get current user: {}",
                resp.status()
            ));
        }

        let user: User = body::read_json(resp).await?;
        Ok(user)
    }

    /// Every API request starts here, so each carries the local date header
    /// (read per request: a session can outlive midnight) and identifies
    /// this client (`CLIENT_HEADER`, `User-Agent`).
    fn request(
        &self,
        lane: Lane,
        method: reqwest::Method,
        url: &str,
    ) -> Result<reqwest::RequestBuilder> {
        let http = self
            .http
            .as_ref()
            .map_err(|e| anyhow::anyhow!("could not set up the HTTP client: {e}"))?;
        Ok(http
            .lane(lane)
            .request(method, url)
            .header(reqwest::header::USER_AGENT, user_agent_value())
            .header(CLIENT_HEADER, client_header_value())
            .header(LOCAL_DATE_HEADER, local_date_header_value()))
    }

    /// A sign-in request: no bearer, bounded as a whole.
    fn auth_request(&self, url: &str) -> Result<reqwest::RequestBuilder> {
        Ok(self
            .request(Lane::Standard, reqwest::Method::POST, url)?
            .timeout(AUTH_TIMEOUT))
    }

    fn loaded_token(&self) -> Option<String> {
        self.token.lock().ok().and_then(|guard| guard.clone())
    }

    async fn authed_request_builder(
        &self,
        method: reqwest::Method,
        url: &str,
    ) -> Result<reqwest::RequestBuilder> {
        self.authed_request_on(Lane::Standard, method, url).await
    }

    async fn authed_request_on(
        &self,
        lane: Lane,
        method: reqwest::Method,
        url: &str,
    ) -> Result<reqwest::RequestBuilder> {
        self.refresh_token_if_due().await?;
        let token = self
            .loaded_token()
            .ok_or_else(|| anyhow::anyhow!("authentication required; run irkless login"))?;
        Ok(self.request(lane, method, url)?.bearer_auth(token))
    }

    /// Fetch all entities in one call via the sync endpoint.
    /// This is the primary data fetch method — matches how the frontend loads data.
    pub(crate) async fn fetch_sync_data(&self) -> Result<SyncData> {
        // Full snapshot endpoint: /sync/changes caps `since` to the last 90
        // days and 400s the old `since=1970` sentinel (`since_too_old`).
        let url = format!("{}/sync/full", self.base_url);
        debug!("Fetching sync data from: {url}");
        let resp = self
            .authed_request_builder(reqwest::Method::GET, &url)
            .await?
            .send()
            .await?;

        if !resp.status().is_success() {
            warn!("Fetch sync data failed: {}", resp.status());
            return Err(response_error("Fetch sync data", resp).await);
        }

        let text = body::read_text(resp).await?;
        let sync_data: SyncData = match serde_json::from_str(&text) {
            Ok(d) => d,
            Err(e) => {
                warn!("Failed to parse sync data: {e}");
                debug!("Raw JSON: {}", shown_body(&text));
                return Err(anyhow::anyhow!("Failed to parse sync data: {e}"));
            }
        };

        info!(
            "Sync complete: {} tasks, {} projects, {} areas, {} tags",
            sync_data.tasks.len(),
            sync_data.projects.len(),
            sync_data.areas.len(),
            sync_data.tags.len()
        );
        Ok(sync_data)
    }

    /// Check sync status via HEAD /api/sync/status — returns the `ETag` and
    /// the trash retention window the server advertises, when present.
    pub(crate) async fn check_sync_status(&self) -> Result<SyncStatusProbe> {
        let url = format!("{}/sync/status", self.base_url);
        let resp = self
            .authed_request_builder(reqwest::Method::HEAD, &url)
            .await?
            .send()
            .await?;

        if !resp.status().is_success() {
            return Err(response_error("Sync status check", resp).await);
        }

        let etag = resp
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim_matches('"').to_string());
        let trash_retention_days = resp
            .headers()
            .get(TRASH_RETENTION_HEADER)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u32>().ok());
        let rank_epoch = resp
            .headers()
            .get(crate::core::rank::RANK_EPOCH_HEADER)
            .and_then(|v| v.to_str().ok())
            .and_then(crate::core::rank::epoch::parse_rank_epoch);
        let data_generation = resp
            .headers()
            .get(DATA_GENERATION_HEADER)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_data_generation);
        Ok(SyncStatusProbe {
            etag,
            trash_retention_days,
            rank_epoch,
            data_generation,
        })
    }

    /// Permanently delete every trashed task and project on the server
    /// (`DELETE /api/trash/empty`). 404-tolerant like `delete_entity`, so a
    /// backend without the endpoint reads as "nothing to empty".
    pub(crate) async fn empty_trash(&self) -> Result<EmptyTrashResult> {
        let url = format!("{}/trash/empty", self.base_url);
        let resp = self
            .authed_request_builder(reqwest::Method::DELETE, &url)
            .await?
            .send()
            .await?;

        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(EmptyTrashResult::default());
        }
        if !resp.status().is_success() {
            return Err(response_error("empty trash", resp).await);
        }
        let text = body::read_text(resp).await?;
        if text.trim().is_empty() {
            return Ok(EmptyTrashResult::default());
        }
        serde_json::from_str(&text).context("Failed to parse empty-trash response")
    }

    /// Fetch entities changed since a given timestamp.
    pub(crate) async fn fetch_changes_since(&self, since: &str) -> Result<SyncData> {
        let url = format!("{}/sync/changes", self.base_url);
        debug!("Fetching changes since {since}");
        let resp = self
            .authed_request_builder(reqwest::Method::GET, &url)
            .await?
            .query(&[("since", since)])
            .send()
            .await?;

        if !resp.status().is_success() {
            return Err(response_error(&format!("fetch changes since {since}"), resp).await);
        }

        let text = body::read_text(resp).await?;
        let sync_data: SyncData = serde_json::from_str(&text)
            .with_context(|| format!("Failed to parse sync changes response since {since}"))?;
        Ok(sync_data)
    }

    /// Delete a generic entity by closed entity kind and ID.
    pub(crate) async fn delete_entity(&self, kind: EntityKind, id: &str) -> Result<()> {
        let entity_type = kind.as_api_path();
        let url = format!("{}/{}/{}", self.base_url, entity_type, id);
        let resp = self
            .authed_request_builder(reqwest::Method::DELETE, &url)
            .await?
            .send()
            .await?;

        if !resp.status().is_success() && resp.status() != reqwest::StatusCode::NOT_FOUND {
            return Err(response_error(&format!("Delete {entity_type}"), resp).await);
        }
        Ok(())
    }

    /// The account's standing from `GET /api/users/me/billing` (allowlisted
    /// past the 402 gate, so it answers lapsed and locked accounts too).
    /// `Ok(None)`: the backend predates the entitlement contract.
    pub(crate) async fn fetch_account_standing(&self) -> Result<Option<AccountStanding>> {
        let url = format!("{}/users/me/billing", self.base_url);
        let resp = self
            .authed_request_builder(reqwest::Method::GET, &url)
            .await?
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(response_error("fetch billing summary", resp).await);
        }
        let body: serde_json::Value = body::read_json(resp)
            .await
            .context("Failed to parse the billing summary")?;
        Ok(AccountStanding::from_billing(&body))
    }

    /// Upsert a generic entity (PUT /{`entity_type}/{id`}).
    /// Backend has `allowCreate: true` on PUT — acts as idempotent upsert.
    /// Client-generated UUID is in the URL; body must NOT include `id`.
    pub(crate) async fn upsert_entity<T, B>(&self, kind: EntityKind, id: &str, data: B) -> Result<T>
    where
        T: DeserializeOwned,
        B: Serialize,
    {
        let entity_type = kind.as_api_path();
        let url = format!("{}/{}/{}", self.base_url, entity_type, id);
        let resp = self
            .authed_request_builder(reqwest::Method::PUT, &url)
            .await?
            .json(&data)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(response_error(&format!("upsert {entity_type}/{id}"), resp).await);
        }
        let result: T = body::read_json(resp)
            .await
            .with_context(|| format!("Failed to parse upsert {entity_type}/{id} response"))?;
        Ok(result)
    }
}

async fn response_error(operation: &str, resp: reqwest::Response) -> anyhow::Error {
    let status = resp.status();
    let body = match body::read_short_text(resp).await {
        Ok(text) => cap_response_body(&text),
        Err(e) => format!("<failed to read response body: {e}>"),
    };
    response_error_from_parts(operation, status, &body)
}

fn response_error_from_parts(
    operation: &str,
    status: reqwest::StatusCode,
    body: &str,
) -> anyhow::Error {
    anyhow::Error::new(HttpStatusError {
        operation: operation.to_string(),
        status,
        body: body.to_string(),
    })
}

/// A non-success HTTP response, kept typed so a caller can tell the server
/// refusing a request (e.g. a plan PUT naming a foreign id) from a transport
/// failure worth retrying.
#[derive(Debug)]
pub(crate) struct HttpStatusError {
    pub operation: String,
    pub status: reqwest::StatusCode,
    pub body: String,
}

impl std::fmt::Display for HttpStatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let operation = sanitize_line(&self.operation);
        if self.status == reqwest::StatusCode::UPGRADE_REQUIRED {
            // The server's minimum-version gate: say what to do, not the body.
            let minimum = serde_json::from_str::<serde_json::Value>(&self.body)
                .ok()
                .and_then(|v| v.get("minimumVersion")?.as_str().map(str::to_string));
            write!(
                f,
                "{operation} failed: this version of the Irkless CLI ({}) is no longer supported; please upgrade",
                env!("CARGO_PKG_VERSION")
            )?;
            return match minimum {
                Some(min) => write!(f, " to {} or later", sanitize_line(&min)),
                None => Ok(()),
            };
        }
        if self.status.is_redirection() {
            // Never followed (see `http`), so the body says nothing useful.
            return write!(
                f,
                "{operation} failed: the server answered with a redirect ({}), which the CLI does not follow",
                self.status
            );
        }
        write!(
            f,
            "{} failed: {}; response body: {}",
            operation,
            self.status,
            sanitize_line(&self.body)
        )
    }
}

impl std::error::Error for HttpStatusError {}

/// Whether `err` is the server rejecting the request body (400 / 422) —
/// resending the same body can never succeed.
pub(crate) fn is_rejected_request(err: &anyhow::Error) -> bool {
    err.downcast_ref::<HttpStatusError>().is_some_and(|e| {
        matches!(
            e.status,
            reqwest::StatusCode::BAD_REQUEST | reqwest::StatusCode::UNPROCESSABLE_ENTITY
        )
    })
}

/// The account standing a 402 from the write gate reports
/// (`account_expired` / `account_locked`), or `None` for any other error.
/// `is_read`: the request was a GET/HEAD, so a bodyless 402 means locked.
pub(crate) fn account_refusal(err: &anyhow::Error, is_read: bool) -> Option<AccountStanding> {
    let http = err.downcast_ref::<HttpStatusError>()?;
    if http.status != reqwest::StatusCode::PAYMENT_REQUIRED {
        return None;
    }
    AccountStanding::from_refusal(&http.body, is_read)
}

/// A server's reply as shown in an error or the log: capped, on one line and
/// without control characters.
fn shown_body(body: &str) -> String {
    sanitize_line(&cap_response_body(body))
}

fn cap_response_body(body: &str) -> String {
    const MAX_RESPONSE_BODY_CHARS: usize = 500;
    let mut chars = body.chars();
    let capped: String = chars.by_ref().take(MAX_RESPONSE_BODY_CHARS).collect();
    if chars.next().is_some() {
        format!("{capped}...[truncated]")
    } else {
        capped
    }
}

// Mock data structures for loading from JSON file
#[derive(Debug, Deserialize)]
pub(crate) struct MockData {
    pub tasks: Vec<Task>,
    pub projects: Vec<Project>,
    pub areas: Vec<Area>,
    pub tags: Vec<Tag>,
}

impl MockData {
    /// Load mock data from a JSON file
    pub(crate) fn load_from_file(path: &str) -> Result<Self> {
        let content =
            fs::read_to_string(path).context(format!("Failed to read mock data file: {path}"))?;
        Self::parse(&content)
    }

    /// Load the sample data built into the binary, so `irkless mock` works
    /// from any directory after `cargo install`.
    pub(crate) fn load_default() -> Result<Self> {
        Self::parse(BUNDLED_MOCK_DATA)
    }

    fn parse(content: &str) -> Result<Self> {
        let data: Self = serde_json::from_str(content).context("Failed to parse mock data JSON")?;
        info!(
            "Loaded mock data: {} tasks, {} projects, {} areas, {} tags",
            data.tasks.len(),
            data.projects.len(),
            data.areas.len(),
            data.tags.len()
        );
        Ok(data)
    }
}

/// `mock_data.json`, embedded at compile time.
const BUNDLED_MOCK_DATA: &str = include_str!("../mock_data.json");

#[cfg(test)]
mod tests;
