//! Attach and delete files from the info pane (`add-cli-attachments`).
//!
//! The pane lists the attachments of the selected task, or of the project the
//! sidebar had focus on when `Enter` opened its info (`AttachUi::project_focus`).
//! `Enter` on the *Attach file…* row opens the file picker ([`prompt`]: an
//! editable path over a filtered folder list, [`browser`]);
//! `D` on an attachment row saves it to a folder ([`save`]).
//! `Bksp` on an attachment row asks for confirmation. Both changes are online-only,
//! never queued and never undoable; the network call and the cache write are
//! the `UploadAttachment` / `DeleteAttachment` mutations.

pub(crate) mod browser;
pub(crate) mod path;
mod prompt;
pub(crate) mod save;
pub(crate) mod save_file;
pub(crate) mod temp;
pub(crate) mod viewer;

use std::path::Path;

use super::{
    AccountMode, App, ConfirmDeleteState, DeleteTarget, DisplayItem, InfoItem, InputMode,
    SidebarItem,
};
use crate::core::attachments::AttachParent;
use crate::models::Attachment;
use browser::DirListing;

/// State of the attach picker (`InputMode::AttachPrompt`). The input text
/// is the single source of truth; the list is derived from it. The same
/// picker asks where to save an attachment when `save` is set.
#[derive(Clone, Debug)]
pub(crate) struct PathPromptState {
    pub parent: AttachParent,
    pub input: String,
    /// Inline refusal (missing file, over the cap, nothing typed).
    pub error: Option<String>,
    /// The folder the input names, read once per folder change.
    pub listing: Option<DirListing>,
    /// Index into the filtered list ([`PathPromptState::matches`]).
    pub selected: usize,
    /// While `Tab` cycles the matches: the segment they were filtered by.
    pub cycle: Option<String>,
    /// Still the prefilled start folder: a typed `/`, `~` or quote (a typed
    /// or dropped path) replaces it instead of appending.
    pub pristine: bool,
    /// Saving this attachment instead of choosing a file to upload.
    pub save: Option<save::SaveTarget>,
}

impl PathPromptState {
    fn new(parent: AttachParent) -> Self {
        Self {
            parent,
            input: String::new(),
            error: None,
            listing: None,
            selected: 0,
            cycle: None,
            pristine: true,
            save: None,
        }
    }
}

/// Everything the attachment feature keeps on `App`.
#[derive(Default)]
pub(crate) struct AttachUi {
    /// Lines to print in the shell once the app has closed: what became of
    /// uploads the user didn't wait for.
    pub(crate) exit_notes: Vec<String>,
    /// The sidebar project whose info pane the user moved into. `None` while
    /// the info pane shows the selected task.
    pub project_focus: Option<String>,
    pub prompt: Option<PathPromptState>,
    /// The folder the last upload came from, as typed (`~/…`); the picker
    /// opens there. Persisted per profile in `workspace.json`.
    pub last_dir: Option<String>,
    /// The user's Downloads folder, where saving an attachment starts.
    pub downloads: Option<std::path::PathBuf>,
    /// The text viewer overlay (`InputMode::AttachmentViewer`).
    pub viewer: Option<viewer::ViewerState>,
    /// Files written for the system viewer; removed when the app exits.
    pub files: temp::ViewerFiles,
    /// The attachment whose "Opening…" was drawn; its download runs next.
    pub announced: Option<String>,
}

pub(crate) fn preview_cache_key(attachment_id: &str) -> String {
    format!("attachment_{attachment_id}")
}

impl App {
    /// The project the info pane is showing while it has focus.
    pub(crate) fn project_info_focus(&self) -> Option<&str> {
        if self.selected_column == 2 {
            self.attach.project_focus.as_deref()
        } else {
            None
        }
    }

    /// Who the info pane's attachments belong to right now.
    pub(crate) fn info_parent(&self) -> Option<AttachParent> {
        if let Some(id) = self.project_info_focus() {
            return Some(AttachParent::Project(id.to_string()));
        }
        let i = self.task_list.state.selected()?;
        match self.get_grouped_tasks().get(i) {
            Some(DisplayItem::Task(task)) => Some(AttachParent::Task(task.id.clone())),
            _ => None,
        }
    }

    pub(crate) fn attachments_of(&self, parent: &AttachParent) -> Vec<Attachment> {
        match parent {
            AttachParent::Task(id) => self
                .data
                .tasks
                .iter()
                .find(|t| t.id == *id)
                .map(|t| t.attachments.clone()),
            AttachParent::Project(id) => self
                .data
                .projects
                .iter()
                .find(|p| p.id == *id)
                .map(|p| p.attachments.clone()),
        }
        .unwrap_or_default()
    }

    fn attachments_mut(&mut self, parent: &AttachParent) -> Option<&mut Vec<Attachment>> {
        match parent {
            AttachParent::Task(id) => self
                .data
                .tasks
                .iter_mut()
                .find(|t| t.id == *id)
                .map(|t| &mut t.attachments),
            AttachParent::Project(id) => self
                .data
                .projects
                .iter_mut()
                .find(|p| p.id == *id)
                .map(|p| &mut p.attachments),
        }
    }

    /// Add a server-confirmed attachment to the cached parent.
    pub(crate) fn cache_attachment_added(&mut self, parent: &AttachParent, att: Attachment) {
        if let Some(list) = self.attachments_mut(parent)
            && !list.iter().any(|a| a.id == att.id)
        {
            list.push(att);
        }
        self.update_info_items();
    }

    /// Drop a deleted attachment from the cached parent and the preview cache.
    pub(crate) fn cache_attachment_removed(&mut self, parent: &AttachParent, attachment_id: &str) {
        if let Some(list) = self.attachments_mut(parent) {
            list.retain(|a| a.id != attachment_id);
        }
        self.image_preview
            .cache
            .remove(&preview_cache_key(attachment_id));
        self.clear_image_preview();
        self.update_info_items();
    }

    /// `Enter` on a sidebar project: move into its info pane, which stays on
    /// that project (preview / attach / delete).
    pub(crate) fn enter_project_info(&mut self, project_id: &str) {
        if !self.data.projects.iter().any(|p| p.id == project_id) {
            return;
        }
        self.attach.project_focus = Some(project_id.to_string());
        self.selected_column = 2;
        self.info.state.select(None);
        self.update_info_items();
        self.enqueue_mutation(super::PendingMutation::ImagePreview);
    }

    /// `Enter` on *Attach file…*: open the picker in the last folder used
    /// (else home), unless the session is not online.
    pub(crate) fn open_attach_prompt(&mut self) {
        let Some(parent) = self.info_parent() else {
            return;
        };
        if self.profile.mode != AccountMode::Online {
            self.undo.feedback =
                Some("Attachments need a connection — nothing was queued".to_string());
            return;
        }
        let home = dirs::home_dir();
        let mut prompt = PathPromptState::new(parent);
        prompt.input = self
            .attach
            .last_dir
            .clone()
            .filter(|d| browser::dir_path(d, home.as_deref()).is_dir())
            .or_else(|| home.as_ref().map(|_| "~/".to_string()))
            .unwrap_or_default();
        self.show_path_prompt(prompt, home.as_deref());
    }

    /// Put the picker on screen, reading the folder its path names.
    fn show_path_prompt(&mut self, mut prompt: PathPromptState, home: Option<&Path>) {
        prompt.refresh(home);
        self.attach.prompt = Some(prompt);
        self.input_mode = InputMode::AttachPrompt;
        // A click that opened the picker must not pair with one on its list.
        self.click = Default::default();
        self.rects.attach_list = Default::default();
    }

    /// Left click on the info pane's attachment block: an attachment row
    /// selects it (its preview follows), *Attach file…* opens the picker,
    /// as `Enter` does. Returns whether the click hit a row.
    pub(crate) fn info_attachment_click(&mut self, col: u16, row: u16) -> bool {
        // Line 0 is the "Attachments" header.
        let Some(target) = self
            .rects
            .info_attachments
            .line_at(col, row)
            .and_then(|line| line.checked_sub(1))
        else {
            return false;
        };
        match self.rects.info_attachments_project.clone() {
            Some(id) if self.project_info_focus() != Some(id.as_str()) => {
                self.enter_project_info(&id);
            }
            Some(_) => {}
            None => {
                self.attach.project_focus = None;
                self.selected_column = 2;
            }
        }
        if self.info.items.is_empty() {
            self.update_info_items();
        }
        // The block's rows are the info items after the (task-only) notes.
        let Some((pos, item)) = self
            .info
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| !matches!(item, InfoItem::Notes))
            .nth(target)
            .map(|(pos, item)| (pos, item.clone()))
        else {
            return false;
        };
        self.selected_column = 2;
        self.info.state.select(Some(pos));
        if item == InfoItem::AttachFile {
            self.open_attach_prompt();
        } else {
            self.enqueue_mutation(super::PendingMutation::ImagePreview);
        }
        true
    }

    /// The attachment under the info pane's cursor, and its parent.
    fn selected_attachment(&self) -> Option<(AttachParent, Attachment)> {
        if self.selected_column != 2 {
            return None;
        }
        let row = self.info.state.selected()?;
        let Some(InfoItem::Attachment(idx)) = self.info.items.get(row) else {
            return None;
        };
        let parent = self.info_parent()?;
        let attachment = self.attachments_of(&parent).get(*idx).cloned()?;
        Some((parent, attachment))
    }

    /// Take the picker off the screen.
    fn close_path_prompt(&mut self) -> Option<PathPromptState> {
        self.input_mode = InputMode::Normal;
        self.attach.prompt.take()
    }

    /// `Bksp` on an attachment row: confirm before the hard delete. Returns
    /// whether the key was claimed.
    pub(crate) fn request_attachment_delete(&mut self) -> bool {
        let Some((parent, att)) = self.selected_attachment() else {
            return false;
        };
        if self.profile.mode != AccountMode::Online {
            self.undo.feedback =
                Some("Attachments need a connection — nothing was queued".to_string());
            return true;
        }
        self.modals.confirm_delete = Some(ConfirmDeleteState {
            target: DeleteTarget::Attachment {
                parent,
                id: att.id,
                name: att.filename.unwrap_or_else(|| "attachment".to_string()),
            },
            selected: 0,
        });
        self.input_mode = InputMode::ConfirmDelete;
        true
    }

    /// The sidebar project under the cursor, if any.
    pub(crate) fn sidebar_project_id(&self) -> Option<String> {
        match self.sidebar.items.get(self.sidebar.index) {
            Some(SidebarItem::Project(id) | SidebarItem::ReviewProject(id)) => Some(id.clone()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod mouse_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod viewer_tests;
