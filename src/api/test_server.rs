//! Loopback HTTP fakes for the API tests (test builds only). Each binds an
//! ephemeral port, answers canned JSON and hands back the raw requests it
//! saw. Accepts are bounded (3 s): a request that never arrives must fail
//! the test quickly, not hang it — a mutation that skipped a call once showed
//! up as a hung suite.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use super::{Client, TokenStore};
use crate::environment::Environment;

const ACCEPT_TIMEOUT: Duration = Duration::from_secs(3);

/// A QA-environment client for `base_url` with `token` set, its token store
/// in a fresh temp dir (keep the `TempDir` alive for the test).
pub(crate) fn client_for(base_url: String) -> (Client, tempfile::TempDir) {
    let dir = tempfile::TempDir::new().unwrap();
    let client = Client {
        base_url,
        client: reqwest::Client::builder().no_proxy().build().unwrap(),
        environment: Some(Environment::Qa),
        token: std::sync::Mutex::new(Some("tok".to_string())),
        auth_session: std::sync::Mutex::new(None),
        token_store: TokenStore::at(dir.path().to_path_buf()),
    };
    (client, dir)
}

/// Answers each request with the next canned body (200) and records what it
/// saw — the count matters as much as the content: a logout that quietly
/// refreshed first shows up as two requests. Reads one chunk per request.
pub(crate) async fn serve_seq(responses: Vec<&'static str>) -> (String, JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let mut seen = Vec::new();
        for body in responses {
            let Some(mut socket) = accept(&listener).await else {
                break;
            };
            let mut buf = vec![0u8; 8192];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            seen.push(String::from_utf8_lossy(&buf[..n]).to_string());
            respond(&mut socket, "200 OK", body).await;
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
