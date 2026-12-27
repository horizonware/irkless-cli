//! Save an attachment to a folder: `D` on an attachment row, any file type.
//!
//! The attach picker asks where, with [`SaveTarget`] set: the path is
//! prefilled with the Downloads folder and the attachment's name, and the
//! list shows folders only. Opening a folder keeps the name, so the path the
//! user sees before `Enter` is always the whole destination. The download and
//! the write are the `SaveAttachment` mutation; [`super::save_file`] writes.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tokio::task::JoinHandle;

use super::browser::{dir_path, display_dir, filter, split_input};
use super::prompt::EnterAction;
use super::save_file::{free_path, is_taken};
use super::{App, PathPromptState};
use crate::app::{AccountMode, PendingMutation};
use crate::core::attachment_save::save_file_name;
use crate::core::attachments::{AttachParent, MAX_ATTACHMENT_BYTES, clean_input, resolve_path};
use crate::core::sanitize::sanitize_line;
use crate::models::Attachment;

/// What the picker is saving, when it isn't choosing an upload.
#[derive(Clone, Debug)]
pub(crate) struct SaveTarget {
    pub attachment: Attachment,
    /// The attachment's name, safe to create.
    name: String,
    /// The name last put in the path. While it stands there untouched it
    /// doesn't filter the folder list.
    offered: String,
    /// The user moved to a folder in the list, so `Enter` opens it. Until
    /// then no row is highlighted and `Enter` saves.
    pub browsing: bool,
}

/// Bytes the app already has, so nothing is downloaded.
#[derive(Clone, Debug)]
pub(crate) enum CachedFile {
    Bytes(Vec<u8>),
    /// Written for the system viewer earlier in this run.
    Written(PathBuf),
}

/// A save, ready for a mutation handler.
#[derive(Clone, Debug)]
pub(crate) struct SaveRequest {
    pub parent: AttachParent,
    pub attachment: Attachment,
    pub target: PathBuf,
    pub cached: Option<CachedFile>,
    /// Where the write is left when the save is cancelled while it runs.
    pub left: LeftWrite,
}

/// The path a file was saved as, or what to tell the user.
pub(crate) type Written = Result<PathBuf, String>;

/// A write that outlived its save. It can't be stopped at any moment, so it
/// may still have saved the file.
#[derive(Clone, Debug, Default)]
pub(crate) struct LeftWrite(Arc<Mutex<Option<JoinHandle<Written>>>>);

impl LeftWrite {
    pub(crate) fn put(&self, write: JoinHandle<Written>) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = Some(write);
        }
    }

    pub(crate) fn take(&self) -> Option<JoinHandle<Written>> {
        self.0.lock().ok()?.take()
    }
}

/// Where saving starts. Tests never look at the real folder.
pub(crate) fn downloads_dir() -> Option<PathBuf> {
    if cfg!(test) {
        None
    } else {
        dirs::download_dir()
    }
}

/// `path` for the status line: under home as `~/…`, made safe to draw.
pub(crate) fn shown_path(path: &Path, home: Option<&Path>) -> String {
    let dir = display_dir(path.parent().unwrap_or(path), home);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    sanitize_line(&format!("{dir}{name}"))
}

/// The attachment's name for messages, made safe to draw.
pub(crate) fn shown_name(attachment: &Attachment) -> String {
    sanitize_line(attachment.filename.as_deref().unwrap_or("attachment"))
}

impl PathPromptState {
    /// While saving: the folders matching `segment`, all of them while it is
    /// only the offered name. `None` while attaching.
    pub(super) fn save_matches(&self, segment: &str) -> Option<Vec<usize>> {
        let save = self.save.as_ref()?;
        let listing = self.listing.as_ref()?;
        let segment = if segment == save.offered { "" } else { segment };
        let mut matches = filter(&listing.entries, segment);
        matches.retain(|&i| listing.entries[i].is_dir);
        Some(matches)
    }

    /// Whether the list shows its selection: always while attaching.
    pub(crate) fn highlights(&self) -> bool {
        self.save
            .as_ref()
            .is_none_or(|save| save.browsing || self.cycle.is_some())
    }

    /// While saving, `dir_part` followed by the attachment's name, numbered
    /// if that is taken there. `None` while attaching.
    pub(super) fn save_input_in(&mut self, dir_part: &str, home: Option<&Path>) -> Option<String> {
        let save = self.save.as_mut()?;
        let free = free_path(&dir_path(dir_part, home).join(&save.name));
        save.offered = free.file_name()?.to_string_lossy().into_owned();
        Some(format!("{dir_part}{}", save.offered))
    }

    /// What `Enter` does while saving. A folder opens; anything else is the
    /// file to write, unless its name is taken.
    pub(super) fn save_action(&self, home: Option<&Path>) -> EnterAction {
        if self.highlights()
            && let Some(entry) = self.selected_entry()
        {
            return EnterAction::Open(entry.name.clone());
        }
        let Ok(path) = resolve_path(&self.input, home) else {
            return EnterAction::Refuse("Enter where to save the file");
        };
        let typed = clean_input(&self.input);
        if path.is_dir() {
            let slash = if typed.ends_with('/') { "" } else { "/" };
            return EnterAction::OpenPath(format!("{typed}{slash}"));
        }
        let Ok(path) = std::path::absolute(&path) else {
            return EnterAction::Refuse("Enter where to save the file");
        };
        if typed.ends_with('/') || !path.parent().is_some_and(Path::is_dir) {
            return EnterAction::Refuse("No such folder");
        }
        if typed.contains(char::is_control) || path.file_name().is_none() {
            return EnterAction::Refuse("That name can't be used");
        }
        if is_taken(&path) {
            let free = free_path(&path);
            let name = free.file_name().unwrap_or_default().to_string_lossy();
            let dir_part = split_input(&self.input).0;
            return EnterAction::Taken(format!("{dir_part}{name}"));
        }
        EnterAction::Save(path)
    }

    /// The name typed is taken: offer a free one instead.
    pub(super) fn offer_instead(&mut self, input: String) {
        if let Some(save) = self.save.as_mut() {
            save.offered = split_input(&input).1;
        }
        self.input = input;
        self.error = Some("That name is taken. Enter saves under this one".to_string());
    }
}

impl App {
    /// `D` on an attachment row: ask where to save it. Returns whether the
    /// cursor was on an attachment.
    pub(crate) fn open_save_prompt(&mut self) -> bool {
        let Some((parent, attachment)) = self.selected_attachment() else {
            return false;
        };
        if let Some(refusal) = self.save_refusal(&attachment) {
            self.undo.feedback = Some(refusal);
            return true;
        }
        let home = dirs::home_dir();
        let home = home.as_deref();
        let start = self.attach.downloads.as_deref().filter(|d| d.is_dir());
        let start = start.or(home).map(|dir| display_dir(dir, home));
        let mut prompt = PathPromptState::new(parent);
        prompt.save = Some(SaveTarget {
            name: save_file_name(attachment.filename.as_deref()),
            attachment,
            offered: String::new(),
            browsing: false,
        });
        prompt.input = prompt
            .save_input_in(&start.unwrap_or_default(), home)
            .unwrap_or_default();
        self.show_path_prompt(prompt, home);
        true
    }

    /// Why `attachment` can't be saved right now.
    fn save_refusal(&self, attachment: &Attachment) -> Option<String> {
        let name = shown_name(attachment);
        if attachment.expired_at.is_some() {
            return Some(format!("{name} has expired: there is no file to save"));
        }
        let size = attachment.size.and_then(|n| u64::try_from(n).ok());
        if size.is_some_and(|n| n > MAX_ATTACHMENT_BYTES) {
            return Some(format!("{name} is too large to save (over 100 MiB)"));
        }
        let offline = self.profile.mode != AccountMode::Online;
        (offline && self.cached_file(attachment).is_none())
            .then(|| "Saving this attachment needs a connection".to_string())
    }

    /// `Enter` with a destination: start the save.
    pub(super) fn queue_save(&mut self, target: PathBuf) {
        let Some(prompt) = self.close_path_prompt() else {
            return;
        };
        if let Some(save) = prompt.save {
            self.enqueue_mutation(PendingMutation::SaveAttachment(
                prompt.parent,
                save.attachment,
                target,
            ));
        }
    }

    /// The file from this run's cache: the image preview's bytes, else the
    /// copy given to the system viewer. That copy could have been edited
    /// there, so it counts only while its size is still the server's.
    pub(crate) fn cached_file(&self, attachment: &Attachment) -> Option<CachedFile> {
        if let Some(bytes) = self.cached_attachment_bytes(attachment) {
            return Some(CachedFile::Bytes(bytes));
        }
        let path = self.attach.files.existing(&attachment.id)?;
        let on_disk = std::fs::metadata(path).ok()?.len();
        let size = attachment.size.and_then(|n| u64::try_from(n).ok())?;
        (on_disk == size).then(|| CachedFile::Written(path.to_path_buf()))
    }
}

#[cfg(test)]
#[path = "save_tests.rs"]
mod tests;
