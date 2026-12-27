//! Attachment upload, delete and download (`add-cli-attachments`).
//!
//! `POST /api/attachments` is multipart (`file` + exactly one of `taskId` /
//! `projectId`, 10 MiB max); `DELETE /api/attachments/{id}` hard-deletes. Both
//! are online-only and never queued. Failures carry the server's `error`
//! text so the status line can show it. A download that 404s is the typed
//! [`AttachmentMissing`]; the parent's item GET then says whether the
//! attachment was removed or only its file was lost.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};

use super::Client;
use super::http::{Lane, upload_timeout};
use crate::core::attachments::AttachParent;
use crate::models::Attachment;

/// A download answered 404: the attachment row is gone (deleted on another
/// device) or the server has lost its stored file.
#[derive(Debug)]
pub(crate) struct AttachmentMissing;

impl std::fmt::Display for AttachmentMissing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Attachment not found on the server")
    }
}

impl std::error::Error for AttachmentMissing {}

/// How much of a download to keep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DownloadLimit {
    /// Keep the first this-many bytes and stop reading.
    Truncate(usize),
    /// Fail if the file is longer than this.
    Refuse(usize),
}

impl DownloadLimit {
    const fn bytes(self) -> usize {
        match self {
            Self::Truncate(n) | Self::Refuse(n) => n,
        }
    }
}

/// A download read under a [`DownloadLimit`].
#[derive(Debug)]
pub(crate) struct CappedDownload {
    pub bytes: Vec<u8>,
    /// More followed `bytes` and was never read.
    pub truncated: bool,
}

/// The text to show for a non-2xx answer: the JSON body's `message` (or
/// `detail`), else its `error`, which can be a bare code, else a generic line
/// naming the status.
pub(super) fn server_error_text(action: &str, status: reqwest::StatusCode, body: &str) -> String {
    let from_body = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            ["message", "detail", "error"]
                .iter()
                .filter_map(|k| v.get(*k)?.as_str())
                .find(|text| !text.trim().is_empty())
                .map(str::to_string)
        });
    from_body.unwrap_or_else(|| format!("{action} failed ({status})"))
}

impl Client {
    /// Upload the file at `path` to a task or project. Returns the attachment
    /// the server stored (201 `{id, filename, filePath, thumbnailPath,
    /// mimeType, size, uploadedAt}`).
    pub(crate) async fn upload_attachment(
        &self,
        parent: &AttachParent,
        path: &Path,
    ) -> Result<Attachment> {
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment")
            .to_string();
        let read_path = path.to_path_buf();
        let bytes = tokio::task::spawn_blocking(move || std::fs::read(&read_path))
            .await
            .context("File read task failed")?
            .with_context(|| format!("Can't read {}", path.display()))?;

        let timeout = upload_timeout(bytes.len());
        let (field, id) = parent.form_field();
        let form = reqwest::multipart::Form::new()
            .part(
                "file",
                reqwest::multipart::Part::bytes(bytes).file_name(filename),
            )
            .text(field, id.to_string());

        let url = format!("{}/attachments", self.base_url);
        let resp = self
            .authed_request_on(Lane::Upload, reqwest::Method::POST, &url)
            .await?
            .timeout(timeout)
            .multipart(form)
            .send()
            .await
            .map_err(|e| anyhow::anyhow!(describe_send_error("Upload", &e)))?;

        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(anyhow::anyhow!(server_error_text("Upload", status, &body)));
        }
        serde_json::from_str(&body).context("Upload succeeded but the reply was unreadable")
    }

    /// `GET /api/attachments/{id}/download`, read in chunks: at most
    /// `limit` bytes are kept, and each wait (the response, every chunk) is
    /// bounded by `stall`. [`DownloadLimit::Truncate`] stops reading past the
    /// limit and marks the result cut; [`DownloadLimit::Refuse`] fails
    /// instead. A 404 is [`AttachmentMissing`].
    pub(crate) async fn download_attachment(
        &self,
        attachment_id: &str,
        limit: DownloadLimit,
        stall: Duration,
    ) -> Result<CappedDownload> {
        let url = format!("{}/attachments/{attachment_id}/download", self.base_url);
        let request = self
            .authed_request_builder(reqwest::Method::GET, &url)
            .await?
            .send();
        let mut resp = tokio::time::timeout(stall, request)
            .await
            .map_err(|_| anyhow::anyhow!("Download stalled: no answer from the server"))?
            .map_err(|e| anyhow::anyhow!(describe_send_error("Download", &e)))?;
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(AttachmentMissing.into());
        }
        if !status.is_success() {
            let body = tokio::time::timeout(stall, resp.text())
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
            return Err(anyhow::anyhow!(server_error_text(
                "Download", status, &body
            )));
        }
        let cap = limit.bytes();
        let mut bytes = Vec::new();
        loop {
            let chunk = tokio::time::timeout(stall, resp.chunk())
                .await
                .map_err(|_| anyhow::anyhow!("Download stalled"))?
                .context("Download was cut short")?;
            let Some(chunk) = chunk else {
                return Ok(CappedDownload {
                    bytes,
                    truncated: false,
                });
            };
            let room = cap.saturating_sub(bytes.len());
            if chunk.len() > room {
                if let DownloadLimit::Refuse(_) = limit {
                    anyhow::bail!("The file is larger than {} MiB", cap / (1024 * 1024));
                }
                bytes.extend_from_slice(&chunk[..room]);
                return Ok(CappedDownload {
                    bytes,
                    truncated: true,
                });
            }
            bytes.extend_from_slice(&chunk);
        }
    }

    /// `GET /api/attachments/{id}/download`: the file's bytes. A 404 is
    /// [`AttachmentMissing`].
    pub(crate) async fn fetch_attachment(&self, attachment_id: &str) -> Result<Vec<u8>> {
        let url = format!("{}/attachments/{attachment_id}/download", self.base_url);
        let resp = self
            .authed_request_builder(reqwest::Method::GET, &url)
            .await?
            .send()
            .await
            .map_err(|e| anyhow::anyhow!(describe_send_error("Download", &e)))?;
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(AttachmentMissing.into());
        }
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!(server_error_text(
                "Download", status, &body
            )));
        }
        Ok(resp
            .bytes()
            .await
            .context("Download was cut short")?
            .to_vec())
    }

    /// The parent's current attachment list, from its item GET
    /// (`/api/tasks/{id}` or `/api/projects/{id}`).
    pub(crate) async fn parent_attachments(
        &self,
        parent: &AttachParent,
    ) -> Result<Vec<Attachment>> {
        #[derive(serde::Deserialize)]
        struct Parent {
            #[serde(default)]
            attachments: Option<Vec<Attachment>>,
        }
        let url = match parent {
            AttachParent::Task(id) => format!("{}/tasks/{id}", self.base_url),
            AttachParent::Project(id) => format!("{}/projects/{id}", self.base_url),
        };
        let resp = self
            .authed_request_builder(reqwest::Method::GET, &url)
            .await?
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|e| anyhow::anyhow!(describe_send_error("Refresh", &e)))?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(anyhow::anyhow!(server_error_text("Refresh", status, &body)));
        }
        let parent: Parent = serde_json::from_str(&body)
            .context("Refresh succeeded but the reply was unreadable")?;
        Ok(parent.attachments.unwrap_or_default())
    }

    /// `DELETE /api/attachments/{id}`: hard delete of the file, thumbnails and
    /// row.
    pub(crate) async fn delete_attachment(&self, attachment_id: &str) -> Result<()> {
        let url = format!("{}/attachments/{}", self.base_url, attachment_id);
        let resp = self
            .authed_request_builder(reqwest::Method::DELETE, &url)
            .await?
            .send()
            .await
            .map_err(|e| anyhow::anyhow!(describe_send_error("Delete", &e)))?;
        let status = resp.status();
        if status.is_success() {
            return Ok(());
        }
        let body = resp.text().await.unwrap_or_default();
        Err(anyhow::anyhow!(server_error_text("Delete", status, &body)))
    }
}

fn describe_send_error(action: &str, e: &reqwest::Error) -> String {
    if e.is_timeout() {
        format!("{action} timed out")
    } else {
        format!("{action} failed: {e}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::test_server::{client_for, serve_once};

    fn temp_file(name: &str, content: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, content).unwrap();
        (dir, path)
    }

    #[tokio::test]
    async fn upload_posts_multipart_with_the_file_and_exactly_one_parent_field() {
        let (base, server) = serve_once(
            "201 Created",
            r#"{"id":"a1","filename":"taxi.pdf","filePath":"p","thumbnailPath":null,"mimeType":"application/pdf","size":9,"uploadedAt":"2026-10-13T10:00:00+00:00"}"#,
        )
        .await;
        let (client, _tokens) = client_for(base);
        let (_dir, path) = temp_file("taxi.pdf", b"%PDF-body");

        let att = client
            .upload_attachment(&AttachParent::Task("t-9".into()), &path)
            .await
            .unwrap();

        assert_eq!(att.id, "a1");
        assert_eq!(att.filename.as_deref(), Some("taxi.pdf"));
        let req = server.await.unwrap();
        assert!(req.starts_with("POST /attachments"), "{req}");
        assert!(
            req.to_ascii_lowercase()
                .contains("authorization: bearer tok")
        );
        assert!(req.to_ascii_lowercase().contains("multipart/form-data"));
        assert!(req.contains(r#"name="file"; filename="taxi.pdf""#), "{req}");
        assert!(req.contains(r#"name="taskId""#) && req.contains("t-9"));
        assert!(!req.contains(r#"name="projectId""#));
    }

    #[tokio::test]
    async fn a_404_download_is_attachment_missing() {
        let (base, server) =
            serve_once("404 Not Found", r#"{"detail":"Attachment not found"}"#).await;
        let (client, _tokens) = client_for(base);

        let err = client.fetch_attachment("a1").await.unwrap_err();

        assert!(err.downcast_ref::<AttachmentMissing>().is_some(), "{err:#}");
        assert!(
            server
                .await
                .unwrap()
                .starts_with("GET /attachments/a1/download")
        );
    }

    #[tokio::test]
    async fn parent_attachments_reads_the_item_get() {
        let (base, server) = serve_once(
            "200 OK",
            r#"{"id":"t-9","title":"x","attachments":[{"id":"a2","filename":"b.png"}]}"#,
        )
        .await;
        let (client, _tokens) = client_for(base);

        let list = client
            .parent_attachments(&AttachParent::Task("t-9".into()))
            .await
            .unwrap();

        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "a2");
        assert!(server.await.unwrap().starts_with("GET /tasks/t-9"));
    }

    #[tokio::test]
    async fn a_null_attachment_list_is_empty() {
        let (base, _server) = serve_once("200 OK", r#"{"id":"p1","attachments":null}"#).await;
        let (client, _tokens) = client_for(base);
        let list = client
            .parent_attachments(&AttachParent::Project("p1".into()))
            .await
            .unwrap();
        assert!(list.is_empty());
    }

    #[tokio::test]
    async fn a_project_upload_sends_project_id_only() {
        let (base, server) = serve_once("201 Created", r#"{"id":"a2"}"#).await;
        let (client, _tokens) = client_for(base);
        let (_dir, path) = temp_file("venue.png", b"png");

        client
            .upload_attachment(&AttachParent::Project("p-3".into()), &path)
            .await
            .unwrap();

        let req = server.await.unwrap();
        assert!(req.contains(r#"name="projectId""#) && req.contains("p-3"));
        assert!(!req.contains(r#"name="taskId""#));
    }

    #[tokio::test]
    async fn a_415_shows_the_servers_error_text() {
        let (base, server) = serve_once(
            "415 Unsupported Media Type",
            r#"{"error":"File type not allowed"}"#,
        )
        .await;
        let (client, _tokens) = client_for(base);
        let (_dir, path) = temp_file("x.exe", b"MZ");

        let err = client
            .upload_attachment(&AttachParent::Task("t".into()), &path)
            .await
            .unwrap_err();

        assert_eq!(err.to_string(), "File type not allowed");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn delete_hits_the_attachment_url_and_maps_errors() {
        let (base, server) = serve_once("200 OK", r#"{"message":"deleted"}"#).await;
        let (client, _tokens) = client_for(base);
        client.delete_attachment("a1").await.unwrap();
        let req = server.await.unwrap();
        assert!(req.starts_with("DELETE /attachments/a1 "), "{req}");

        let (base, server) =
            serve_once("404 Not Found", r#"{"error":"Attachment not found"}"#).await;
        let (client, _tokens) = client_for(base);
        let err = client.delete_attachment("gone").await.unwrap_err();
        assert_eq!(err.to_string(), "Attachment not found");
        server.await.unwrap();
    }

    #[test]
    fn error_text_falls_back_to_the_status_for_non_json_bodies() {
        let status = reqwest::StatusCode::BAD_GATEWAY;
        assert_eq!(
            server_error_text("Upload", status, "<html>nginx</html>"),
            "Upload failed (502 Bad Gateway)"
        );
        assert_eq!(
            server_error_text("Upload", status, r#"{"message":"too big"}"#),
            "too big"
        );
    }

    #[test]
    fn error_text_prefers_the_sentence_over_the_code() {
        let status = reqwest::StatusCode::UNPROCESSABLE_ENTITY;
        for (body, expected) in [
            (
                r#"{"error":"invalid_rrule","message":"That rule never repeats."}"#,
                "That rule never repeats.",
            ),
            (r#"{"error":"x","detail":"Bad date"}"#, "Bad date"),
            (r#"{"error":"No file uploaded"}"#, "No file uploaded"),
            (r#"{"error":"Too big","message":" "}"#, "Too big"),
        ] {
            assert_eq!(server_error_text("Upload", status, body), expected);
        }
    }

    fn ok_response(body: &[u8]) -> Vec<u8> {
        let mut r = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        r.extend_from_slice(body);
        r
    }

    const STALL: Duration = Duration::from_secs(5);

    #[tokio::test]
    async fn a_capped_download_stops_reading_past_the_limit() {
        let body = vec![b'a'; 3 * 1024 * 1024];
        let (base, _server) = crate::api::test_server::serve_raw(ok_response(&body)).await;
        let (client, _tokens) = client_for(base);
        let got = client
            .download_attachment("a1", DownloadLimit::Truncate(1024 * 1024 + 8), STALL)
            .await
            .unwrap();
        assert!(got.truncated);
        assert_eq!(got.bytes.len(), 1024 * 1024 + 8);
    }

    #[tokio::test]
    async fn a_small_download_is_whole() {
        let (base, server) = crate::api::test_server::serve_raw(ok_response(b"hello")).await;
        let (client, _tokens) = client_for(base);
        let got = client
            .download_attachment("a1", DownloadLimit::Refuse(1024), STALL)
            .await
            .unwrap();
        assert!(!got.truncated);
        assert_eq!(got.bytes, b"hello");
        assert!(
            server
                .await
                .unwrap()
                .starts_with("GET /attachments/a1/download")
        );
    }

    #[tokio::test]
    async fn a_download_over_a_refusing_limit_fails() {
        let body = vec![b'x'; 4096];
        let (base, _server) = crate::api::test_server::serve_raw(ok_response(&body)).await;
        let (client, _tokens) = client_for(base);
        let err = client
            .download_attachment("a1", DownloadLimit::Refuse(1024), STALL)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("larger than"), "{err:#}");
    }

    #[tokio::test]
    async fn a_download_that_stops_sending_is_abandoned() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let _ = socket.read(&mut buf).await;
            let head = "HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nfirst";
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.flush().await.unwrap();
            // Never send the rest.
            tokio::time::sleep(Duration::from_secs(10)).await;
        });
        let (client, _tokens) = client_for(format!("http://{addr}"));
        let started = std::time::Instant::now();
        let err = client
            .download_attachment(
                "a1",
                DownloadLimit::Refuse(1024),
                Duration::from_millis(300),
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("stalled"), "{err:#}");
        assert!(started.elapsed() < Duration::from_secs(5));
        server.abort();
    }

    #[tokio::test]
    async fn a_404_capped_download_is_attachment_missing() {
        let (base, _server) = serve_once("404 Not Found", r#"{"detail":"gone"}"#).await;
        let (client, _tokens) = client_for(base);
        let err = client
            .download_attachment("a1", DownloadLimit::Truncate(10), STALL)
            .await
            .unwrap_err();
        assert!(err.downcast_ref::<AttachmentMissing>().is_some(), "{err:#}");
    }
}
