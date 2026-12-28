//! `SaveAttachment`: download an attachment, or take it from the cache, and
//! write it where the user chose. Nothing on the server or in the store
//! changes, so there is no undo entry.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::task::{JoinError, JoinHandle};

use super::MutationHandler;
use super::foreground::{Foreground, Transfer, wait_or_cancel};
use crate::api::{AttachmentMissing, Client, DownloadLimit};
use crate::app::App;
use crate::app::attachments::save::{
    CachedFile, LeftWrite, SaveRequest, Written, shown_name, shown_path,
};
use crate::app::attachments::save_file::save_new;
use crate::app::attachments::viewer::DOWNLOAD_STALL;
use crate::app::feedback::Feedback;
use crate::app::mutation_outcome::MutationOutcome;
use crate::core::attachment_open::SYSTEM_CAP_BYTES;
use crate::core::attachments::AttachParent;
use crate::models::Attachment;

/// The most a save downloads: the server's own upload limit, so every file
/// it accepted can be saved, and a reply that never ends is cut off.
const LIMIT: DownloadLimit = DownloadLimit::Refuse(SYSTEM_CAP_BYTES);

/// The running write. Dropped before it is done, when the save is cancelled,
/// it is told to stop and left for [`dispatch`] to ask what became of it.
struct Write {
    task: Option<JoinHandle<Written>>,
    cancelled: Arc<AtomicBool>,
    left: LeftWrite,
}

impl Write {
    async fn done(mut self) -> Result<Written, JoinError> {
        let result = match &mut self.task {
            Some(task) => task.await,
            None => Ok(Err("cancelled".to_string())),
        };
        self.task = None;
        result
    }
}

impl Drop for Write {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            self.cancelled.store(true, Ordering::Release);
            self.left.put(task);
        }
    }
}

/// Run one save with the screen alive. Quitting lets it finish first, since
/// the user asked for the file; the shell then says where it went.
pub(super) async fn dispatch(
    app: &mut App,
    handler: &dyn MutationHandler,
    ui: &mut dyn Foreground,
    parent: AttachParent,
    attachment: Attachment,
    target: PathBuf,
) {
    let name = shown_name(&attachment);
    let transfer = Transfer {
        status: &format!("Downloading (Esc cancels): {name}"),
        finishing: Some("Finishing download, then quitting. Esc cancels, q quits now"),
        client: handler.image_client().map(AsRef::as_ref),
    };
    let client = transfer.client;
    let left = LeftWrite::default();
    let request = SaveRequest {
        left: left.clone(),
        cached: app.cached_file(&attachment),
        parent,
        attachment: attachment.clone(),
        target,
    };
    let ctx = app.mutation_context();
    let call = handler.handle_save_attachment(&ctx, request);
    let mut outcome = wait_or_cancel(app, ui, transfer, call).await;
    if outcome.is_none()
        && let Some(write) = left.take()
    {
        outcome = Some(after_cancel(app, ui, client, &attachment, write).await);
    }
    app.apply_outcome(
        outcome.unwrap_or_else(|| MutationOutcome::notice(format!("Cancelled; not saved: {name}"))),
    );
    if app.loop_flags.should_quit {
        // The status line of an app that is closing is never read.
        app.attach.exit_notes.extend(app.undo.feedback.clone());
    }
}

/// The save was cancelled during its write: wait for that, usually a moment,
/// and say whether the file is there. A disk that doesn't answer can be left
/// with another `Esc`.
async fn after_cancel(
    app: &mut App,
    ui: &mut dyn Foreground,
    client: Option<&Client>,
    attachment: &Attachment,
    write: JoinHandle<Written>,
) -> MutationOutcome {
    let name = shown_name(attachment);
    let transfer = Transfer {
        status: "Cancelling…",
        finishing: Some("Cancelling, then quitting…"),
        client,
    };
    match wait_or_cancel(app, ui, transfer, write).await {
        Some(Ok(Ok(path))) => saved(&path),
        Some(_) => MutationOutcome::notice(format!("Cancelled; not saved: {name}")),
        None => MutationOutcome::notice(format!("Cancelled, but it may still be saved: {name}")),
    }
}

/// The save itself. `None`: the server has no such file (404).
pub(super) async fn save(client: Option<&Client>, request: SaveRequest) -> Option<MutationOutcome> {
    let SaveRequest {
        attachment,
        target,
        cached,
        left,
        ..
    } = request;
    let not_saved = |why: String| {
        Some(feedback(Feedback::AttachmentNotSaved {
            name: shown_name(&attachment),
            why,
        }))
    };
    let cached = match (cached, client) {
        (Some(cached), _) => cached,
        (None, None) => return not_saved("it needs a connection".to_string()),
        (None, Some(client)) => {
            let call = client.download_attachment(&attachment.id, LIMIT, DOWNLOAD_STALL);
            match call.await {
                Ok(download) => CachedFile::Bytes(download.bytes),
                Err(e) if e.is::<AttachmentMissing>() => return None,
                Err(e) => {
                    log::warn!("download attachment {} to save: {e:#}", attachment.id);
                    return not_saved(e.to_string());
                }
            }
        }
    };
    let cancelled = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&cancelled);
    let task = tokio::task::spawn_blocking(move || {
        let bytes = match cached {
            CachedFile::Bytes(bytes) => bytes,
            CachedFile::Written(path) => std::fs::read(path).map_err(|e| e.to_string())?,
        };
        save_new(&bytes, &target, &stop)
    });
    let write = Write {
        task: Some(task),
        cancelled,
        left,
    };
    match write.done().await {
        Ok(Ok(path)) => Some(saved(&path)),
        Ok(Err(why)) => not_saved(why),
        Err(e) => {
            log::error!("save attachment {}: {e}", attachment.id);
            not_saved("something went wrong (details in irkless.log)".to_string())
        }
    }
}

fn saved(path: &Path) -> MutationOutcome {
    let shown = shown_path(path, dirs::home_dir().as_deref());
    feedback(Feedback::AttachmentSaved(shown))
}

fn feedback(feedback: Feedback) -> MutationOutcome {
    MutationOutcome {
        feedback: Some(feedback),
        ..MutationOutcome::default()
    }
}

#[cfg(test)]
#[path = "save_attachment_tests.rs"]
mod tests;
