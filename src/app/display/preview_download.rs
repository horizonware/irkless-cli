//! Fetching an image for the preview in the background, so moving over
//! attachments never holds up the keyboard.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::oneshot;

use super::image_decode::MAX_PREVIEW_IMAGE_BYTES;
use crate::api::{AttachmentMissing, AttachmentTooLarge, Client, DownloadLimit};
use crate::core::attachments::AttachParent;
use crate::models::Attachment;

/// Nobody asked for the file, so it waits less than an explicit open does:
/// this long for the server or between two chunks, and [`DEADLINE`] in all.
const STALL: Duration = Duration::from_secs(10);
const DEADLINE: Duration = Duration::from_secs(30);

/// How long the server may take to say what became of a missing file.
const LOOKUP: Duration = Duration::from_secs(10);

/// Why there are no bytes.
#[derive(Debug)]
pub(super) enum Failure {
    /// The server has no such file (404). What it lists for the parent now,
    /// if it said so.
    Missing(Option<Vec<Attachment>>),
    TooLarge,
    Other,
}

/// One download on its own task. Dropping it cancels the download.
pub(crate) struct PreviewDownload {
    done: oneshot::Receiver<Result<Vec<u8>, Failure>>,
    _stop: oneshot::Sender<()>,
}

impl PreviewDownload {
    pub(super) fn start(client: Arc<Client>, parent: AttachParent, id: String) -> Self {
        let (tx, done) = oneshot::channel();
        let (stop, stopped) = oneshot::channel();
        tokio::spawn(async move {
            let stopped = async {
                // Dropping the sender is the signal.
                let _ = stopped.await;
            };
            let call = fetch(&client, &parent, &id);
            if let Some(result) = client.run_until(call, stopped).await {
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

async fn fetch(client: &Client, parent: &AttachParent, id: &str) -> Result<Vec<u8>, Failure> {
    match download(client, id, STALL, DEADLINE).await {
        Err(Failure::Missing(_)) => Err(Failure::Missing(listed(client, parent, LOOKUP).await)),
        result => result,
    }
}

/// At most [`MAX_PREVIEW_IMAGE_BYTES`], each wait bounded by `stall` and the
/// whole by `deadline`.
async fn download(
    client: &Client,
    id: &str,
    stall: Duration,
    deadline: Duration,
) -> Result<Vec<u8>, Failure> {
    let limit = DownloadLimit::Refuse(MAX_PREVIEW_IMAGE_BYTES);
    let call = client.download_attachment(id, limit, stall);
    match client.run_until(call, tokio::time::sleep(deadline)).await {
        Some(Ok(download)) => Ok(download.bytes),
        Some(Err(e)) if e.is::<AttachmentMissing>() => Err(Failure::Missing(None)),
        Some(Err(e)) if e.is::<AttachmentTooLarge>() => Err(Failure::TooLarge),
        Some(Err(e)) => {
            log::warn!("Failed to fetch attachment {id} for its preview: {e:#}");
            Err(Failure::Other)
        }
        None => {
            log::warn!("Fetching attachment {id} for its preview took too long");
            Err(Failure::Other)
        }
    }
}

/// The attachments `parent` has on the server. `None`: it didn't say in time.
async fn listed(
    client: &Client,
    parent: &AttachParent,
    limit: Duration,
) -> Option<Vec<Attachment>> {
    let call = client.parent_attachments(parent);
    match client.run_until(call, tokio::time::sleep(limit)).await {
        Some(Ok(list)) => Some(list),
        Some(Err(e)) => {
            log::warn!("Attachment refresh failed: {e:#}");
            None
        }
        None => {
            log::warn!("Attachment refresh took too long");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::test_server::{
        client_for, expired_client_for, serve_nothing, serve_raw, serve_status_after, token_of,
    };

    #[tokio::test]
    async fn a_download_past_the_size_limit_is_refused() {
        let mut response = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
        response.resize(response.len() + MAX_PREVIEW_IMAGE_BYTES + 1, 0);
        let (base, _server) = serve_raw(response).await;
        let (client, _tokens) = client_for(base);
        let result = download(&client, "a1", STALL, DEADLINE).await;
        assert!(matches!(result, Err(Failure::TooLarge)), "{result:?}");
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
        let result = download(&client, "a1", stall, deadline).await;
        assert!(matches!(result, Err(Failure::Other)), "{result:?}");
        assert!(!server.is_finished(), "given up while it still dripped");
        server.abort();
    }

    #[tokio::test]
    async fn dropping_it_ends_the_download_at_once() {
        let (base, _server) = serve_nothing().await;
        let (client, _tokens) = client_for(base);
        let client = Arc::new(client);
        let parent = AttachParent::Task("t1".to_string());
        drop(PreviewDownload::start(
            Arc::clone(&client),
            parent,
            "a1".to_string(),
        ));
        // The task lets go of the client when it ends.
        for _ in 0..500 {
            if Arc::strong_count(&client) == 1 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("still running");
    }

    #[tokio::test]
    async fn a_server_that_does_not_say_what_became_of_a_file_is_not_waited_for() {
        let (base, _server) = serve_nothing().await;
        let (client, _tokens) = client_for(base);
        let parent = AttachParent::Task("t1".to_string());
        let asked = listed(&client, &parent, Duration::from_millis(50));
        let answer = tokio::time::timeout(Duration::from_secs(20), asked).await;
        assert!(answer.expect("it is bounded").is_none());
    }

    #[tokio::test]
    async fn the_deadline_waits_for_a_token_refresh_to_be_saved() {
        let reply = r#"{"access_token":"fresh","expires_in":3600}"#;
        let (base, received, answer) = serve_status_after("200 OK", reply).await;
        let (client, _tokens) = expired_client_for(base);
        let deadline = Duration::from_millis(100);
        let (result, ()) = tokio::join!(download(&client, "a1", STALL, deadline), async {
            received.await.unwrap();
            tokio::time::sleep(deadline * 4).await;
            answer.send(()).unwrap();
        });
        assert!(
            matches!(result, Err(Failure::Other)),
            "too late for the image"
        );
        assert_eq!(token_of(&client).as_deref(), Some("fresh"));
    }
}
