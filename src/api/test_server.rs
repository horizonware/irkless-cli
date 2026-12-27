//! Loopback HTTP fakes for the API tests (test builds only). Each binds an
//! ephemeral port, answers canned JSON and hands back the raw requests it
//! saw. Accepts are bounded (3 s): a request that never arrives must fail
//! the test quickly, not hang it — a mutation that skipped a call once showed
//! up as a hung suite.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use super::http::{Http, Limits};
use super::{Client, TokenStore};
use crate::environment::Environment;

const ACCEPT_TIMEOUT: Duration = Duration::from_secs(3);

/// A QA-environment client for `base_url` with `token` set, its token store
/// in a fresh temp dir (keep the `TempDir` alive for the test).
pub(crate) fn client_for(base_url: String) -> (Client, tempfile::TempDir) {
    client_with_limits(base_url, Limits::DEFAULT)
}

/// [`client_for`] with its own network limits.
pub(super) fn client_with_limits(base_url: String, limits: Limits) -> (Client, tempfile::TempDir) {
    let dir = tempfile::TempDir::new().unwrap();
    let client = Client {
        http: Ok(Http::for_tests(limits)),
        environment: Some(Environment::Qa),
        token: std::sync::Mutex::new(Some("tok".to_string())),
        token_store: TokenStore::at(dir.path().to_path_buf()),
        ..Client::new(base_url)
    };
    (client, dir)
}

/// [`client_for`] signed in with a session that has expired, so its next
/// request refreshes the token first.
pub(crate) fn expired_client_for(base_url: String) -> (Client, tempfile::TempDir) {
    let (client, dir) = client_for(base_url);
    let session = super::token_store::AuthSession {
        email: "me@example.com".to_string(),
        access_token: "old".to_string(),
        id_token: None,
        refresh_token: Some("old-refresh".to_string()),
        expires_at: 0,
    };
    client
        .save_auth_session(&Environment::Qa, &session)
        .unwrap();
    (client, dir)
}

/// The token `client` sends now.
pub(crate) fn token_of(client: &Client) -> Option<String> {
    client.loaded_token()
}

/// Answers each request with the next canned body (200) and records what it
/// saw — the count matters as much as the content: a logout that quietly
/// refreshed first shows up as two requests. Reads one chunk per request.
pub(crate) async fn serve_seq(responses: Vec<&'static str>) -> (String, JoinHandle<Vec<String>>) {
    serve_replies(responses.into_iter().map(|body| ("200 OK", body)).collect()).await
}

/// [`serve_seq`] with a status line for each body.
pub(crate) async fn serve_replies(
    responses: Vec<(&'static str, &'static str)>,
) -> (String, JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let mut seen = Vec::new();
        for (status_line, body) in responses {
            let Some(mut socket) = accept(&listener).await else {
                break;
            };
            let mut buf = vec![0u8; 8192];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            seen.push(String::from_utf8_lossy(&buf[..n]).to_string());
            respond(&mut socket, status_line, body).await;
        }
        seen
    });
    (format!("http://{addr}"), handle)
}

/// One-shot server: reads the whole request (headers + `Content-Length`
/// bytes), answers `status_line` / `body`, returns the raw request.
pub(crate) async fn serve_once(
    status_line: &'static str,
    body: &'static str,
) -> (String, JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let Some(mut socket) = accept(&listener).await else {
            return String::new();
        };
        let raw = read_request(&mut socket).await;
        respond(&mut socket, status_line, body).await;
        raw
    });
    (format!("http://{addr}"), handle)
}

/// One-shot server answering `response` byte for byte — status line,
/// headers and body as given — for what `respond` can't make: custom headers
/// (`Content-Disposition`), binary bodies, a body cut short of its declared
/// `Content-Length`. Returns the raw request.
pub(crate) async fn serve_raw(response: Vec<u8>) -> (String, JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let Some(mut socket) = accept(&listener).await else {
            return String::new();
        };
        let raw = read_request(&mut socket).await;
        let _ = socket.write_all(&response).await;
        let _ = socket.flush().await;
        raw
    });
    (format!("http://{addr}"), handle)
}

/// One-shot server that reports when the request has arrived, then waits for
/// the go-ahead before answering: for what happens while a call is in flight.
pub(crate) async fn serve_status_after(
    status_line: &'static str,
    body: &'static str,
) -> (String, oneshot::Receiver<()>, oneshot::Sender<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (received_tx, received_rx) = oneshot::channel();
    let (answer_tx, answer_rx) = oneshot::channel();
    tokio::spawn(async move {
        let Some(mut socket) = accept(&listener).await else {
            return;
        };
        read_request(&mut socket).await;
        let _ = received_tx.send(());
        let _ = answer_rx.await;
        respond(&mut socket, status_line, body).await;
    });
    (format!("http://{addr}"), received_rx, answer_tx)
}

/// Accepts connections and never answers any of them.
pub(crate) async fn serve_nothing() -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Some(socket) = accept(&listener).await {
            held.push(socket);
        }
        tokio::time::sleep(Duration::from_secs(60)).await;
    });
    (format!("http://{addr}"), handle)
}

/// One-shot server sending `head`, then each piece with `gap` between them,
/// then holding the connection open for `hold`.
pub(crate) async fn serve_slowly(
    head: &'static str,
    pieces: &'static [&'static str],
    gap: Duration,
    hold: Duration,
) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let Some(mut socket) = accept(&listener).await else {
            return;
        };
        read_request(&mut socket).await;
        let _ = socket.write_all(head.as_bytes()).await;
        for piece in pieces {
            let _ = socket.write_all(piece.as_bytes()).await;
            let _ = socket.flush().await;
            tokio::time::sleep(gap).await;
        }
        tokio::time::sleep(hold).await;
    });
    (format!("http://{addr}"), handle)
}

/// One-shot server that spreads reading the request over at least `total`,
/// then answers 201 with `body`. Returns the bytes it read.
pub(crate) async fn serve_upload_slowly(
    body: &'static str,
    total: Duration,
) -> (String, JoinHandle<usize>) {
    const STEPS: u32 = 8;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let Some(mut socket) = accept(&listener).await else {
            return 0;
        };
        let mut read = 0;
        let mut expected = usize::MAX;
        let mut head = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut paused = 0;
        while read < expected {
            let n = socket.read(&mut buf).await.unwrap_or(0);
            if n == 0 {
                break;
            }
            read += n;
            if expected == usize::MAX {
                head.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&head).to_ascii_lowercase();
                if let Some(end) = text.find("\r\n\r\n") {
                    let length = text
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    expected = end + 4 + length;
                }
            } else if paused < STEPS && read >= expected / STEPS as usize * paused as usize {
                paused += 1;
                tokio::time::sleep(total / STEPS).await;
            }
        }
        respond(&mut socket, "201 Created", body).await;
        read
    });
    (format!("http://{addr}"), handle)
}

/// Reads one whole request: headers plus `Content-Length` bytes of body.
async fn read_request(socket: &mut TcpStream) -> String {
    let mut raw: Vec<u8> = Vec::new();
    let mut buf = vec![0u8; 8192];
    loop {
        let n = socket.read(&mut buf).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&raw).to_string();
        if let Some(split) = text.find("\r\n\r\n") {
            let declared = text[..split]
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|v| v.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            if raw.len() >= split + 4 + declared {
                break;
            }
        }
    }
    String::from_utf8_lossy(&raw).to_string()
}

async fn accept(listener: &TcpListener) -> Option<TcpStream> {
    match tokio::time::timeout(ACCEPT_TIMEOUT, listener.accept()).await {
        Ok(Ok((socket, _))) => Some(socket),
        _ => None,
    }
}

async fn respond(socket: &mut TcpStream, status_line: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = socket.write_all(response.as_bytes()).await;
    let _ = socket.flush().await;
}
