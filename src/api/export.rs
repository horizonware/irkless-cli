//! Data export: `POST /api/export/data` and `POST /api/export/zip`.
//!
//! `/data` never answers with a file. It answers a JSON envelope
//! `{success, data, filename, size}` where `data` is an object for the JSON
//! formats and a string for csv / xml, so it is read whole. `/zip` streams the
//! archive with a `Content-Disposition` filename; the caller reads it chunk by
//! chunk. Both are open to a read-only (expired) account: the server's 402
//! gate refuses export only once the account is locked.

use anyhow::{Context, Result};
use serde_json::Value;

use super::http::Lane;
use super::refusal::explained;
use super::{Client, body};

/// Every data type the server exports. Sent explicitly: left out, the server
/// defaults to tasks, projects, areas and tags only (no collections, plans or
/// attachment records). The backup format ignores it (always complete); csv
/// reads only the tasks.
const ALL_DATA_TYPES: [&str; 7] = [
    "tasks",
    "projects",
    "areas",
    "tags",
    "collections",
    "plans",
    "attachments",
];

fn request_body(format: &str) -> Value {
    serde_json::json!({ "format": format, "dataTypes": ALL_DATA_TYPES })
}

/// What `/export/data` carried: the payload and the server's file name.
#[derive(Debug)]
pub(crate) struct ExportPayload {
    pub body: ExportBody,
    pub filename: Option<String>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum ExportBody {
    /// csv / xml: the file's text, written as-is.
    Text(String),
    /// The JSON formats: re-serialised (pretty) when written.
    Json(Value),
}

impl Client {
    /// `POST /api/export/data` with `format` (a server format name).
    pub(crate) async fn export_data(&self, format: &str) -> Result<ExportPayload> {
        let url = format!("{}/export/data", self.base_url);
        let resp = self
            .authed_request_on(Lane::Export, reqwest::Method::POST, &url)
            .await?
            .json(&request_body(format))
            .send()
            .await
            .with_context(|| format!("export request to {url} failed"))?;
        if !resp.status().is_success() {
            return Err(explained("The export", resp).await);
        }
        let body: Value = body::read_json(resp)
            .await
            .with_context(|| format!("Failed to read the export response from {url}"))?;
        parse_envelope(body)
    }

    /// `POST /api/export/zip` with `format`. Returns the successful response
    /// unread, so the caller can stream the archive to disk.
    pub(crate) async fn export_zip(&self, format: &str) -> Result<reqwest::Response> {
        let url = format!("{}/export/zip", self.base_url);
        let resp = self
            .authed_request_on(Lane::Export, reqwest::Method::POST, &url)
            .await?
            .json(&request_body(format))
            .send()
            .await
            .with_context(|| format!("export request to {url} failed"))?;
        if !resp.status().is_success() {
            return Err(explained("The export", resp).await);
        }
        Ok(resp)
    }
}

/// The payload of a `/export/data` envelope. `success: false` or a missing /
/// null `data` is an error: writing an empty export file would look like a
/// successful backup of nothing.
fn parse_envelope(mut body: Value) -> Result<ExportPayload> {
    if body.get("success").and_then(Value::as_bool) == Some(false) {
        let reason = body
            .get("error")
            .or_else(|| body.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("no reason given");
        anyhow::bail!(
            "the server could not export your data: {}",
            super::shown_body(reason)
        );
    }
    let filename = body
        .get("filename")
        .and_then(Value::as_str)
        .map(str::to_string);
    let payload = match body.get_mut("data").map(Value::take) {
        None | Some(Value::Null) => anyhow::bail!("the export response carried no data"),
        Some(Value::String(text)) => ExportBody::Text(text),
        Some(other) => ExportBody::Json(other),
    };
    Ok(ExportPayload {
        body: payload,
        filename,
    })
}

#[cfg(test)]
mod tests {
    use super::super::test_server::{client_for, serve_once};
    use super::*;
    use serde_json::json;

    #[test]
    fn envelope_string_data_is_text() {
        let p = parse_envelope(json!({
            "success": true, "data": "a,b\n", "filename": "x.csv"
        }))
        .unwrap();
        assert_eq!(p.body, ExportBody::Text("a,b\n".into()));
        assert_eq!(p.filename.as_deref(), Some("x.csv"));
    }

    #[test]
    fn envelope_object_data_is_json() {
        let p = parse_envelope(json!({"success": true, "data": {"tasks": []}})).unwrap();
        assert_eq!(p.body, ExportBody::Json(json!({"tasks": []})));
        assert_eq!(p.filename, None);
    }

    #[test]
    fn envelope_without_data_or_success_false_is_an_error() {
        assert!(parse_envelope(json!({"success": true})).is_err());
        assert!(parse_envelope(json!({"success": true, "data": null})).is_err());
        let err = parse_envelope(json!({"success": false, "error": "boom"})).unwrap_err();
        assert!(format!("{err:#}").contains("boom"));
    }

    #[tokio::test]
    async fn export_data_posts_the_format_with_client_headers() {
        let (base, seen) = serve_once(
            "200 OK",
            r#"{"success":true,"data":"t\n","filename":"irkless_export_1.csv"}"#,
        )
        .await;
        let (client, _dir) = client_for(base);
        let payload = client.export_data("csv").await.unwrap();
        assert_eq!(payload.body, ExportBody::Text("t\n".into()));
        let raw = seen.await.unwrap();
        assert!(raw.starts_with("POST /export/data "), "{raw}");
        assert!(raw.contains(r#""format":"csv""#), "{raw}");
        assert!(
            raw.contains(r#""dataTypes":["tasks","projects","areas","tags","collections","plans","attachments"]"#),
            "{raw}"
        );
        let lower = raw.to_ascii_lowercase();
        assert!(lower.contains("authorization: bearer tok"), "{raw}");
        assert!(lower.contains("x-irkless-client: cli/"), "{raw}");
    }
}
