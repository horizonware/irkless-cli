//! The mutation queue: what the UI has asked for, and has not yet been
//! persisted.
//!
//! Every side-effectful action in the app is enqueued here rather than applied
//! directly, so a single dispatcher can order them, retry them, and defer any
//! that depend on an entity still being synced. `App` owns one
//! [`PendingMutations`]; `runtime::mutations` drains it.

use std::collections::VecDeque;
use std::path::PathBuf;

use crate::app::{CollectionSaveData, MoveTarget, QuickAddState, ReorderDrop, TaskFormState};
use crate::core::attachments::AttachParent;
use crate::core::commands::{
    AreaEditPatch, BulkAction, DeleteAreaMode, DeleteProjectMode, FormEdit, GtdFlag,
    LocationTarget, ParentCompletion, ProjectCompletion, ProjectEditPatch, TagEditPatch,
    TrashEntity,
};
use crate::models::Tag;

#[derive(Clone, Debug)]
pub(crate) enum PendingCreateEntity {
    Area {
        id: String,
        name: String,
        order: String,
    },
    Project {
        id: String,
        name: String,
        order: String,
        area_id: Option<String>,
    },
    Header {
        id: String,
        title: String,
        order: String,
        project_id: Option<String>,
        area_id: Option<String>,
    },
}

/// A plan write (`cli-plans`): whole plans computed by `core::plans`, one
/// undo entry (unless `record_undo` is off), never a task write. `feedback`
/// is the status line on success.
#[derive(Clone, Debug)]
pub(crate) struct PlanWrite {
    pub label: String,
    pub changes: crate::core::commands::ChangeSet,
    pub feedback: Option<String>,
    /// `false`: lands with no undo entry (the `g p` swap, like web's).
    pub record_undo: bool,
    /// A Today-slot selection. The store handler re-derives `changes` from
    /// its own plans, so only `isActive` moves.
    pub select: Option<SlotSelect>,
}

/// What a Today-slot write puts in the slot: a plan, or Today (`None`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SlotSelect {
    pub plan_id: Option<String>,
}

#[derive(Clone)]
pub(crate) enum PendingMutation {
    CreateTask(TaskFormState),
    EditTask(TaskFormState),
    QuickAdd(QuickAddState),
    ReorderDrop(ReorderDrop),
    ToggleCompletion(String),
    /// Complete a parent with the outcome chosen for its open subtasks.
    CompleteParent(String, ParentCompletion),
    /// Move a task into another status group: status / defer date only.
    MoveToStatusGroup(String, crate::core::status_groups::GroupMove),
    ToggleFlag(String),
    DeleteArea(String, DeleteAreaMode),
    UpdateNotes(String, String),
    /// An image preview 404'd: drop or keep the row, by what the server said.
    ReconcileMissingAttachment(crate::core::attachments::MissingFile),
    /// Download an attachment and open it (`att-viewers`): the text viewer
    /// or the system viewer. A read: never queued offline, never undoable.
    OpenAttachment(AttachParent, crate::models::Attachment),
    /// Download an attachment and save it at this path. Reads the server and
    /// writes only that file: allowed on a lapsed account, never undoable.
    SaveAttachment(AttachParent, crate::models::Attachment, PathBuf),
    /// Upload a file to a task / project (`add-cli-attachments`): online-only,
    /// outside the `ChangeSet` / undo path.
    UploadAttachment(AttachParent, PathBuf),
    /// Hard-delete an attachment on the server and drop it from the cache.
    DeleteAttachment(AttachParent, String),
    /// Set or replace a repeat rule (`add-cli-repeat-rules`): online-only,
    /// outside the `ChangeSet` / undo path.
    SetRecurrence(Box<crate::app::RecurrenceWrite>),
    /// Stop a series, keeping its instances: `(template id, focused task id)`.
    StopRecurrence(String, String),
    /// Fetch the template of an instance that isn't cached, then open the
    /// editor on its rule.
    FetchTemplateOf(String),
    MoveTask(String, MoveTarget),
    MarkReviewed(String),
    /// Save the project form (`add-cli-project-area-edit`).
    EditProject(String, FormEdit<ProjectEditPatch>),
    /// Save the area form: name + notes (`area-notes`). One undo entry.
    EditArea(String, FormEdit<AreaEditPatch>),
    /// Save the tag form (`add-cli-tag-management`); `None` creates.
    SaveTag(Option<String>, FormEdit<TagEditPatch>),
    /// Delete a tag: children to root, off every task. One undo entry.
    DeleteTag(String),
    /// Complete a project; `None` only when it has no open tasks.
    CompleteProject(String, Option<ProjectCompletion>),
    /// Reopen a completed or logged project.
    ReopenProject(String),
    /// Promote a task to a new project in this area (`None` = no area).
    PromoteTask(String, Option<String>),
    /// Demote a project to a task landing at this location.
    DemoteProject(String, LocationTarget),
    /// One action on every marked task (`add-cli-multi-select`): one change,
    /// one undo entry.
    Bulk(BulkAction, Vec<String>),
    UpdateTaskTags(String, Vec<Tag>),
    SetGtdFlag(String, GtdFlag),
    CreateEntity(PendingCreateEntity),
    SaveCollection(CollectionSaveData),
    /// Select / create a plan, or change its members.
    WritePlans(PlanWrite),
    CleanupLogbook,
    /// Auto-move to Logbook: completions older than this many days. Queued
    /// by the event loop after a confirmed server poll; records no undo.
    AutoLogbook(u32),
    UncompleteLogbook(String),
    Undo,
    Redo,
    /// Move a task (+ subtree) to Trash.
    TrashTask(String),
    /// Move a project to Trash (cascade, or move its tasks out first).
    TrashProject(String, DeleteProjectMode),
    /// Restore the given trashed rows.
    Restore(Vec<TrashEntity>),
    /// Restore every row carrying this batch id.
    RestoreBatch(String),
    /// Hard delete one trashed row (confirmed).
    PermanentDelete(TrashEntity),
    /// `DELETE /api/trash/empty` + local sweep (confirmed).
    EmptyTrash,
    /// Delete a header row outright — no Trash, no confirm, undoable.
    DeleteHeader(String),
}

impl PendingMutation {
    /// Reads only: allowed while the account is read-only or locked.
    pub(crate) const fn is_read(&self) -> bool {
        matches!(
            self,
            Self::ReconcileMissingAttachment(..)
                | Self::OpenAttachment(..)
                | Self::SaveAttachment(..)
                | Self::FetchTemplateOf(_)
        )
    }
}

#[derive(Default)]
pub(crate) struct PendingMutations {
    queue: VecDeque<PendingMutation>,
}

impl PendingMutations {
    pub(crate) fn enqueue(&mut self, mutation: PendingMutation) {
        self.queue.push_back(mutation);
    }

    pub(crate) fn requeue_front(&mut self, mutation: PendingMutation) {
        self.queue.push_front(mutation);
    }

    pub(crate) fn take_next(&mut self) -> Option<PendingMutation> {
        self.queue.pop_front()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// Drop every queued read ([`PendingMutation::is_read`]); writes stay,
    /// and so does a save, whose file the user asked to keep.
    pub(crate) fn drop_reads(&mut self) {
        self.queue.retain(|mutation| {
            !mutation.is_read() || matches!(mutation, PendingMutation::SaveAttachment(..))
        });
    }

    /// Drop the undos and redos that come next.
    pub(crate) fn drop_next_history(&mut self) {
        while let Some(PendingMutation::Undo | PendingMutation::Redo) = self.queue.front() {
            self.queue.pop_front();
        }
    }

    /// Take every queued upload out of the queue; their files, in order.
    pub(crate) fn drop_uploads(&mut self) -> Vec<std::path::PathBuf> {
        let mut files = Vec::new();
        self.queue.retain(|mutation| match mutation {
            PendingMutation::UploadAttachment(_, path) => {
                files.push(path.clone());
                false
            }
            _ => true,
        });
        files
    }

    pub(crate) fn has_reorder_drop(&self) -> bool {
        self.queue
            .iter()
            .any(|mutation| matches!(mutation, PendingMutation::ReorderDrop(_)))
    }
}
