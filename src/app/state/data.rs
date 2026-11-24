//! The in-memory entity cache backing every view.
//!
//! [`WorkspaceCache`] is `App`'s copy of the workspace: what the local store
//! last handed over, kept in sync by the mutation queue and by sync pulls. It
//! is deliberately separate from the UI-state groups in
//! [`ui_state`](crate::app::state::ui_state) — this is domain data, and separating it makes
//! the "which of these fields is chrome and which is content" question
//! answerable at a glance (and lets a borrow of the data coexist with a mutable
//! borrow of the UI state).
//!
//! It holds no behaviour: reads go through `App`'s lookup helpers, writes go
//! through the mutation queue so the store stays authoritative.

use crate::core::rank::RankRow;
use crate::core::rank::sets::rank_rows;
use crate::core::workspace::WorkspaceData;
use crate::models::{Area, Collection, Plan, Project, Tag, Task};

/// `App`'s cached view of the workspace.
///
/// `projects` / `tasks` hold **live** rows only; trashed rows are partitioned
/// into `trashed_projects` / `trashed_tasks` at load (`App::replace_tasks`,
/// `App::replace_projects`). Every view, count, search and collection
/// iterates the live vectors, so trash exclusion holds by construction; only
/// the Trash view reads the trashed halves.
#[derive(Default)]
pub(crate) struct WorkspaceCache {
    pub areas: Vec<Area>,
    pub projects: Vec<Project>,
    pub tasks: Vec<Task>,
    /// Trashed projects still inside the retention window.
    pub trashed_projects: Vec<Project>,
    /// Trashed tasks still inside the retention window.
    pub trashed_tasks: Vec<Task>,
    /// Saved smart collections. Created/edited here or in the web app; task
    /// lists are evaluated locally by `query::collections`.
    pub collections: Vec<Collection>,
    pub tags: Vec<Tag>,
    /// Plans (`cli-plans`); meaningful only while `plans_enabled`.
    pub plans: Vec<Plan>,
    /// The plans capability gate (D1): the server's sync payload carries
    /// `plans`. Off → every plan affordance is hidden.
    pub plans_enabled: bool,
}

impl WorkspaceCache {
    /// Every task that owns a slot in the user's global `LexoRank` sequence:
    /// live and trashed alike. Rank boundaries MUST be resolved against this
    /// set — a trashed row keeps its `order` (D5) and comes back on restore.
    pub(crate) fn ranked_tasks(&self) -> impl Iterator<Item = &Task> {
        self.tasks.iter().chain(self.trashed_tasks.iter())
    }

    /// Every project in the user's ONE project rank sequence (all areas,
    /// live and trashed alike).
    pub(crate) fn ranked_projects(&self) -> impl Iterator<Item = &Project> {
        self.projects.iter().chain(self.trashed_projects.iter())
    }

    /// The task rank set as contract rows (spec "CLI Rank Sets").
    pub(crate) fn task_rank_rows(&self) -> Vec<RankRow> {
        rank_rows(self.ranked_tasks())
    }

    /// The project rank set — one sequence across every area.
    pub(crate) fn project_rank_rows(&self) -> Vec<RankRow> {
        rank_rows(self.ranked_projects())
    }

    /// The area rank set.
    pub(crate) fn area_rank_rows(&self) -> Vec<RankRow> {
        rank_rows(self.areas.iter())
    }

    /// The whole cached workspace, trashed rows included — what pure commands
    /// operate on, so trash/restore can find their rows and rank math keeps
    /// seeing every `order` in the user's global sequence.
    pub(crate) fn full_workspace(&self) -> WorkspaceData {
        let mut tasks = self.tasks.clone();
        tasks.extend(self.trashed_tasks.iter().cloned());
        let mut projects = self.projects.clone();
        projects.extend(self.trashed_projects.iter().cloned());
        WorkspaceData {
            areas: self.areas.clone(),
            projects,
            tasks,
            tags: self.tags.clone(),
            plans: self.plans.clone(),
        }
    }
}
