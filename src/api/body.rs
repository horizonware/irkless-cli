//! Reads response bodies with an upper limit, so a server that sends without
//! end can't use up the memory.

use anyhow::{Context, Result, bail};
use reqwest::Response;
use serde::de::DeserializeOwned;

/// Largest body accepted. A full sync arrives as one body, so this is far
/// above any real account.
const MAX_BODY: usize = 256 * 1024 * 1024;

/// Largest body accepted where a short one is expected: an error, or the
/// answer to a sign-in request.
const MAX_SHORT_BODY: usize = 1024 * 1024;

/// The user's data as text; invalid UTF-8 becomes replacement characters.
pub(super) async fn read_text(resp: Response) -> Result<String> {
    Ok(text(read_up_to(resp, MAX_BODY).await?))
}

/// The user's data parsed as JSON.
pub(super) async fn read_json<T: DeserializeOwned>(resp: Response) -> Result<T> {
    json(&read_up_to(resp, MAX_BODY).await?)
}

/// [`read_text`] for an error or a sign-in answer.
pub(super) async fn read_short_text(resp: Response) -> Result<String> {
    Ok(text(read_up_to(resp, MAX_SHORT_BODY).await?))
}

/// [`read_json`] for a sign-in answer.
pub(super) async fn read_short_json<T: DeserializeOwned>(resp: Response) -> Result<T> {
    json(&read_up_to(resp, MAX_SHORT_BODY).await?)
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

fn json<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).context("The server's reply is not the expected JSON")
}

/// Refuses on a declared length over `max` before reading anything. The
/// length may be missing or wrong, so what arrives is counted as well.
async fn read_up_to(mut resp: Response, max: usize) -> Result<Vec<u8>> {
    let declared = resp.content_length().unwrap_or(0);
    if usize::try_from(declared).map_or(true, |n| n > max) {
        bail!(too_large(max));
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .context("The server's reply was cut short")?
    {
        if chunk.len() > max - body.len() {
            bail!(too_large(max));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn too_large(max: usize) -> String {
    const MIB: usize = 1024 * 1024;
    if max >= MIB {
        format!("The server's reply is larger than {} MiB", max / MIB)
    } else {
        format!("The server's reply is larger than {max} bytes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::HttpStatusError;
    use crate::api::test_server::{client_for, serve_raw};
    use crate::environment::Environment;

    async fn fetch(raw: &[u8]) -> Response {
        let (url, _server) = serve_raw(raw.to_vec()).await;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        client.get(url).send().await.unwrap()
    }

    fn sized(body: &str) -> Vec<u8> {
        let len = body.len();
        format!("HTTP/1.1 200 OK\r\nContent-Length: {len}\r\n\r\n{body}").into_bytes()
    }

    const CHUNKED: &[u8] = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
        5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";

    #[tokio::test]
    async fn a_body_up_to_the_limit_is_read_whole() {
        let body = read_up_to(fetch(&sized("hello")).await, 5).await.unwrap();
        assert_eq!(body, b"hello");
        let body = read_up_to(fetch(CHUNKED).await, 11).await.unwrap();
        assert_eq!(body, b"hello world");
        assert!(read_text(fetch(&sized("")).await).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_declared_length_over_the_limit_is_refused_unread() {
        // Only the headers arrive: reading on would end in "cut short".
        let huge = b"HTTP/1.1 200 OK\r\nContent-Length: 999999999999\r\n\r\n";
        let err = read_text(fetch(huge).await).await.unwrap_err();
        assert_eq!(err.to_string(), "The server's reply is larger than 256 MiB");
        let err = read_short_text(fetch(huge).await).await.unwrap_err();
        assert_eq!(err.to_string(), "The server's reply is larger than 1 MiB");
        let err = read_short_json::<u8>(fetch(huge).await).await.unwrap_err();
        assert_eq!(err.to_string(), "The server's reply is larger than 1 MiB");
    }

    #[tokio::test]
    async fn a_client_refuses_a_large_error_but_keeps_its_status() {
        let raw = b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 1048577\r\n\r\n";
        let (url, _server) = serve_raw(raw.to_vec()).await;
        let (client, _dir) = client_for(url);
        let err = client.fetch_sync_data().await.unwrap_err();
        let http = err.downcast_ref::<HttpStatusError>().unwrap();
        assert_eq!(http.status, reqwest::StatusCode::SERVICE_UNAVAILABLE);
        assert!(http.body.contains("larger than 1 MiB"), "{err}");
    }

    #[tokio::test]
    async fn a_client_refuses_a_large_answer_to_a_sign_in() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 1048577\r\n\r\n";
        let (url, _server) = serve_raw(raw.to_vec()).await;
        let (mut client, _dir) = client_for(url);
        let login = client.login("me@example.com", "pw", &Environment::Qa).await;
        let err = login.unwrap_err();
        assert!(format!("{err:#}").contains("larger than 1 MiB"), "{err:#}");
    }

    #[tokio::test]
    async fn an_undeclared_body_is_refused_once_it_passes_the_limit() {
        let err = read_up_to(fetch(CHUNKED).await, 10).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "The server's reply is larger than 10 bytes"
        );
    }

    #[tokio::test]
    async fn a_body_shorter_than_declared_is_an_error() {
        let short = b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhello";
        let err = read_text(fetch(short).await).await.unwrap_err();
        assert_eq!(err.to_string(), "The server's reply was cut short");
    }

    #[tokio::test]
    async fn json_and_text_are_decoded() {
        let list: Vec<u8> = read_json(fetch(&sized("[1,2]")).await).await.unwrap();
        assert_eq!(list, [1, 2]);
        assert!(
            read_json::<Vec<u8>>(fetch(&sized("<html>")).await)
                .await
                .is_err()
        );
        let mut raw = sized("ab");
        *raw.last_mut().unwrap() = 0xff;
        assert_eq!(read_text(fetch(&raw).await).await.unwrap(), "a\u{fffd}");
    }
}
