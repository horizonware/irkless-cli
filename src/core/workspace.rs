//! In-memory workspace snapshots shared by query, TUI, storage, and sync code.

use crate::models::{Area, Plan, Project, Tag, Task};

#[derive(Debug, Clone, Default)]
pub(crate) struct WorkspaceData {
    pub areas: Vec<Area>,
    pub projects: Vec<Project>,
    pub tasks: Vec<Task>,
    pub tags: Vec<Tag>,
    /// Plans (`cli-plans`). Merged separately from the rest (the plans
    /// capability gate); carried here so plan writes share the `ChangeSet`
    /// → undo → store path.
    pub plans: Vec<Plan>,
}

impl WorkspaceData {
    pub(crate) const fn is_empty(&self) -> bool {
        self.areas.is_empty()
            && self.projects.is_empty()
            && self.tasks.is_empty()
            && self.tags.is_empty()
    }
}

/// Which entity kinds a partial workspace load fills; the rest come back
/// empty. Lets the undo pre-image skip files a mutation never reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorkspaceKinds {
    pub tasks: bool,
    pub projects: bool,
    pub areas: bool,
    pub tags: bool,
    pub plans: bool,
}

impl WorkspaceKinds {
    pub(crate) const ALL: Self = Self {
        tasks: true,
        projects: true,
        areas: true,
        tags: true,
        plans: true,
    };
}
