use super::test_server::serve_seq;
use super::*;

#[tokio::test]
async fn authed_request_builder_requires_loaded_token() {
    let token_dir = tempfile::TempDir::new().unwrap();
    let client = test_client(
        "http://localhost:0".to_string(),
        token_dir.path().to_path_buf(),
    );

    let err = client
        .authed_request_builder(reqwest::Method::GET, "http://localhost:0/protected")
        .await
        .unwrap_err();

    assert_eq!(
        err.to_string(),
        "authentication required; run irkless login"
    );
}

#[tokio::test]
async fn refresh_token_if_due_skips_refresh_when_no_refresh_token() {
    // An expired session with no refresh token must not attempt a network
    // refresh (base_url points at a dead port); it should no-op and leave
    // the id_token as the in-memory bearer.
    let token_dir = tempfile::TempDir::new().unwrap();
    let client = test_client(
        "http://localhost:0".to_string(),
        token_dir.path().to_path_buf(),
    );
    let expired = AuthSession {
        email: "me@example.com".to_string(),
        access_token: "acc".to_string(),
        id_token: Some("idtok".to_string()),
        refresh_token: None,
        expires_at: 0,
    };
    client
        .token_store
        .save_auth_session(&Environment::Qa, &expired)
        .unwrap();

    client.refresh_token_if_due().await.unwrap();

    assert_eq!(client.loaded_token().as_deref(), Some("idtok"));
}

#[test]
fn local_login_error_includes_status_and_response_body() {
    let err = response_error_from_parts(
        "local login POST /login",
        reqwest::StatusCode::UNAUTHORIZED,
        r#"{"message":"bad local credentials"}"#,
    );
    let message = err.to_string();

    assert!(message.contains("local login POST /login"));
    assert!(message.contains("401"));
    assert!(message.contains("bad local credentials"));
}

#[test]
fn cognito_login_error_includes_status_and_response_body() {
    let err = response_error_from_parts(
        "Cognito login POST /auth/cognito/login",
        reqwest::StatusCode::FORBIDDEN,
        r#"{"message":"bad cognito credentials"}"#,
    );
    let message = err.to_string();

    assert!(message.contains("Cognito login POST /auth/cognito/login"));
    assert!(message.contains("403"));
    assert!(message.contains("bad cognito credentials"));
}

#[test]
fn fetch_changes_error_includes_since_status_and_response_body() {
    let err = response_error_from_parts(
        "fetch changes since 2026-01-02T03:04:05Z",
        reqwest::StatusCode::IM_A_TEAPOT,
        "sync failure body",
    );
    let message = err.to_string();

    assert!(message.contains("fetch changes since 2026-01-02T03:04:05Z"));
    assert!(message.contains("418"));
    assert!(message.contains("sync failure body"));
}

#[test]
fn upsert_error_includes_entity_status_and_response_body() {
    let err = response_error_from_parts(
        "upsert tasks/task-1",
        reqwest::StatusCode::UNPROCESSABLE_ENTITY,
        "invalid task body",
    );
    let message = err.to_string();

    assert!(message.contains("upsert tasks/task-1"));
    assert!(message.contains("422"));
    assert!(message.contains("invalid task body"));
}

#[test]
fn rejected_request_is_a_400_or_422_only() {
    let reject = |status| response_error_from_parts("upsert plans/p1", status, "");
    assert!(is_rejected_request(&reject(
        reqwest::StatusCode::BAD_REQUEST
    )));
    assert!(is_rejected_request(&reject(
        reqwest::StatusCode::UNPROCESSABLE_ENTITY
    )));
    assert!(!is_rejected_request(&reject(
        reqwest::StatusCode::INTERNAL_SERVER_ERROR
    )));
    assert!(!is_rejected_request(&reject(
        reqwest::StatusCode::UNAUTHORIZED
    )));
    assert!(!is_rejected_request(&anyhow::anyhow!("connection refused")));
}

#[tokio::test]
async fn logout_presents_the_stored_refresh_token_and_no_session_header() {
    let token_dir = tempfile::TempDir::new().unwrap();
    let (base_url, server) = serve_seq(vec![r#"{"message":"Logged out"}"#]).await;
    let client = test_client(base_url, token_dir.path().to_path_buf());

    let revoked = client.logout(Some("stored-refresh")).await.unwrap();

    assert!(revoked, "a presented token counts as revoked");
    let seen = server.await.unwrap();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].starts_with("POST /auth/logout"), "{}", seen[0]);
    assert!(
        seen[0].contains("stored-refresh"),
        "the refresh token must reach the server: {}",
        seen[0]
    );
    // The discriminator that puts a caller on the browser branch of the
    // refresh path. Asserted, not merely omitted — an omission is one
    // careless header refactor away from being untrue.
    assert!(
        !seen[0].to_lowercase().contains("x-irkless-session"),
        "the CLI must never claim to be a cookie-holding client: {}",
        seen[0]
    );
}

#[tokio::test]
async fn logout_without_a_stored_token_still_calls_the_server() {
    let token_dir = tempfile::TempDir::new().unwrap();
    let (base_url, server) = serve_seq(vec![r#"{"message":"Logged out"}"#]).await;
    let client = test_client(base_url, token_dir.path().to_path_buf());

    let revoked = client.logout(None).await.unwrap();

    assert!(!revoked, "nothing was presented, so nothing was revoked");
    let seen = server.await.unwrap();
    assert!(seen[0].contains("{}"), "empty JSON body: {}", seen[0]);
    assert!(!seen[0].contains("refresh_token"), "{}", seen[0]);
}

#[tokio::test]
async fn logout_does_not_present_an_expired_bearer() {
    // Found live, not by reasoning: /api/auth/logout is PUBLIC_ACCESS, but
    // CognitoAuthenticator::supports() claims every Bearer request, so a
    // stale id_token 401s the call before the controller runs and the
    // credential is never revoked. On a public endpoint a dead bearer is
    // strictly worse than no bearer.
    let token_dir = tempfile::TempDir::new().unwrap();
    let (base_url, server) = serve_seq(vec![r#"{"message":"Logged out"}"#]).await;
    let client = test_client(base_url, token_dir.path().to_path_buf());
    let expired = AuthSession {
        email: "me@example.com".to_string(),
        access_token: "acc".to_string(),
        id_token: Some("stale-idtok".to_string()),
        refresh_token: Some("stored-refresh".to_string()),
        expires_at: 0,
    };
    client
        .save_auth_session(&Environment::Qa, &expired)
        .unwrap();

    client.logout(Some("stored-refresh")).await.unwrap();

    let seen = server.await.unwrap();
    assert!(
        !seen[0].contains("stale-idtok"),
        "an expired bearer must not be sent: {}",
        seen[0]
    );
    assert!(
        seen[0].contains("stored-refresh"),
        "the revocation must still carry the refresh token: {}",
        seen[0]
    );
}

#[tokio::test]
async fn logout_presents_a_live_bearer_so_session_rows_are_deleted() {
    let token_dir = tempfile::TempDir::new().unwrap();
    let (base_url, server) = serve_seq(vec![r#"{"message":"Logged out"}"#]).await;
    let client = test_client(base_url, token_dir.path().to_path_buf());
    let live = AuthSession {
        email: "me@example.com".to_string(),
        access_token: "acc".to_string(),
        id_token: Some("live-idtok".to_string()),
        refresh_token: Some("stored-refresh".to_string()),
        expires_at: chrono::Utc::now().timestamp() + 3600,
    };
    client.save_auth_session(&Environment::Qa, &live).unwrap();

    client.logout(Some("stored-refresh")).await.unwrap();

    let seen = server.await.unwrap();
    assert!(
        seen[0].contains("Bearer live-idtok"),
        "a live bearer lets the server delete the session rows too: {}",
        seen[0]
    );
}

#[tokio::test]
async fn logout_does_not_refresh_the_access_token_first() {
    // An expired session WITH a refresh token: the tempting-but-wrong
    // implementation refreshes before revoking, which fails exactly when
    // the user most needs the revocation to go through.
    let token_dir = tempfile::TempDir::new().unwrap();
    let (base_url, server) = serve_seq(vec![r#"{"message":"Logged out"}"#]).await;
    let client = test_client(base_url, token_dir.path().to_path_buf());
    let expired = AuthSession {
        email: "me@example.com".to_string(),
        access_token: "acc".to_string(),
        id_token: Some("idtok".to_string()),
        refresh_token: Some("stored-refresh".to_string()),
        expires_at: 0,
    };
    client
        .save_auth_session(&Environment::Qa, &expired)
        .unwrap();

    client.logout(Some("stored-refresh")).await.unwrap();

    let seen = server.await.unwrap();
    assert_eq!(
        seen.len(),
        1,
        "exactly one request — a refresh would make it two: {seen:?}"
    );
    assert!(seen[0].starts_with("POST /auth/logout"), "{}", seen[0]);
}

async fn spawn_status_server(
    status_line: &'static str,
    body: &'static str,
) -> (String, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        if let Ok(Ok((mut socket, _))) =
            tokio::time::timeout(std::time::Duration::from_secs(3), listener.accept()).await
        {
            let mut buf = vec![0u8; 8192];
            let _ = socket.read(&mut buf).await;
            let response = format!(
                "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                status_line,
                body.len(),
                body
            );
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.flush().await;
        }
    });
    (format!("http://{addr}"), handle)
}

#[tokio::test]
async fn a_revoked_credential_is_forgotten_and_explained() {
    // Signing out everywhere from any device revokes native clients too
    // (intended, confirmed by Ryan 2026-09-18). Before this, the CLI kept
    // the dead file and failed hourly with a bare "Token refresh failed:
    // 401" that never mentioned signing in.
    let token_dir = tempfile::TempDir::new().unwrap();
    let (base_url, server) = spawn_status_server(
        "401 Unauthorized",
        r#"{"error":"invalid_credentials","message":"Refresh Token has been revoked"}"#,
    )
    .await;
    let client = test_client(base_url, token_dir.path().to_path_buf());
    let expired = AuthSession {
        email: "me@example.com".to_string(),
        access_token: "acc".to_string(),
        id_token: Some("idtok".to_string()),
        refresh_token: Some("revoked-refresh".to_string()),
        expires_at: 0,
    };
    client
        .save_auth_session(&Environment::Qa, &expired)
        .unwrap();

    let err = client.refresh_token_if_due().await.unwrap_err();
    server.await.unwrap();

    assert!(
        err.to_string().contains("irkless login"),
        "the message must tell the user what to do: {err}"
    );
    assert!(
        client
            .token_store
            .load_auth_session(&Environment::Qa)
            .unwrap()
            .is_none(),
        "a revoked credential must not be kept"
    );
}

#[tokio::test]
async fn a_server_error_does_not_discard_a_good_credential() {
    // The other half: an outage must never cost the user their session.
    let token_dir = tempfile::TempDir::new().unwrap();
    let (base_url, server) =
        spawn_status_server("500 Internal Server Error", r#"{"error":"boom"}"#).await;
    let client = test_client(base_url, token_dir.path().to_path_buf());
    let expired = AuthSession {
        email: "me@example.com".to_string(),
        access_token: "acc".to_string(),
        id_token: Some("idtok".to_string()),
        refresh_token: Some("good-refresh".to_string()),
        expires_at: 0,
    };
    client
        .save_auth_session(&Environment::Qa, &expired)
        .unwrap();

    let _ = client.refresh_token_if_due().await;
    server.await.unwrap();

    assert!(
        client
            .token_store
            .load_auth_session(&Environment::Qa)
            .unwrap()
            .is_some(),
        "a 5xx is not evidence the credential is dead"
    );
}

#[tokio::test]
async fn sign_out_everywhere_sends_the_post_refresh_access_token() {
    // The >1h-idle case. The stored access token is stale and a refresh
    // fires mid-call; the body must carry what the refresh produced, not
    // what was loaded before it. Sending the pre-refresh token makes
    // Cognito answer NotAuthorized while the route still returns 200, so
    // the CLI reports a sign-out that did not happen.
    let token_dir = tempfile::TempDir::new().unwrap();
    let refreshed = r#"{"access_token":"fresh-access","id_token":"fresh-id","expires_in":3600}"#;
    let (base_url, server) = serve_seq(vec![
        refreshed,
        r#"{"sessions_revoked":2,"cognito_signed_out":true}"#,
    ])
    .await;
    let client = test_client(base_url, token_dir.path().to_path_buf());
    let stale = AuthSession {
        email: "me@example.com".to_string(),
        access_token: "STALE-access".to_string(),
        id_token: Some("stale-id".to_string()),
        refresh_token: Some("refresh".to_string()),
        expires_at: 0,
    };
    client.save_auth_session(&Environment::Qa, &stale).unwrap();

    client.sign_out_everywhere().await.unwrap();

    let seen = server.await.unwrap();
    assert_eq!(seen.len(), 2, "a refresh then the sign-out: {seen:?}");
    assert!(
        seen[1].contains("fresh-access"),
        "the body must carry the refreshed token: {}",
        seen[1]
    );
    assert!(
        !seen[1].contains("STALE-access"),
        "the pre-refresh token must not be sent: {}",
        seen[1]
    );
}

#[tokio::test]
async fn sign_out_everywhere_sends_the_access_token_in_the_body() {
    let token_dir = tempfile::TempDir::new().unwrap();
    let (base_url, server) =
        serve_seq(vec![r#"{"sessions_revoked":3,"cognito_signed_out":true}"#]).await;
    let client = test_client(base_url, token_dir.path().to_path_buf());
    let session = AuthSession {
        email: "me@example.com".to_string(),
        access_token: "the-access-token".to_string(),
        id_token: Some("the-id-token".to_string()),
        refresh_token: Some("refresh".to_string()),
        expires_at: chrono::Utc::now().timestamp() + 3600,
    };
    client
        .save_auth_session(&Environment::Qa, &session)
        .unwrap();

    let result = client.sign_out_everywhere().await.unwrap();

    assert_eq!(result.sessions_revoked, 3);
    assert!(result.cognito_signed_out);
    let seen = server.await.unwrap();
    assert!(
        seen[0].contains("the-access-token"),
        "Cognito globalSignOut only accepts the ACCESS token, from the body: {}",
        seen[0]
    );
    // ...while the header carries the id_token, which is what the backend's
    // CognitoAuthenticator trusts. Swapping them fails obscurely.
    assert!(
        seen[0].contains("Bearer the-id-token"),
        "the id_token must ride the Authorization header: {}",
        seen[0]
    );
}

#[tokio::test]
async fn sign_out_everywhere_rejects_an_unreadable_body_but_defaults_missing_fields() {
    let token_dir = tempfile::TempDir::new().unwrap();
    let (base_url, _server) = serve_seq(vec!["<html>proxy error</html>", "{}"]).await;
    let client = test_client(base_url, token_dir.path().to_path_buf());
    let session = AuthSession {
        email: "me@example.com".to_string(),
        access_token: "a".to_string(),
        id_token: Some("i".to_string()),
        refresh_token: Some("r".to_string()),
        expires_at: chrono::Utc::now().timestamp() + 3600,
    };
    client
        .save_auth_session(&Environment::Qa, &session)
        .unwrap();

    let err = client.sign_out_everywhere().await.unwrap_err();
    assert_eq!(err.to_string(), "the server's reply couldn't be read");

    let empty = client.sign_out_everywhere().await.unwrap();
    assert_eq!(empty.sessions_revoked, 0);
    assert!(
        !empty.cognito_signed_out,
        "missing field defaults, no error"
    );
}

fn test_client(base_url: String, token_dir: std::path::PathBuf) -> Client {
    Client {
        base_url,
        client: reqwest::Client::builder().no_proxy().build().unwrap(),
        environment: Some(Environment::Qa),
        token: std::sync::Mutex::new(None),
        auth_session: std::sync::Mutex::new(None),
        token_store: TokenStore::at(token_dir),
    }
}

#[tokio::test]
async fn a_402_on_the_startup_fetch_reads_as_a_locked_account() {
    let (base, _server) = super::test_server::serve_once(
        "402 Payment Required",
        r#"{"error":"account_locked","message":"Locked","userType":"trial"}"#,
    )
    .await;
    let (client, _tokens) = super::test_server::client_for(base);

    let err = client.fetch_sync_data().await.unwrap_err();

    assert_eq!(
        account_refusal(&err, true),
        Some(crate::core::account::AccountStanding::Locked)
    );
}

#[tokio::test]
async fn a_402_on_a_write_carries_the_read_only_window() {
    let (base, _server) = super::test_server::serve_once(
        "402 Payment Required",
        r#"{"error":"account_expired","message":"Ended","access":{"standing":"read_only","readOnlyUntil":"2026-10-29T10:00:00+00:00"}}"#,
    )
    .await;
    let (client, _tokens) = super::test_server::client_for(base);

    let err = client
        .upsert_entity::<serde_json::Value, _>(EntityKind::Tasks, "t1", serde_json::json!({}))
        .await
        .unwrap_err();

    assert_eq!(
        account_refusal(&err, false),
        Some(crate::core::account::AccountStanding::ReadOnly {
            until: Some("2026-10-29T10:00:00+00:00".to_string())
        })
    );
    assert!(!is_rejected_request(&err), "a 402 is not a body refusal");
}

#[tokio::test]
async fn the_billing_summary_gives_the_standing() {
    let (base, server) = super::test_server::serve_once(
        "200 OK",
        r#"{"entitlement":"none","access":{"standing":"locked","reason":"trial_expired"}}"#,
    )
    .await;
    let (client, _tokens) = super::test_server::client_for(base);

    let standing = client.fetch_account_standing().await.unwrap();

    assert_eq!(
        standing,
        Some(crate::core::account::AccountStanding::Locked)
    );
    assert!(server.await.unwrap().starts_with("GET /users/me/billing"));
}

#[test]
fn only_a_402_is_an_account_refusal() {
    let err = response_error_from_parts(
        "upsert tasks/t1",
        reqwest::StatusCode::FORBIDDEN,
        r#"{"error":"account_locked"}"#,
    );
    assert_eq!(account_refusal(&err, true), None);
    assert_eq!(account_refusal(&anyhow::anyhow!("offline"), true), None);
}

#[test]
fn a_data_generation_is_a_non_negative_integer() {
    assert_eq!(parse_data_generation("12"), Some(12));
    assert_eq!(parse_data_generation(" 0 "), Some(0));
    for junk in ["", "-1", "1.5", "abc", "7 days", "99999999999999999999999"] {
        assert_eq!(parse_data_generation(junk), None, "{junk:?}");
    }
}

#[tokio::test]
async fn every_request_carries_the_local_date_and_client_headers() {
    // Parity `recur-local-date`: without it the server materialises
    // recurring occurrences on the UTC day. The client headers let the
    // server log per client and gate old versions (426). Covers an
    // unauthenticated call (the token refresh) and an authed one.
    let token_dir = tempfile::TempDir::new().unwrap();
    let refreshed = r#"{"access_token":"fresh-access","id_token":"fresh-id","expires_in":3600}"#;
    let (base_url, server) = serve_seq(vec![
        refreshed,
        r#"{"sessions_revoked":1,"cognito_signed_out":true}"#,
    ])
    .await;
    let client = test_client(base_url, token_dir.path().to_path_buf());
    let stale = AuthSession {
        email: "me@example.com".to_string(),
        access_token: "stale".to_string(),
        id_token: Some("stale-id".to_string()),
        refresh_token: Some("refresh".to_string()),
        expires_at: 0,
    };
    client.save_auth_session(&Environment::Qa, &stale).unwrap();

    client.sign_out_everywhere().await.unwrap();

    let expected = format!(
        "{}: {}",
        super::LOCAL_DATE_HEADER,
        chrono::Local::now().format("%Y-%m-%d")
    );
    let client_id = format!(
        "{}: cli/{}",
        super::CLIENT_HEADER,
        env!("CARGO_PKG_VERSION")
    );
    let user_agent = format!("user-agent: irkless-cli/{} (", env!("CARGO_PKG_VERSION"));
    let seen = server.await.unwrap();
    assert_eq!(seen.len(), 2, "{seen:?}");
    for request in &seen {
        let request = request.to_lowercase();
        for header in [&expected, &client_id, &user_agent] {
            assert!(request.contains(header), "missing `{header}`: {request}");
        }
    }
}

#[test]
fn a_426_says_to_upgrade_and_to_what() {
    let err = response_error_from_parts(
        "Fetch sync data",
        reqwest::StatusCode::UPGRADE_REQUIRED,
        r#"{"error":"client_outdated","client":"cli","minimumVersion":"9.9.0"}"#,
    );
    let text = err.to_string();
    assert!(text.contains("no longer supported"), "{text}");
    assert!(text.ends_with("please upgrade to 9.9.0 or later"), "{text}");

    let bare = response_error_from_parts("Login", reqwest::StatusCode::UPGRADE_REQUIRED, "");
    assert!(bare.to_string().ends_with("please upgrade"), "{bare}");
}

#[test]
fn bundled_mock_data_loads_without_a_file_on_disk() {
    // `irkless mock` after `cargo install` runs far from the repo; the
    // fixture must come from the binary, not the working directory.
    let data = MockData::load_default().expect("bundled mock data parses");
    assert!(!data.tasks.is_empty());
    assert!(!data.projects.is_empty());
    assert!(!data.areas.is_empty());
}

#[test]
fn a_long_reply_is_cut_between_characters() {
    // Byte 500 falls inside a three-byte character.
    let text = "\u{8CB7}".repeat(600);
    let capped = cap_response_body(&text);
    assert_eq!(capped, format!("{}...[truncated]", "\u{8CB7}".repeat(500)));
}

/// A reply body that would clear the screen, forge a line and set the title.
const HOSTILE_BODY: &str = "no\u{1b}[2J\r\nforged\u{1b}]0;t\u{7}\u{9b}\u{202E}end";
const HOSTILE_SHOWN: &str = "no forged\u{FFFD}\u{FFFD}end";

#[test]
fn a_server_reply_is_shown_without_control_characters_but_kept_as_sent() {
    let err = response_error_from_parts(
        "upsert tasks/\u{1b}[31mt1",
        reqwest::StatusCode::BAD_REQUEST,
        HOSTILE_BODY,
    );
    assert_eq!(
        err.to_string(),
        format!("upsert tasks/t1 failed: 400 Bad Request; response body: {HOSTILE_SHOWN}")
    );
    let http = err.downcast_ref::<HttpStatusError>().unwrap();
    assert_eq!(http.body, HOSTILE_BODY);

    let err = response_error_from_parts(
        "sync",
        reqwest::StatusCode::UPGRADE_REQUIRED,
        r#"{"minimumVersion":"9\u001b[2J.0"}"#,
    );
    assert!(
        err.to_string().ends_with("upgrade to 9.0 or later"),
        "{err}"
    );
}

#[tokio::test]
async fn a_failed_logout_shows_the_reply_without_control_characters() {
    let (base, _server) =
        super::test_server::serve_once("500 Internal Server Error", HOSTILE_BODY).await;
    let dir = tempfile::TempDir::new().unwrap();
    let client = test_client(base, dir.path().to_path_buf());
    let err = client.logout(None).await.unwrap_err();
    assert!(err.to_string().ends_with(HOSTILE_SHOWN), "{err:?}");
}

#[test]
fn the_account_email_is_read_as_one_printable_line() {
    let user: User =
        serde_json::from_str(r#"{"id":"u","email":"a\u001b[31m@b.c\u009b\nforged"}"#).unwrap();
    assert_eq!(user.email, "a@b.c\u{FFFD} forged");
}
