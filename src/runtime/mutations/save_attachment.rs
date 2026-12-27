//! `SaveAttachment`: download an attachment, or take it from the cache, and
//! write it where the user chose. Nothing on the server or in the store
//! changes, so there is no undo entry.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::MutationHandler;
use super::foreground::{Foreground, Transfer, wait_or_cancel};
use crate::api::{AttachmentMissing, Client, DownloadLimit};
use crate::app::App;
use crate::app::attachments::save::{CachedFile, SaveRequest, shown_name, shown_path};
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

/// Stops a write that is still running when its save is cancelled.
struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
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
    let request = SaveRequest {
        cached: app.cached_file(&attachment),
        parent,
        attachment,
        target,
    };
    let ctx = app.mutation_context();
    let call = handler.handle_save_attachment(&ctx, request);
    let outcome = wait_or_cancel(app, ui, transfer, call).await;
    app.apply_outcome(
        outcome.unwrap_or_else(|| MutationOutcome::notice(format!("Cancelled; not saved: {name}"))),
    );
    if app.loop_flags.should_quit {
        // The status line of an app that is closing is never read.
        app.attach.exit_notes.extend(app.undo.feedback.clone());
    }
}

/// The save itself. `None`: the server has no such file (404).
pub(super) async fn save(client: Option<&Client>, request: SaveRequest) -> Option<MutationOutcome> {
    let SaveRequest {
        attachment,
        target,
        cached,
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
    let _stop = CancelOnDrop(Arc::clone(&cancelled));
    let write = tokio::task::spawn_blocking(move || {
        let bytes = match cached {
            CachedFile::Bytes(bytes) => bytes,
            CachedFile::Written(path) => std::fs::read(path).map_err(|e| e.to_string())?,
        };
        save_new(&bytes, &target, &cancelled)
    });
    match write.await {
        Ok(Ok(path)) => Some(feedback(Feedback::AttachmentSaved(shown_path(
            &path,
            dirs::home_dir().as_deref(),
        )))),
        Ok(Err(why)) => not_saved(why),
        Err(e) => {
            log::error!("save attachment {}: {e}", attachment.id);
            not_saved("something went wrong (details in irkless.log)".to_string())
        }
    }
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
