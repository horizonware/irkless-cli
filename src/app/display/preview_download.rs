//! Fetching an image for the preview in the background, so moving over
//! attachments never holds up the keyboard.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::oneshot;

use super::image_decode::MAX_PREVIEW_IMAGE_BYTES;
use crate::api::{AttachmentMissing, AttachmentTooLarge, Client, DownloadLimit};

/// Nobody asked for the file, so it waits less than an explicit open does:
/// this long for the server or between two chunks, and [`DEADLINE`] in all.
const STALL: Duration = Duration::from_secs(10);
const DEADLINE: Duration = Duration::from_secs(30);

/// Why there are no bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    /// The server has no such file (404).
    Missing,
    TooLarge,
    Other,
}

/// One download on its own task. Dropping it cancels the download.
pub(crate) struct PreviewDownload {
    done: oneshot::Receiver<Result<Vec<u8>, Failure>>,
    _stop: oneshot::Sender<()>,
}

impl PreviewDownload {
    pub(super) fn start(client: Arc<Client>, id: String) -> Self {
        let (tx, done) = oneshot::channel();
        let (stop, stopped) = oneshot::channel();
        tokio::spawn(async move {
            if let Some(result) = run(&client, &id, stopped).await {
                // Nobody waiting any more is fine.
                let _ = tx.send(result);
            }
        });
        Self { done, _stop: stop }
    }

    /// Never blocks. `Some` once the download has ended.
    pub(super) fn poll(&mut self) -> Option<Result<Vec<u8>, Failure>> {
        match self.done.try_recv() {
            Ok(result) => Some(result),
            Err(oneshot::error::TryRecvError::Empty) => None,
            Err(oneshot::error::TryRecvError::Closed) => Some(Err(Failure::Other)),
        }
    }
}

/// `None`: stopped. A token refresh the download needed is never cut short,
/// or the new token would be lost: it stops once that is saved.
async fn run(
    client: &Client,
    id: &str,
    stopped: oneshot::Receiver<()>,
) -> Option<Result<Vec<u8>, Failure>> {
    let mut download = std::pin::pin!(fetch(client, id, STALL, DEADLINE));
    tokio::select! {
        result = &mut download => return Some(result),
        _ = stopped => {}
    }
    while client.is_refreshing() {
        tokio::select! {
            result = &mut download => return Some(result),
            () = tokio::time::sleep(Duration::from_millis(20)) => {}
        }
    }
    None
}

/// At most [`MAX_PREVIEW_IMAGE_BYTES`], each wait bounded by `stall` and the
/// whole by `deadline`.
async fn fetch(
    client: &Client,
    id: &str,
    stall: Duration,
    deadline: Duration,
) -> Result<Vec<u8>, Failure> {
    let limit = DownloadLimit::Refuse(MAX_PREVIEW_IMAGE_BYTES);
    let call = client.download_attachment(id, limit, stall);
    match tokio::time::timeout(deadline, call).await {
        Ok(Ok(download)) => Ok(download.bytes),
        Ok(Err(e)) if e.is::<AttachmentMissing>() => Err(Failure::Missing),
        Ok(Err(e)) if e.is::<AttachmentTooLarge>() => Err(Failure::TooLarge),
        Ok(Err(e)) => {
            log::warn!("Failed to fetch attachment {id} for its preview: {e:#}");
            Err(Failure::Other)
        }
        Err(_) => {
            log::warn!("Fetching attachment {id} for its preview took too long");
            Err(Failure::Other)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::test_server::{client_for, serve_nothing, serve_raw};

    #[tokio::test]
    async fn a_download_past_the_size_limit_is_refused() {
        let mut response = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
        response.resize(response.len() + MAX_PREVIEW_IMAGE_BYTES + 1, 0);
        let (base, _server) = serve_raw(response).await;
        let (client, _tokens) = client_for(base);
        let result = fetch(&client, "a1", STALL, DEADLINE).await;
        assert_eq!(result, Err(Failure::TooLarge));
    }

    #[tokio::test]
    async fn a_download_that_drips_is_given_up() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket.read(&mut [0u8; 4096]).await;
            let head = b"HTTP/1.1 200 OK\r\nContent-Length: 100000\r\n\r\n";
            let _ = socket.write_all(head).await;
            // Never quiet for long enough to count as stalled.
            for _ in 0..400 {
                let _ = socket.write_all(b"x").await;
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        });
        let (client, _tokens) = client_for(format!("http://{addr}"));
        let (stall, deadline) = (Duration::from_secs(5), Duration::from_millis(300));
        let result = fetch(&client, "a1", stall, deadline).await;
        assert_eq!(result, Err(Failure::Other));
        assert!(!server.is_finished(), "given up while it still dripped");
        server.abort();
    }

    #[tokio::test]
    async fn stopping_ends_a_download_at_once() {
        let (base, _server) = serve_nothing().await;
        let (client, _tokens) = client_for(base);
        let (stop, stopped) = oneshot::channel();
        drop(stop);
        let ended = tokio::time::timeout(Duration::from_secs(5), run(&client, "a1", stopped));
        assert_eq!(ended.await.unwrap(), None);
    }
}
