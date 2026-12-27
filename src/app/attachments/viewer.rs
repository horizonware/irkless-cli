//! Open an attachment (`att-viewers`): `Enter` on an info-pane attachment
//! row. Text types are read in a scrolling overlay
//! (`InputMode::AttachmentViewer`, drawn by `rendering/overlays/
//! attachment_viewer.rs`); allowlisted documents and media go to the system
//! viewer through a private temp file ([`super::temp`]); anything else is
//! refused (`core::attachment_open`). The download is the read-only
//! `OpenAttachment` mutation, since only the dispatcher holds the client.

use std::path::Path;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::UnicodeWidthChar;

use super::{App, InfoItem, InputMode, preview_cache_key};
use crate::api::DownloadLimit;
use crate::app::AccountMode;
use crate::core::attachment_open::{
    OpenKind, SYSTEM_CAP_BYTES, TEXT_CAP_BYTES, TextDoc, classify, extension, prepare_text,
};
use crate::core::sanitize::sanitize_line;
use crate::models::Attachment;

/// The text viewer overlay: sanitised lines, wrapped to the last drawn
/// width, and the first visible row.
pub(crate) struct ViewerState {
    /// The file name, made safe to draw.
    pub title: String,
    pub truncated: bool,
    lines: Vec<String>,
    /// `lines` wrapped to `width`; empty until the first [`Self::layout`].
    rows: Vec<String>,
    width: u16,
    /// Rows the last draw showed (a page).
    page: usize,
    top: usize,
}

impl ViewerState {
    pub(crate) fn new(title: &str, doc: TextDoc) -> Self {
        Self {
            title: sanitize_line(title),
            truncated: doc.truncated,
            lines: doc.lines,
            rows: Vec::new(),
            width: 0,
            page: 1,
            top: 0,
        }
    }

    /// Fit to a `width` × `height` text area: re-wrap when the width
    /// changed, and keep the top row in range.
    pub(crate) fn layout(&mut self, width: u16, height: u16) {
        if width != self.width && width > 0 {
            self.rows = wrap_lines(&self.lines, usize::from(width));
            self.width = width;
        }
        self.page = usize::from(height).max(1);
        self.top = self.top.min(self.max_top());
    }

    /// Rows in display order: wrapped once laid out, else the raw lines.
    fn rows(&self) -> &[String] {
        if self.width == 0 {
            &self.lines
        } else {
            &self.rows
        }
    }

    /// The rows the current page shows.
    pub(crate) fn visible(&self) -> &[String] {
        let rows = self.rows();
        let end = (self.top + self.page).min(rows.len());
        &rows[self.top.min(end)..end]
    }

    pub(crate) const fn top(&self) -> usize {
        self.top
    }

    pub(crate) fn row_count(&self) -> usize {
        self.rows().len()
    }

    fn max_top(&self) -> usize {
        self.row_count().saturating_sub(self.page)
    }

    pub(crate) fn scroll_by(&mut self, delta: isize) {
        self.top = self.top.saturating_add_signed(delta).min(self.max_top());
    }

    fn page_delta(&self) -> isize {
        isize::try_from(self.page.saturating_sub(1).max(1)).unwrap_or(isize::MAX)
    }
}

/// Wrap each line to `width` display columns, breaking between characters;
/// an empty line stays one empty row.
fn wrap_lines(lines: &[String], width: usize) -> Vec<String> {
    let mut rows = Vec::with_capacity(lines.len());
    for line in lines {
        let mut row = String::new();
        let mut used = 0;
        for c in line.chars() {
            let w = c.width().unwrap_or(0);
            if used + w > width && !row.is_empty() {
                rows.push(std::mem::take(&mut row));
                used = 0;
            }
            row.push(c);
            used += w;
        }
        rows.push(row);
    }
    rows
}

/// The attachment's name for messages, made safe to draw.
fn display_name(att: &Attachment) -> String {
    sanitize_line(att.filename.as_deref().unwrap_or("attachment"))
}

impl App {
    /// `Enter` on an attachment row: refuse what can't be opened, else queue
    /// the download. Returns whether the cursor was on an attachment.
    pub(crate) fn open_selected_attachment(&mut self) -> bool {
        if self.selected_column != 2 {
            return false;
        }
        let Some(InfoItem::Attachment(idx)) = self
            .info
            .state
            .selected()
            .and_then(|i| self.info.items.get(i))
            .cloned()
        else {
            return false;
        };
        let Some(parent) = self.info_parent() else {
            return false;
        };
        let Some(att) = self.attachments_of(&parent).get(idx).cloned() else {
            return false;
        };
        let name = display_name(&att);
        if att.expired_at.is_some() {
            self.undo.feedback = Some(format!("{name} has expired: there is no file to open"));
            return true;
        }
        if classify(att.filename.as_deref(), att.mime_type.as_deref()) == OpenKind::Blocked {
            let ext = att.filename.as_deref().and_then(extension);
            self.undo.feedback = Some(ext.map_or_else(
                || format!("Can't open this type: {name} has no file extension"),
                |ext| format!("Can't open this type (.{ext})"),
            ));
            return true;
        }
        let too_big = att
            .size
            .and_then(|n| usize::try_from(n).ok())
            .is_some_and(|n| n > SYSTEM_CAP_BYTES);
        if too_big
            && matches!(
                classify(att.filename.as_deref(), att.mime_type.as_deref()),
                OpenKind::System(_)
            )
        {
            self.undo.feedback = Some(format!(
                "{name} is too large to open (over {} MiB)",
                SYSTEM_CAP_BYTES / (1024 * 1024)
            ));
            return true;
        }
        let have_bytes = self.attach.files.existing(&att.id).is_some()
            || self
                .image_preview
                .cache
                .contains_key(&preview_cache_key(&att.id));
        if self.profile.mode != AccountMode::Online && !have_bytes {
            self.undo.feedback = Some("Opening attachments needs a connection".to_string());
            return true;
        }
        self.undo.feedback = Some(format!("Opening {name}…"));
        self.enqueue_mutation(crate::app::PendingMutation::OpenAttachment(parent, att));
        true
    }

    /// Before a download, which holds the event loop: say "Opening…" and
    /// return true the first time, so the caller requeues the open and the
    /// screen is drawn with the message before the wait starts. False once
    /// announced (the download goes ahead).
    pub(crate) fn announce_download(&mut self, att: &Attachment) -> bool {
        if self.attach.announced.as_deref() == Some(att.id.as_str()) {
            self.attach.announced = None;
            return false;
        }
        self.attach.announced = Some(att.id.clone());
        self.undo.feedback = Some(format!("Opening {}…", display_name(att)));
        true
    }

    /// Bytes to open `att` from without downloading: the image preview
    /// cache. `None` means fetch.
    pub(crate) fn cached_attachment_bytes(&self, att: &Attachment) -> Option<Vec<u8>> {
        self.image_preview
            .cache
            .get(&preview_cache_key(&att.id))
            .cloned()
    }

    /// Open a downloaded attachment: the text viewer for a text type, else
    /// the system viewer. `bytes` is `None` when the file was already written
    /// this run (reopened without a download).
    pub(crate) fn show_fetched_attachment(&mut self, att: &Attachment, bytes: Option<&[u8]>) {
        let name = display_name(att);
        match classify(att.filename.as_deref(), att.mime_type.as_deref()) {
            OpenKind::Blocked => {
                self.undo.feedback = Some("Can't open this type".to_string());
            }
            OpenKind::Text => {
                let Some(bytes) = bytes else {
                    return;
                };
                match prepare_text(bytes) {
                    // Another modal opened while it downloaded: don't take
                    // its keys away.
                    Ok(_) if !matches!(self.input_mode, InputMode::Normal) => {
                        self.undo.feedback = Some(format!(
                            "{name} is ready: press Enter on it again to read it"
                        ));
                    }
                    Ok(doc) => {
                        self.attach.viewer = Some(ViewerState::new(&name, doc));
                        self.input_mode = InputMode::AttachmentViewer;
                        self.undo.feedback = None;
                    }
                    Err(_) => {
                        self.undo.feedback =
                            Some(format!("Can't show {name}: it isn't UTF-8 text"));
                    }
                }
            }
            OpenKind::System(ext) => self.open_in_system_viewer(att, &name, ext, bytes),
        }
    }

    fn open_in_system_viewer(
        &mut self,
        att: &Attachment,
        name: &str,
        ext: &str,
        bytes: Option<&[u8]>,
    ) {
        let existing = self.attach.files.existing(&att.id).map(Path::to_path_buf);
        let path = match (existing, bytes) {
            (Some(path), _) => Ok(path),
            (None, Some(bytes)) => {
                self.attach
                    .files
                    .write(&att.id, att.filename.as_deref().unwrap_or(""), ext, bytes)
            }
            (None, None) => return,
        };
        let opened = path
            .map_err(|e| format!("{e:#}"))
            .and_then(|path| self.attach.files.open(&path).map_err(|e| e.to_string()));
        self.undo.feedback = Some(match opened {
            Ok(()) => format!("Opened {name} in the system viewer"),
            Err(e) => {
                log::warn!("open attachment {} in the system viewer: {e}", att.id);
                format!("Couldn't open {name}: {e}")
            }
        });
    }

    pub(crate) fn close_attachment_viewer(&mut self) {
        self.attach.viewer = None;
        self.input_mode = InputMode::Normal;
    }

    /// Keys of the text viewer: scrolling and closing; everything else is
    /// ignored (the viewer is read-only).
    pub(crate) fn handle_attachment_viewer_key(&mut self, key: KeyEvent) {
        let Some(viewer) = self.attach.viewer.as_mut() else {
            self.close_attachment_viewer();
            return;
        };
        let page = viewer.page_delta();
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.close_attachment_viewer(),
            KeyCode::Char('j') | KeyCode::Down => viewer.scroll_by(1),
            KeyCode::Char('k') | KeyCode::Up => viewer.scroll_by(-1),
            KeyCode::Char('d') if ctrl => viewer.scroll_by(page / 2),
            KeyCode::Char('u') if ctrl => viewer.scroll_by(-(page / 2)),
            KeyCode::PageDown | KeyCode::Char(' ') => viewer.scroll_by(page),
            KeyCode::PageUp => viewer.scroll_by(-page),
            KeyCode::Char('g') | KeyCode::Home => viewer.scroll_by(isize::MIN),
            KeyCode::Char('G') | KeyCode::End => viewer.scroll_by(isize::MAX),
            _ => {}
        }
    }

    /// Mouse wheel over the viewer.
    pub(crate) fn scroll_attachment_viewer(&mut self, delta: isize) {
        if let Some(viewer) = self.attach.viewer.as_mut() {
            viewer.scroll_by(delta);
        }
    }
}

/// How much of `att` to download: the text viewer's cap (and a little more,
/// to tell a cut file), or the system viewer's refusal limit.
pub(crate) fn download_limit(att: &Attachment) -> DownloadLimit {
    match classify(att.filename.as_deref(), att.mime_type.as_deref()) {
        OpenKind::Text => DownloadLimit::Truncate(TEXT_CAP_BYTES + 4),
        OpenKind::System(_) | OpenKind::Blocked => DownloadLimit::Refuse(SYSTEM_CAP_BYTES),
    }
}

/// The longest a download may wait for the server, or between two chunks.
pub(crate) const DOWNLOAD_STALL: std::time::Duration = std::time::Duration::from_secs(30);

/// The note under a cut file.
pub(crate) fn truncated_note() -> String {
    format!(
        "— truncated: only the first {} MiB is shown —",
        TEXT_CAP_BYTES / (1024 * 1024)
    )
}
