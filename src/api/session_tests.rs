use super::super::test_server::{client_for, serve_seq, serve_status_after};
use super::*;
use std::sync::{Arc, Mutex};

const REFRESHED: &str = r#"{"access_token":"fresh","id_token":"fresh-id","expires_in":3600}"#;

fn session(email: &str, access: &str, expires_in: i64) -> AuthSession {
    AuthSession {
        email: email.to_string(),
        access_token: access.to_string(),
        id_token: Some(format!("{access}-id")),
        refresh_token: Some(format!("{access}-refresh")),
        expires_at: chrono::Utc::now().timestamp() + expires_in,
    }
}

fn stored(client: &Client) -> Option<AuthSession> {
    client
        .token_store
        .load_auth_session(&Environment::Qa)
        .unwrap()
}

/// A client signed in with an expired session, as a TUI left open would be.
fn expired_client(base: String) -> (Client, tempfile::TempDir) {
    let (client, dir) = client_for(base);
    client
        .save_auth_session(&Environment::Qa, &session("me@example.com", "old", -10))
        .unwrap();
    (client, dir)
}

#[tokio::test]
async fn a_signed_out_profile_is_not_refreshed_or_written() {
    let (base, server) = serve_seq(vec![REFRESHED]).await;
    let (client, dir) = expired_client(base);
    client.token_store.take(&Environment::Qa).unwrap();

    let err = client.refresh_token_if_due().await.unwrap_err();

    assert!(err.to_string().contains("signed out"), "{err}");
    assert_eq!(server.await.unwrap().len(), 0, "no refresh is sent");
    assert!(!dir.path().join("auth.qa.json").exists());
}

#[tokio::test]
async fn another_accounts_sign_in_is_never_adopted_or_replaced() {
    let (base, server) = serve_seq(vec![REFRESHED]).await;
    let (client, _dir) = expired_client(base);
    let other = session("you@example.com", "yours", 3600);
    client
        .token_store
        .save_auth_session(&Environment::Qa, &other)
        .unwrap();

    // Twice: the first refusal must not leave a client that then loads the
    // other account from disk.
    for _ in 0..2 {
        let err = client
            .authed_request_builder(reqwest::Method::GET, "http://127.0.0.1:1/x")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("different account"), "{err}");
    }
    assert_eq!(server.await.unwrap().len(), 0);
    assert_eq!(stored(&client), Some(other));
}

#[tokio::test]
async fn a_live_token_stops_working_here_once_the_profile_changed() {
    async fn request(client: &Client) -> Result<()> {
        client
            .authed_request_builder(reqwest::Method::GET, "http://127.0.0.1:1/x")
            .await
            .map(|_| ())
    }
    let ended = |err: anyhow::Error| *err.downcast_ref::<SessionEnded>().unwrap();
    let env = Environment::Qa;
    let (client, _dir) = client_for("http://127.0.0.1:1".to_string());
    client
        .save_auth_session(&env, &session("me@example.com", "old", 3600))
        .unwrap();
    request(&client).await.unwrap();

    // Renewed by another process: followed.
    let newer = session("me@example.com", "newer", 3600);
    client.token_store.save_auth_session(&env, &newer).unwrap();
    request(&client).await.unwrap();
    assert_eq!(client.loaded_token().as_deref(), Some("newer-id"));

    let other = session("you@example.com", "yours", 3600);
    client.token_store.save_auth_session(&env, &other).unwrap();
    let err = request(&client).await.unwrap_err();
    assert_eq!(ended(err), SessionEnded::OtherAccount);

    client.token_store.take(&env).unwrap();
    let err = request(&client).await.unwrap_err();
    assert_eq!(ended(err), SessionEnded::SignedOut);
}

#[tokio::test]
async fn an_unreadable_session_file_does_not_stop_a_live_token() {
    let (client, dir) = client_for("http://127.0.0.1:1".to_string());
    client
        .save_auth_session(&Environment::Qa, &session("me@example.com", "old", 3600))
        .unwrap();
    std::fs::write(dir.path().join("auth.qa.json"), "{").unwrap();

    client.refresh_token_if_due().await.unwrap();
}

#[tokio::test]
async fn a_newer_session_on_disk_is_used_instead_of_refreshing() {
    let (base, server) = serve_seq(vec![REFRESHED]).await;
    let (client, _dir) = expired_client(base);
    let newer = session("me@example.com", "newer", 3600);
    client
        .token_store
        .save_auth_session(&Environment::Qa, &newer)
        .unwrap();

    client.refresh_token_if_due().await.unwrap();

    assert_eq!(client.loaded_token().as_deref(), Some("newer-id"));
    assert_eq!(server.await.unwrap().len(), 0);
}

#[tokio::test]
async fn signing_out_while_a_refresh_is_in_flight_wins() {
    let (base, received, answer) = serve_status_after("200 OK", REFRESHED).await;
    let (client, dir) = expired_client(base);
    let store = super::super::TokenStore::at(dir.path().to_path_buf());

    let (result, ()) = tokio::join!(client.refresh_token_if_due(), async {
        received.await.unwrap();
        store.take(&Environment::Qa).unwrap();
        answer.send(()).unwrap();
    });

    assert!(result.unwrap_err().to_string().contains("signed out"));
    assert!(!dir.path().join("auth.qa.json").exists());
}

#[tokio::test]
async fn another_sign_in_while_a_refresh_is_in_flight_wins() {
    let (base, received, answer) = serve_status_after("200 OK", REFRESHED).await;
    let (client, dir) = expired_client(base);
    let store = super::super::TokenStore::at(dir.path().to_path_buf());
    let other = session("you@example.com", "yours", 3600);

    let (result, ()) = tokio::join!(client.refresh_token_if_due(), async {
        received.await.unwrap();
        store.save_auth_session(&Environment::Qa, &other).unwrap();
        answer.send(()).unwrap();
    });

    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("different account")
    );
    assert_eq!(stored(&client), Some(other));
}

#[tokio::test]
async fn a_refusal_leaves_a_newer_sign_in_alone() {
    let (base, received, answer) =
        serve_status_after("401 Unauthorized", r#"{"error":"invalid_credentials"}"#).await;
    let (client, dir) = expired_client(base);
    let store = super::super::TokenStore::at(dir.path().to_path_buf());
    let newer = session("me@example.com", "newer", 3600);

    let (result, ()) = tokio::join!(client.refresh_token_if_due(), async {
        received.await.unwrap();
        store.save_auth_session(&Environment::Qa, &newer).unwrap();
        answer.send(()).unwrap();
    });

    result.expect("the newer session was not refused");
    assert_eq!(client.loaded_token().as_deref(), Some("newer-id"));
    assert_eq!(stored(&client), Some(newer));
}

#[tokio::test]
async fn a_refused_session_is_reported_every_time_but_sent_once() {
    // Serves one request; a second refresh would fail to connect instead.
    let (base, _received, answer) =
        serve_status_after("401 Unauthorized", r#"{"error":"invalid_credentials"}"#).await;
    answer.send(()).unwrap();
    let (client, _dir) = expired_client(base);
    let kept = stored(&client);

    for _ in 0..3 {
        let err = client.refresh_token_if_due().await.unwrap_err();
        let ended = err.downcast_ref::<SessionEnded>();
        assert_eq!(ended, Some(&SessionEnded::Refused), "{err:#}");
        assert!(err.to_string().contains("irkless login"), "{err}");
    }
    assert_eq!(
        stored(&client),
        kept,
        "another process may still replace it"
    );

    // Signing in again elsewhere, or a slow winner of the race: used.
    let newer = session("me@example.com", "newer", 3600);
    client
        .token_store
        .replace_if_current(&Environment::Qa, &kept.unwrap(), &newer)
        .unwrap();
    client.refresh_token_if_due().await.unwrap();
    assert_eq!(client.loaded_token().as_deref(), Some("newer-id"));
}

#[tokio::test]
async fn an_unreadable_session_file_is_left_alone() {
    let (base, server) = serve_seq(vec![REFRESHED]).await;
    let (client, dir) = expired_client(base);
    let path = dir.path().join("auth.qa.json");
    std::fs::write(&path, "{\"email\":").unwrap();

    client.refresh_token_if_due().await.unwrap_err();

    assert_eq!(server.await.unwrap().len(), 0);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"email\":");
}

#[tokio::test]
async fn a_new_refresh_token_from_the_server_is_stored_and_used() {
    let rotated =
        r#"{"access_token":"a2","id_token":"i2","refresh_token":"second","expires_in":1}"#;
    let (base, server) = serve_seq(vec![rotated, REFRESHED]).await;
    let (client, _dir) = expired_client(base);

    client.refresh_token_if_due().await.unwrap();
    let saved = stored(&client).unwrap();
    assert_eq!(saved.refresh_token.as_deref(), Some("second"));

    // Already due again; this reply names no refresh token, so it is kept.
    client.refresh_token_if_due().await.unwrap();
    let sent = server.await.unwrap();
    assert!(
        sent[1].contains(r#""refresh_token":"second""#),
        "{}",
        sent[1]
    );
    let saved = stored(&client).unwrap();
    assert_eq!(saved.access_token, "fresh");
    assert_eq!(saved.refresh_token.as_deref(), Some("second"));
}

/// Two processes used the same single-use refresh token. The one that lost
/// is refused before the winner has saved its new session.
#[tokio::test]
async fn losing_the_race_for_a_single_use_refresh_token_is_not_a_sign_out() {
    let (base, received, answer) =
        serve_status_after("401 Unauthorized", r#"{"error":"invalid_credentials"}"#).await;
    let (client, dir) = expired_client(base);
    let store = super::super::TokenStore::at(dir.path().to_path_buf());
    let ours = stored(&client).unwrap();
    let winner = session("me@example.com", "winner", 3600);

    let (result, replaced) = tokio::join!(client.refresh_token_if_due(), async {
        received.await.unwrap();
        answer.send(()).unwrap();
        tokio::time::sleep(Duration::from_millis(700)).await;
        store.replace_if_current(&Environment::Qa, &ours, &winner)
    });

    assert_eq!(replaced.unwrap(), Stored::Same, "the winner could save");
    result.expect("the winner's session is used");
    assert_eq!(client.loaded_token().as_deref(), Some("winner-id"));
    assert_eq!(stored(&client), Some(winner));
}

/// Answers every refresh with a new session, after `slow`, but takes each
/// refresh token only once. Returns the address and the tokens it was sent.
async fn single_use_tokens(slow: Duration) -> (String, Arc<Mutex<Vec<String>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sent = Arc::clone(&seen);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let sent = Arc::clone(&sent);
            tokio::spawn(async move {
                let mut request = String::new();
                while !request.ends_with('}') {
                    let mut buffer = [0; 4096];
                    let n = socket.read(&mut buffer).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    request.push_str(&String::from_utf8_lossy(&buffer[..n]));
                }
                let (_, rest) = request.split_once(r#""refresh_token":""#).unwrap();
                let token = rest.split('"').next().unwrap().to_string();
                let used = {
                    let mut sent = sent.lock().unwrap();
                    sent.push(token);
                    sent[..sent.len() - 1].contains(&sent[sent.len() - 1])
                };
                let (status, body) = if used {
                    ("401 Unauthorized", "{}")
                } else {
                    tokio::time::sleep(slow).await;
                    ("200 OK", REFRESHED)
                };
                let length = body.len();
                let reply = format!(
                    "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {length}\r\n\r\n{body}"
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    (base, seen)
}

/// The preview and an action of the user, or two of anything: one refresh
/// serves both. Slower than [`REPLACEMENT_WAIT`], so waiting it out wouldn't do.
#[tokio::test]
async fn two_requests_at_once_share_one_refresh() {
    let slow = REPLACEMENT_WAIT + Duration::from_secs(1);
    let (base, sent) = single_use_tokens(slow).await;
    let (client, _dir) = expired_client(base);

    let (first, second) =
        tokio::join!(client.refresh_token_if_due(), client.refresh_token_if_due());

    first.unwrap();
    second.expect("the first one's session is used");
    assert_eq!(*sent.lock().unwrap(), ["old-refresh"]);
    assert_eq!(client.loaded_token().as_deref(), Some("fresh-id"));
    assert_eq!(client.refused_account(), None);
    assert!(!client.is_refreshing());
}

#[tokio::test]
async fn a_request_that_stops_waiting_for_a_refresh_changes_nothing() {
    let (base, sent) = single_use_tokens(Duration::from_millis(500)).await;
    let (client, _dir) = expired_client(base);

    let (refreshed, gave_up) = tokio::join!(
        client.refresh_token_if_due(),
        tokio::time::timeout(Duration::from_millis(100), client.refresh_token_if_due()),
    );

    assert!(gave_up.is_err(), "it was still waiting");
    refreshed.unwrap();
    assert!(!client.is_refreshing());
    client.refresh_token_if_due().await.unwrap();
    assert_eq!(sent.lock().unwrap().len(), 1);
    assert_eq!(stored(&client).unwrap().access_token, "fresh");
}

/// A server that can't be reached must not hold up every request in turn.
#[tokio::test]
async fn those_who_waited_for_a_failed_refresh_do_not_repeat_it() {
    let (base, received, answer) = serve_status_after("503 Service Unavailable", "{}").await;
    let (client, _dir) = expired_client(base);

    let (first, second, ()) = tokio::join!(
        client.refresh_token_if_due(),
        client.refresh_token_if_due(),
        async {
            received.await.unwrap();
            answer.send(()).unwrap();
        }
    );

    // A second request would fail to connect instead.
    for result in [first, second] {
        assert!(result.unwrap_err().to_string().contains("503"));
    }
    assert_eq!(client.refused_account(), None);
}

/// One client serves several requests: a stopped one that isn't renewing
/// anything itself is not held up for longer than the other's renewal.
#[tokio::test]
async fn a_stopped_request_ends_with_the_renewal_of_another() {
    let renewing = std::cell::Cell::new(true);
    let (ended, ()) = tokio::join!(
        unless_stopped(
            || renewing.get(),
            std::future::pending::<()>(),
            std::future::ready(())
        ),
        async {
            tokio::time::sleep(Duration::from_millis(60)).await;
            renewing.set(false);
        }
    );
    assert!(ended.is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn a_linked_lock_file_is_said_before_a_token_is_used_up() {
    let env = Environment::Qa;
    let (base, server) = serve_seq(vec![REFRESHED]).await;
    let (mut client, dir) = expired_client(base);
    let before = stored(&client);
    let theirs = dir.path().join("theirs");
    let lock = dir.path().join("auth.qa.lock");
    std::fs::remove_file(&lock).unwrap();
    std::os::unix::fs::symlink(&theirs, &lock).unwrap();

    let refresh = client.refresh_token_if_due().await.unwrap_err();
    let login = client.login("me@example.com", "secret", &env).await;
    for e in [refresh, login.unwrap_err()] {
        assert!(e.is::<crate::file_lock::Linked>(), "{e:#}");
        let said = e.to_string();
        assert!(said.contains("auth.qa.lock is a symlink"), "{said}");
        assert!(said.contains("remove it"), "{said}");
    }
    assert!(!theirs.exists(), "not followed");
    assert_eq!(stored(&client), before);

    // Without it the same token still works: it was never sent.
    std::fs::remove_file(&lock).unwrap();
    client.refresh_token_if_due().await.unwrap();
    assert_eq!(stored(&client).unwrap().access_token, "fresh");
    assert_eq!(server.await.unwrap().len(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn a_linked_lock_file_stops_neither_a_live_token_nor_a_sign_out() {
    let (client, dir) = client_for("http://127.0.0.1:1".to_string());
    client
        .save_auth_session(&Environment::Qa, &session("me@example.com", "live", 3600))
        .unwrap();
    let lock = dir.path().join("auth.qa.lock");
    std::fs::remove_file(&lock).unwrap();
    std::os::unix::fs::symlink(dir.path().join("theirs"), &lock).unwrap();
    client.refresh_token_if_due().await.unwrap();
    let taken = client.token_store.take(&Environment::Qa).unwrap();
    assert!(taken.removed.is_ok());
    assert!(!dir.path().join("auth.qa.json").exists());
    assert!(!dir.path().join("theirs").exists());
}
