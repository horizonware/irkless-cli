//! Upload / delete attachment flow (`add-cli-attachments`): the cache write
//! and removal against a real `Store`, through a fake `AttachmentApi`.

use std::cell::RefCell;
use std::fs;

use tempfile::TempDir;

use super::handler_tests::{harness, store_task, task_needs_sync};
use super::*;
use crate::core::attachments::AttachParent;
use crate::runtime::mutations::attachments::AttachmentApi;

fn task(id: &str, title: &str) -> Task {
    Task {
        id: id.to_string(),
        title: title.to_string(),
        is_in_inbox: true,
        ..Default::default()
    }
}

fn project(id: &str) -> Project {
    Project {
        id: id.to_string(),
        name: id.to_string(),
        ..Default::default()
    }
}

fn attachment(id: &str, name: &str) -> crate::models::Attachment {
    crate::models::Attachment {
        id: id.to_string(),
        filename: Some(name.to_string()),
        file_path: None,
        thumbnail_path: None,
        mime_type: None,
        size: Some(3),
        expires_at: None,
        expired_at: None,
    }
}

/// Canned answers; records every call so "nothing was sent" is assertable.
struct FakeApi {
    upload: Result<crate::models::Attachment, String>,
    delete: Result<(), String>,
    listed: Result<Vec<crate::models::Attachment>, String>,
    calls: RefCell<Vec<String>>,
}

impl FakeApi {
    fn ok(att: crate::models::Attachment) -> Self {
        Self {
            upload: Ok(att),
            delete: Ok(()),
            listed: Ok(Vec::new()),
            calls: RefCell::default(),
        }
    }
    fn failing(message: &str) -> Self {
        Self {
            upload: Err(message.to_string()),
            delete: Err(message.to_string()),
            listed: Err(message.to_string()),
            calls: RefCell::default(),
        }
    }
}

#[async_trait::async_trait(?Send)]
impl AttachmentApi for FakeApi {
    async fn upload(
        &self,
        parent: &AttachParent,
        path: &std::path::Path,
    ) -> anyhow::Result<crate::models::Attachment> {
        self.calls
            .borrow_mut()
            .push(format!("upload {parent:?} {}", path.display()));
        self.upload.clone().map_err(|m| anyhow::anyhow!(m))
    }
    async fn delete(&self, id: &str) -> anyhow::Result<()> {
        self.calls.borrow_mut().push(format!("delete {id}"));
        self.delete.clone().map_err(|m| anyhow::anyhow!(m))
    }
    async fn parent_attachments(
        &self,
        parent: &AttachParent,
    ) -> anyhow::Result<Vec<crate::models::Attachment>> {
        self.calls.borrow_mut().push(format!("list {parent:?}"));
        self.listed.clone().map_err(|m| anyhow::anyhow!(m))
    }
}

fn file(dir: &TempDir, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, bytes).unwrap();
    path
}

fn no_undo_entry(app: &App) -> bool {
    app.undo
        .history
        .peek_undo(&app.current_view_key())
        .is_none()
}

fn task_parent() -> AttachParent {
    AttachParent::Task("t1".to_string())
}

#[tokio::test]
async fn upload_caches_the_attachment_without_dirtying_the_task_or_undo() {
    let (h, mut app, tmp, mut rx) = harness();
    let path = file(&tmp, "taxi.pdf", b"pdf");
    let api = FakeApi::ok(attachment("a1", "taxi.pdf"));

    app.apply_outcome(
        h.upload_attachment_with(Some(&api), task_parent(), path)
            .await,
    );

    let stored = store_task(&h).unwrap();
    assert_eq!(stored.attachments.len(), 1, "persisted in the store");
    assert_eq!(stored.attachments[0].id, "a1");
    assert_eq!(
        app.data.tasks[0].attachments.len(),
        1,
        "visible without sync"
    );
    assert!(!task_needs_sync(&h), "the task is not marked for a push");
    assert!(rx.try_recv().is_err(), "no sync signal");
    assert!(no_undo_entry(&app), "no undo entry");
    let line = app.undo.feedback.as_deref().unwrap();
    assert!(
        line.contains("taxi.pdf") && line.contains("can't be undone"),
        "{line}"
    );
}

#[tokio::test]
async fn a_server_refusal_shows_its_text_and_caches_nothing() {
    let (h, mut app, tmp, _rx) = harness();
    let path = file(&tmp, "x.exe", b"MZ");
    let api = FakeApi::failing("File type not allowed");

    app.apply_outcome(
        h.upload_attachment_with(Some(&api), task_parent(), path)
            .await,
    );

    assert_eq!(app.undo.feedback.as_deref(), Some("File type not allowed"));
    assert!(store_task(&h).unwrap().attachments.is_empty());
    assert!(app.data.tasks[0].attachments.is_empty());
}

#[tokio::test]
async fn an_unsynced_parent_is_refused_before_any_call() {
    let (h, mut app, tmp, _rx) = harness();
    let mut fresh = task("t-new", "Offline task");
    fresh.is_in_inbox = true;
    h.store.lock().await.add_entity(fresh.clone()).unwrap();
    app.data.tasks.push(fresh);
    let path = file(&tmp, "a.pdf", b"x");
    let api = FakeApi::ok(attachment("a1", "a.pdf"));

    app.apply_outcome(
        h.upload_attachment_with(Some(&api), AttachParent::Task("t-new".to_string()), path)
            .await,
    );

    assert!(app.undo.feedback.as_deref().unwrap().contains("Sync first"));
    assert!(api.calls.borrow().is_empty(), "nothing was sent");
}

#[tokio::test]
async fn offline_refuses_and_queues_nothing() {
    let (h, mut app, tmp, mut rx) = harness();
    let path = file(&tmp, "a.pdf", b"x");

    app.apply_outcome(h.upload_attachment_with(None, task_parent(), path).await);

    assert!(app.undo.feedback.as_deref().unwrap().contains("connection"));
    assert!(!app.has_pending_mutations());
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn a_file_over_the_cap_is_refused_before_any_call() {
    let (h, mut app, tmp, _rx) = harness();
    let path = tmp.path().join("big.bin");
    fs::File::create(&path)
        .unwrap()
        .set_len(crate::core::attachments::MAX_ATTACHMENT_BYTES + 1)
        .unwrap();
    let api = FakeApi::ok(attachment("a1", "big.bin"));

    app.apply_outcome(
        h.upload_attachment_with(Some(&api), task_parent(), path)
            .await,
    );

    assert!(app.undo.feedback.as_deref().unwrap().contains("100 MiB"));
    assert!(api.calls.borrow().is_empty());
}

#[tokio::test]
async fn a_project_upload_lands_on_the_project() {
    let (h, mut app, tmp, _rx) = harness();
    let proj = project("p1");
    h.store
        .lock()
        .await
        .merge_snapshot(vec![proj.clone()])
        .unwrap();
    app.data.projects.push(proj);
    let path = file(&tmp, "venue.png", b"png");
    let api = FakeApi::ok(attachment("a2", "venue.png"));

    app.apply_outcome(
        h.upload_attachment_with(Some(&api), AttachParent::Project("p1".to_string()), path)
            .await,
    );

    assert_eq!(app.data.projects[0].attachments[0].id, "a2");
    let stored = h.store.lock().await.load_workspace().unwrap().projects;
    assert_eq!(stored[0].attachments[0].id, "a2");
}

async fn seed_attachment(h: &StoreHandler, app: &mut App) {
    h.store
        .lock()
        .await
        .patch_without_sync::<Task>("t1", |t| {
            t.attachments.push(attachment("a1", "taxi.pdf"));
        })
        .unwrap();
    app.data.tasks[0]
        .attachments
        .push(attachment("a1", "taxi.pdf"));
    app.image_preview
        .cache
        .insert("attachment_a1".to_string(), vec![1, 2, 3]);
}

#[tokio::test]
async fn delete_removes_it_from_store_cache_and_preview_cache() {
    let (h, mut app, _tmp, mut rx) = harness();
    seed_attachment(&h, &mut app).await;
    let api = FakeApi::ok(attachment("unused", "unused"));

    app.apply_outcome(
        h.delete_attachment_with(
            &app.mutation_context(),
            Some(&api),
            task_parent(),
            "a1".to_string(),
        )
        .await,
    );

    assert_eq!(api.calls.borrow().as_slice(), ["delete a1"]);
    assert!(store_task(&h).unwrap().attachments.is_empty());
    assert!(app.data.tasks[0].attachments.is_empty());
    assert!(!app.image_preview.cache.contains_key("attachment_a1"));
    assert!(!task_needs_sync(&h));
    assert!(rx.try_recv().is_err());
    assert!(no_undo_entry(&app));
    let line = app.undo.feedback.as_deref().unwrap();
    assert!(
        line.contains("taxi.pdf") && line.contains("can't be undone"),
        "{line}"
    );
}

#[tokio::test]
async fn a_failed_delete_keeps_the_attachment() {
    let (h, mut app, _tmp, _rx) = harness();
    seed_attachment(&h, &mut app).await;
    let api = FakeApi::failing("Attachment not found");

    app.apply_outcome(
        h.delete_attachment_with(
            &app.mutation_context(),
            Some(&api),
            task_parent(),
            "a1".to_string(),
        )
        .await,
    );

    assert_eq!(app.undo.feedback.as_deref(), Some("Attachment not found"));
    assert_eq!(store_task(&h).unwrap().attachments.len(), 1);
    assert_eq!(app.data.tasks[0].attachments.len(), 1);
    assert!(app.image_preview.cache.contains_key("attachment_a1"));
}

#[tokio::test]
async fn offline_delete_is_refused() {
    let (h, mut app, _tmp, _rx) = harness();
    seed_attachment(&h, &mut app).await;

    app.apply_outcome(
        h.delete_attachment_with(
            &app.mutation_context(),
            None,
            task_parent(),
            "a1".to_string(),
        )
        .await,
    );

    assert!(app.undo.feedback.as_deref().unwrap().contains("connection"));
    assert_eq!(app.data.tasks[0].attachments.len(), 1);
}

/// What `reconcile_missing_attachment_with` left behind for seeded `a1`.
async fn reconcile(api: FakeApi) -> (StoreHandler, App, TempDir, String) {
    let (h, mut app, tmp, _rx) = harness();
    seed_attachment(&h, &mut app).await;
    let att = app.data.tasks[0].attachments[0].clone();

    app.apply_outcome(
        h.reconcile_missing_attachment_with(&api, task_parent(), att)
            .await,
    );

    assert_eq!(api.calls.borrow().as_slice(), ["list Task(\"t1\")"]);
    assert!(no_undo_entry(&app));
    assert!(!task_needs_sync(&h), "attachments never dirty the parent");
    let line = app.undo.feedback.clone().unwrap();
    (h, app, tmp, line)
}

#[tokio::test]
async fn a_404_for_an_attachment_removed_elsewhere_drops_it() {
    let mut api = FakeApi::ok(attachment("unused", "unused"));
    api.listed = Ok(vec![attachment("a9", "other.png")]);

    let (h, app, _tmp, line) = reconcile(api).await;

    assert!(store_task(&h).unwrap().attachments.is_empty());
    assert!(app.data.tasks[0].attachments.is_empty());
    assert!(!app.image_preview.cache.contains_key("attachment_a1"));
    assert!(
        line.contains("taxi.pdf was removed on another device"),
        "{line}"
    );
}

#[tokio::test]
async fn a_404_for_an_attachment_still_listed_keeps_it() {
    let mut api = FakeApi::ok(attachment("unused", "unused"));
    api.listed = Ok(vec![attachment("a1", "taxi.pdf")]);

    let (h, app, _tmp, line) = reconcile(api).await;

    assert_eq!(store_task(&h).unwrap().attachments.len(), 1);
    assert_eq!(app.data.tasks[0].attachments.len(), 1);
    assert!(line.contains("can't find its file"), "{line}");
}

#[tokio::test]
async fn a_failed_refresh_keeps_it_and_says_sync_will_tell() {
    let (h, app, _tmp, line) = reconcile(FakeApi::failing("offline")).await;

    assert_eq!(store_task(&h).unwrap().attachments.len(), 1);
    assert_eq!(app.data.tasks[0].attachments.len(), 1);
    assert!(line.contains("next sync"), "{line}");
}
