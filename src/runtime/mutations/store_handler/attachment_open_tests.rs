//! `OpenAttachment` online (`att-viewers`): the download through a loopback
//! server into the text viewer, and a 404 that opens nothing.

use tempfile::TempDir;

use super::handler_tests::harness;
use crate::api::test_server::{client_for, serve_once, serve_raw};
use crate::app::attachments::temp::ViewerFiles;
use crate::app::{InputMode, PendingMutation};
use crate::core::attachments::AttachParent;
use crate::models::Attachment;
use crate::runtime::mutations::process_next_mutation;

fn attachment(id: &str, name: &str) -> Attachment {
    Attachment {
        id: id.to_string(),
        filename: Some(name.to_string()),
        file_path: None,
        thumbnail_path: None,
        mime_type: Some("text/markdown".to_string()),
        size: Some(17),
        expires_at: None,
        expired_at: None,
    }
}

#[tokio::test]
async fn a_downloaded_text_file_opens_in_the_viewer() {
    let (mut h, mut app, _tmp, _rx) = harness();
    let body = b"# Plan\n\x1b[2Jstep 1";
    let mut response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/markdown\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    response.extend_from_slice(body);
    let (url, server) = serve_raw(response).await;
    let (client, _tokens) = client_for(url);
    h.client = Some(std::sync::Arc::new(client));

    app.enqueue_mutation(PendingMutation::OpenAttachment(
        AttachParent::Task("t1".to_string()),
        attachment("a1", "plan.md"),
    ));
    // First tick: only the "Opening…" line, drawn before the download.
    assert!(process_next_mutation(&mut app, &h).await);
    assert_eq!(app.undo.feedback.as_deref(), Some("Opening plan.md…"));
    assert!(app.has_pending_mutations(), "requeued for the next tick");
    // Next tick: the download.
    assert!(process_next_mutation(&mut app, &h).await);

    let request = server.await.unwrap();
    assert!(
        request.starts_with("GET /attachments/a1/download"),
        "{request}"
    );
    assert!(matches!(app.input_mode, InputMode::AttachmentViewer));
    let viewer = app.attach.viewer.as_mut().unwrap();
    viewer.layout(80, 10);
    assert_eq!(viewer.title, "plan.md");
    assert_eq!(viewer.visible(), ["# Plan", "step 1"]);
}

#[tokio::test]
async fn a_404_opens_nothing_and_writes_no_file() {
    let (mut h, mut app, _tmp, _rx) = harness();
    let root = TempDir::new().unwrap();
    app.attach.files = ViewerFiles::new(
        root.path().to_path_buf(),
        Box::new(|_| panic!("a missing file must never reach the opener")),
    );
    let (url, _server) = serve_once("404 Not Found", r#"{"detail":"gone"}"#).await;
    let (client, _tokens) = client_for(url);
    h.client = Some(std::sync::Arc::new(client));

    app.enqueue_mutation(PendingMutation::OpenAttachment(
        AttachParent::Task("t1".to_string()),
        attachment("a1", "scan.pdf"),
    ));
    assert!(process_next_mutation(&mut app, &h).await);
    assert!(
        app.has_pending_mutations(),
        "requeued behind the Opening… line"
    );
    assert!(process_next_mutation(&mut app, &h).await);

    assert!(matches!(app.input_mode, InputMode::Normal));
    assert!(app.attach.viewer.is_none());
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
}
