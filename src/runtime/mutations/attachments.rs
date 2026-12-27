//! Attachment upload / delete (`add-cli-attachments`): the network call and
//! the cache write, outside the `ChangeSet` path. Also the reconcile after a
//! download 404s.
//!
//! No undo entry (the server hard-deletes, and undoing an upload would
//! destroy the file), no sync-race guard, nothing queued when offline. The
//! result is written into the cached parent — in `App` and in the store —
//! without marking the parent dirty: task and project PUTs never carry
//! attachments.

use std::path::{Path, PathBuf};

use super::store_handler::StoreHandler;
use crate::api::Client;
use crate::app::attachments::path::check_file;
use crate::app::feedback::Feedback;
use crate::app::mutation_outcome::{MutationContext, MutationOutcome, UiEffect};
use crate::core::attachments::{AttachParent, MissingFile, guard};
use crate::core::sanitize::sanitize_line;
use crate::core::workspace::WorkspaceData;
use crate::models::{Attachment, Project, Task};

/// The server calls, behind a seam so the flows test without a network.
#[async_trait::async_trait(?Send)]
pub(crate) trait AttachmentApi {
    async fn upload(&self, parent: &AttachParent, path: &Path) -> anyhow::Result<Attachment>;
    async fn delete(&self, attachment_id: &str) -> anyhow::Result<()>;
    async fn parent_attachments(&self, parent: &AttachParent) -> anyhow::Result<Vec<Attachment>>;
}

#[async_trait::async_trait(?Send)]
impl AttachmentApi for Client {
    async fn upload(&self, parent: &AttachParent, path: &Path) -> anyhow::Result<Attachment> {
        self.upload_attachment(parent, path).await
    }

    async fn delete(&self, attachment_id: &str) -> anyhow::Result<()> {
        self.delete_attachment(attachment_id).await
    }

    async fn parent_attachments(&self, parent: &AttachParent) -> anyhow::Result<Vec<Attachment>> {
        Client::parent_attachments(self, parent).await
    }
}

/// The attachment's name for the status line, as one printable line.
fn display_name(att: &Attachment) -> String {
    sanitize_line(att.filename.as_deref().unwrap_or("attachment"))
}

impl StoreHandler {
    /// The parent's stored sync state (`None` = unknown to the store).
    async fn parent_sync_state(
        &self,
        parent: &AttachParent,
    ) -> Option<crate::core::sync_metadata::SyncState> {
        let store = self.store.lock().await;
        match parent {
            AttachParent::Task(id) => store.sync_state_of::<Task>(id),
            AttachParent::Project(id) => store.sync_state_of::<Project>(id),
        }
        .ok()
        .flatten()
    }

    /// Write the parent's attachment list change to the store, leaving its
    /// sync state alone. Failure is logged: the cache and the server already
    /// agree, and the next pull restores the store.
    async fn patch_parent_attachments(
        &self,
        parent: &AttachParent,
        change: impl FnOnce(&mut Vec<Attachment>),
    ) {
        let store = self.store.lock().await;
        let result = match parent {
            AttachParent::Task(id) => store.patch_without_sync::<Task>(id, |t| {
                change(&mut t.attachments);
            }),
            AttachParent::Project(id) => store.patch_without_sync::<Project>(id, |p| {
                change(&mut p.attachments);
            }),
        };
        if let Err(e) = result {
            log::error!("Failed to cache attachment change locally: {e:#}");
        }
    }

    pub(crate) async fn upload_attachment_with(
        &self,
        api: Option<&dyn AttachmentApi>,
        parent: AttachParent,
        path: PathBuf,
    ) -> MutationOutcome {
        let state = self.parent_sync_state(&parent).await;
        if let Err(msg) = guard(api.is_some(), state.as_ref()) {
            return MutationOutcome::notice(msg);
        }
        let Some(api) = api else {
            return MutationOutcome::default();
        };
        if let Err(refusal) = check_file(&path) {
            return MutationOutcome::notice(refusal.message());
        }
        match api.upload(&parent, &path).await {
            Ok(att) => {
                let name = display_name(&att);
                let stored = att.clone();
                self.patch_parent_attachments(&parent, move |list| {
                    if !list.iter().any(|a| a.id == stored.id) {
                        list.push(stored);
                    }
                })
                .await;
                MutationOutcome {
                    feedback: Some(Feedback::Attached(name)),
                    effects: vec![UiEffect::CacheAttachmentAdded(parent, att)],
                    ..MutationOutcome::default()
                }
            }
            Err(e) => MutationOutcome::notice(format!("{e}")),
        }
    }

    pub(crate) async fn delete_attachment_with(
        &self,
        ctx: &MutationContext,
        api: Option<&dyn AttachmentApi>,
        parent: AttachParent,
        attachment_id: String,
    ) -> MutationOutcome {
        let state = self.parent_sync_state(&parent).await;
        if let Err(msg) = guard(api.is_some(), state.as_ref()) {
            return MutationOutcome::notice(msg);
        }
        let Some(api) = api else {
            return MutationOutcome::default();
        };
        let name = attachments_of(&ctx.workspace, &parent)
            .iter()
            .find(|a| a.id == attachment_id)
            .map_or_else(|| "attachment".to_string(), display_name);
        match api.delete(&attachment_id).await {
            Ok(()) => {
                let id = attachment_id.clone();
                self.patch_parent_attachments(&parent, move |list| list.retain(|a| a.id != id))
                    .await;
                MutationOutcome {
                    feedback: Some(Feedback::AttachmentDeleted(name)),
                    effects: vec![UiEffect::CacheAttachmentRemoved(parent, attachment_id)],
                    ..MutationOutcome::default()
                }
            }
            Err(e) => MutationOutcome::notice(format!("{e}")),
        }
    }

    /// A download 404'd. Ask the server for the parent's current list rather
    /// than guess, then [`Self::reconcile_missing_attachment`].
    pub(crate) async fn reconcile_missing_attachment_with(
        &self,
        api: &dyn AttachmentApi,
        parent: AttachParent,
        attachment: Attachment,
    ) -> MutationOutcome {
        let listed = api
            .parent_attachments(&parent)
            .await
            .inspect_err(|e| log::warn!("Attachment refresh failed: {e:#}"))
            .ok();
        self.reconcile_missing_attachment(MissingFile {
            parent,
            attachment,
            listed,
        })
        .await
    }

    /// Not listed any more means the file was removed on another device before
    /// sync caught up, so drop it from the cache; still listed means the row
    /// outlived its stored file, so keep it and say so.
    pub(super) async fn reconcile_missing_attachment(
        &self,
        missing: MissingFile,
    ) -> MutationOutcome {
        let MissingFile {
            parent,
            attachment,
            listed,
        } = missing;
        let name = display_name(&attachment);
        let mut effects = Vec::new();
        let feedback = match listed {
            Some(list) if list.iter().all(|a| a.id != attachment.id) => {
                let id = attachment.id.clone();
                self.patch_parent_attachments(&parent, move |list| list.retain(|a| a.id != id))
                    .await;
                effects.push(UiEffect::CacheAttachmentRemoved(parent, attachment.id));
                Feedback::AttachmentRemovedElsewhere(name)
            }
            Some(_) => Feedback::AttachmentFileMissing(name),
            None => Feedback::AttachmentLoadFailed(name),
        };
        MutationOutcome {
            feedback: Some(feedback),
            effects,
            ..MutationOutcome::default()
        }
    }
}

/// The cached attachments of `parent` (empty when it isn't cached).
fn attachments_of(workspace: &WorkspaceData, parent: &AttachParent) -> Vec<Attachment> {
    match parent {
        AttachParent::Task(id) => workspace
            .tasks
            .iter()
            .find(|t| t.id == *id)
            .map(|t| t.attachments.clone()),
        AttachParent::Project(id) => workspace
            .projects
            .iter()
            .find(|p| p.id == *id)
            .map(|p| p.attachments.clone()),
    }
    .unwrap_or_default()
}
