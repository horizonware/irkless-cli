//! The preview of the image attachment under the info pane's cursor, in
//! terminals that show images.
//!
//! [`App::poll_image_preview`] runs on every turn of the event loop and works
//! out from the cursor and the pane what should be shown, so nothing has to
//! announce a change: a moved cursor, a scroll or a resize gives a new
//! [`Target`], which starts over. The renderer says where there is room
//! ([`App::find_image_space`]) and whether anything was drawn over the image
//! ([`App::settle_image`]); `runtime::screen` sends it to the terminal. In a
//! terminal without images nothing here downloads, decodes or draws.

use std::sync::Arc;
use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use super::image_decode::{Fit, Fitted, MAX_PREVIEW_IMAGE_BYTES, NOT_LOADED, TOO_LARGE};
use super::preview_download::{Failure, PreviewDownload};
use crate::api::Client;
use crate::app::App;
use crate::app::attachments::preview_cache_key;
use crate::core::attachments::{AttachParent, MissingFile};
use crate::models::Attachment;

/// How long the cursor rests on an attachment before anything is fetched.
const REST: Duration = Duration::from_millis(250);

/// The least room worth showing an image in.
const MIN_COLUMNS: u16 = 8;
const MIN_ROWS: u16 = 3;

/// Stands in the image's cells while a frame is drawn. A cell that has lost it
/// at the end was drawn over. A noncharacter, so no text contains it.
const MARK: &str = "\u{10FFFF}";

/// What to show, and the room for it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    id: String,
    fit: Fit,
}

#[derive(Default)]
enum Stage {
    #[default]
    Idle,
    /// The cursor just got here.
    Resting(Instant),
    Loading(PreviewDownload),
    Decoding,
    Ready(Arc<Fitted>),
    /// Why there is no image, if the user should know.
    Failed(Option<&'static str>),
}

/// Where the preview is up to.
#[derive(Default)]
pub(crate) struct PreviewProgress {
    target: Option<Target>,
    stage: Stage,
    /// The free part of the info pane, in the frame being drawn.
    space: Option<Rect>,
    /// The image's cells in the last frame, if nothing covers them.
    cells: Option<Rect>,
}

/// Whether the preview decodes this type. Going by the name when the server
/// gave no type.
fn is_previewable_image_attachment(attachment: &Attachment) -> bool {
    if let Some(mime_type) = &attachment.mime_type {
        return mime_type.starts_with("image/");
    }

    let Some(filename) = &attachment.filename else {
        return false;
    };
    let ext = std::path::Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    ["jpg", "jpeg", "png", "gif", "bmp", "webp"].contains(&ext.as_str())
}

impl App {
    /// Move the preview on; never waits. `cell` gives a cell's size in pixels.
    /// Returns an attachment whose file the server doesn't have, for the caller
    /// to reconcile.
    pub(crate) fn poll_image_preview(
        &mut self,
        now: Instant,
        client: Option<&Arc<Client>>,
        cell: impl FnOnce() -> (u16, u16),
    ) -> Option<MissingFile> {
        let protocol = self.image_preview.protocol?;
        let selected = self.selected_attachment().filter(|(_, attachment)| {
            attachment.expired_at.is_none() && is_previewable_image_attachment(attachment)
        });
        let target = selected.as_ref().and_then(|(_, attachment)| {
            Some(Target {
                id: attachment.id.clone(),
                fit: Fit::new(self.image_preview.progress.space?, cell(), protocol),
            })
        });
        let decoded = self.image_preview.decoder.poll(now);
        if target != self.image_preview.progress.target {
            self.image_preview.decoder.cancel();
            let progress = &mut self.image_preview.progress;
            // Dropping a running download cancels it.
            progress.stage = target.as_ref().map_or(Stage::Idle, |_| Stage::Resting(now));
            progress.target = target;
            return None;
        }
        let (target, (parent, attachment)) = (target?, selected?);
        let next = match &mut self.image_preview.progress.stage {
            Stage::Resting(since) if now.saturating_duration_since(*since) >= REST => {
                self.load_image(&target, &parent, &attachment, client)
            }
            Stage::Loading(download) => match download.poll()? {
                // Looked at now, not at the next interval.
                Ok(_) if !self.sync.look_at_owner() => Stage::Failed(None),
                Ok(bytes) => {
                    let key = preview_cache_key(&target.id);
                    self.image_preview.cache.insert(key, bytes.clone());
                    self.decode_image(&target, bytes)
                }
                Err(Failure::Missing(listed)) => {
                    self.image_preview.progress.stage = Stage::Failed(None);
                    return Some(MissingFile {
                        parent,
                        attachment,
                        listed,
                    });
                }
                Err(Failure::TooLarge) => Stage::Failed(Some(TOO_LARGE)),
                Err(Failure::Other) => Stage::Failed(Some(NOT_LOADED)),
            },
            Stage::Decoding => match decoded? {
                Ok(fitted) => Stage::Ready(Arc::new(fitted)),
                Err(why) => Stage::Failed(Some(why)),
            },
            _ => return None,
        };
        self.image_preview.progress.stage = next;
        None
    }

    fn load_image(
        &mut self,
        target: &Target,
        parent: &AttachParent,
        attachment: &Attachment,
        client: Option<&Arc<Client>>,
    ) -> Stage {
        if let Some(bytes) = self.cached_attachment_bytes(attachment) {
            return self.decode_image(target, bytes);
        }
        let size = attachment.size.and_then(|n| usize::try_from(n).ok());
        if size.is_some_and(|n| n > MAX_PREVIEW_IMAGE_BYTES) {
            return Stage::Failed(Some(TOO_LARGE));
        }
        // Without a server, or a sign-in to use there, there is nothing to say:
        // the row looks as always.
        let client = client.filter(|_| !self.sync.is_stopped());
        client.map_or(Stage::Failed(None), |client| {
            Stage::Loading(PreviewDownload::start(
                Arc::clone(client),
                parent.clone(),
                target.id.clone(),
            ))
        })
    }

    fn decode_image(&mut self, target: &Target, bytes: Vec<u8>) -> Stage {
        let key = format!("{} {:?}", target.id, target.fit);
        self.image_preview.decoder.start(&key, bytes, target.fit);
        Stage::Decoding
    }

    /// Leaving the app: stop what is running.
    pub(crate) fn stop_image_preview(&mut self) {
        self.image_preview.decoder.cancel();
        self.image_preview.progress = PreviewProgress::default();
    }

    /// The image to show after the frame just drawn, and its cells.
    pub(crate) fn image_on_screen(&self) -> Option<(&Arc<Fitted>, Rect)> {
        match &self.image_preview.progress.stage {
            Stage::Ready(fitted) => Some((fitted, self.image_preview.progress.cells?)),
            _ => None,
        }
    }

    /// Once the info pane is drawn in `pane` and nothing is over it yet: find
    /// the room under its last line, and mark the image's cells there.
    pub(crate) fn find_image_space(&mut self, f: &mut Frame, pane: Rect) {
        let selected = self.selected_attachment().map(|(_, a)| a.id.clone());
        let progress = &mut self.image_preview.progress;
        progress.space = None;
        progress.cells = None;
        if self.image_preview.protocol.is_none() || self.selected_column != 2 {
            return;
        }
        let buf = f.buffer_mut();
        let Some(space) = free_space(buf, pane) else {
            return;
        };
        progress.space = Some(space);
        // The cursor may have moved since the last poll.
        if progress.target.as_ref().map(|t| &t.id) != selected.as_ref() {
            return;
        }
        match &progress.stage {
            Stage::Ready(fitted) => {
                let (columns, rows) = fitted.cells;
                // After a resize or a scroll a new one is on its way.
                if progress
                    .target
                    .as_ref()
                    .is_some_and(|t| t.fit.is_for(space))
                {
                    let cells = Rect::new(space.x, space.y, columns, rows);
                    for position in cells.positions() {
                        buf[position].set_symbol(MARK);
                    }
                    progress.cells = Some(cells);
                }
            }
            Stage::Failed(Some(why)) => {
                let dim = Style::default().fg(self.current_theme.text_tertiary);
                buf.set_stringn(space.x, space.y, why, space.width.into(), dim);
            }
            _ => {}
        }
    }

    /// Once the whole frame is drawn: the image shows only if none of its
    /// cells was drawn over. The marks go either way.
    pub(crate) fn settle_image(&mut self, buf: &mut Buffer) {
        let Some(cells) = self.image_preview.progress.cells else {
            return;
        };
        let mut covered = false;
        for position in cells.positions() {
            if buf[position].symbol() == MARK {
                buf[position].set_symbol(" ");
            } else {
                covered = true;
            }
        }
        if covered {
            self.image_preview.progress.cells = None;
        }
    }
}

/// The empty rows at the end of `pane`, less one to set the image off from the
/// text. `None` when too small for an image.
fn free_space(buf: &Buffer, pane: Rect) -> Option<Rect> {
    let empty = |y: &u16| (pane.left()..pane.right()).all(|x| buf[(x, *y)].symbol() == " ");
    let rows = (pane.top()..pane.bottom()).rev().take_while(empty).count();
    let rows = u16::try_from(rows).ok()?.checked_sub(1)?;
    (rows >= MIN_ROWS && pane.width >= MIN_COLUMNS).then(|| Rect {
        y: pane.bottom() - rows,
        height: rows,
        ..pane
    })
}

#[cfg(test)]
#[path = "image_preview_tests.rs"]
mod tests;
