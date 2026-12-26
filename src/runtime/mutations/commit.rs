//! The seam every command-shaped mutation ends at: a computed `ChangeSet`
//! plus the workspace it produced, handed to the handler's `commit`.
//!
//! The domain rules a committed change passes through ([`settle`]) live here
//! once, so the store and the mock can't drift apart on them.

use crate::core::commands::{self, ChangeSet};
use crate::core::task_options;
use crate::core::workspace::WorkspaceData;
use crate::models::Task;

/// A mutation computed against the cached workspace, ready to land.
pub(crate) struct Commit<'a> {
    /// Undo-entry label.
    pub label: &'a str,
    /// Undo treats reorders specially (rank-only snapshots).
    pub is_reorder: bool,
    /// The workspace after the command ran.
    pub workspace: WorkspaceData,
    pub changes: ChangeSet,
    pub rebuild_sidebar: bool,
    /// `false`: the change lands with no undo entry (a background write the
    /// user didn't make, e.g. the auto-logbook sweep).
    pub record_undo: bool,
}

impl<'a> Commit<'a> {
    /// A plain (non-reorder) change that doesn't touch the sidebar.
    pub(crate) const fn new(label: &'a str, workspace: WorkspaceData, changes: ChangeSet) -> Self {
        Self {
            label,
            is_reorder: false,
            workspace,
            changes,
            rebuild_sidebar: false,
            record_undo: true,
        }
    }

    /// Mark as a rank-only reorder (undo snapshots ranks only).
    pub(crate) const fn reorder(mut self) -> Self {
        self.is_reorder = true;
        self
    }

    /// Land without an undo entry: Ctrl-Z never undoes a write the user
    /// didn't make.
    pub(crate) const fn unrecorded(mut self) -> Self {
        self.record_undo = false;
        self
    }

    /// Rebuild the sidebar once the change lands.
    pub(crate) const fn rebuilding_sidebar(mut self) -> Self {
        self.rebuild_sidebar = true;
        self
    }
}

/// The rules every committed change obeys, in both handlers: the subtask
/// completion mirror (a parent follows its live subtasks), then the
/// task-options `onComplete` follow-ups. `before` is the pre-change task
/// list. Returns the follow-up status text, if any.
pub(crate) fn settle(
    before: &[Task],
    workspace: &mut WorkspaceData,
    changes: &mut ChangeSet,
    now: &str,
) -> Option<String> {
    commands::apply_completion_mirror(before, &mut workspace.tasks, changes, now);
    task_options::apply_on_complete(before, workspace, changes, now)
}
