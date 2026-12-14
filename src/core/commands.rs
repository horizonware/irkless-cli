//! Pure workspace mutations.
//!
//! These functions know the GTD/task domain rules, but not Ratatui, JSON files,
//! HTTP, or sync channels. Runtime adapters translate UI events into these
//! commands and persist the returned `ChangeSet`.

use chrono::{DateTime, Duration, Utc};

use crate::core::gtd::{self, GtdStatus};
use crate::core::rank::sets::rank_rows;
use crate::core::rank::{RankRow, service};
use crate::models::{Area, Project, Tag, Task};

mod bulk;
mod completion;
mod conversion;
mod headers;
mod hierarchy;
mod logbook;
mod project_completion;
mod project_edit;
mod status_groups;
mod tag_edit;
mod trash;
pub(crate) use bulk::{BulkAction, apply_bulk, bulk_needs_completion_choice};
pub(crate) use completion::{
    ParentCompletion, apply_completion_mirror, complete_parent, needs_completion_choice,
    toggle_completion,
};
pub(crate) use conversion::{
    ConversionIds, demote_project, demote_refusal, promote_refusal, promote_task,
};
pub(crate) use headers::delete_header;
pub(crate) use hierarchy::{edit_task, move_task, set_gtd_flag};
pub(crate) use logbook::{sweep_logbook, uncomplete_logbook};
pub(crate) use project_completion::{
    ProjectCompletion, complete_project, project_needs_completion_choice, reopen_project,
};
pub(crate) use project_edit::{
    AreaEditPatch, ProjectEditPatch, date_part as project_date_part, edit_area, edit_project,
};
pub(crate) use status_groups::move_to_status_group;
pub(crate) use tag_edit::{
    TagEditPatch, TagRefusal, create_tag, delete_tag, edit_tag, parent_candidates, validate_tag,
};
pub(crate) use trash::{restore_batch, restore_entities, trash_project, trash_task};

/// Client rank write guard (spec "CLI Rank Write Guard") applied where a
/// patch stores a rank: canonical form, re-resolved into (duplicate, next
/// distinct) when another row of the whole set already holds that value.
/// `None` when the incoming rank is not a rank — the caller keeps the stored
/// one.
fn guarded_rank(rows: &[RankRow], id: &str, rank: &str) -> Option<String> {
    let guarded = service::guard_rank(id, rank, rows);
    if guarded.is_none() {
        log::warn!("[rank] refusing to store invalid rank {rank:?} on {id}");
    }
    guarded
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LocationTarget {
    Inbox,
    NoProject,
    Area(String),
    Project(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GtdFlag {
    Today,
    /// Move to Anytime: the Anytime status, and the start date always
    /// cleared (`update-today-arrivals` D4), so it also releases an arrived
    /// task that is already Anytime.
    Anytime,
    Delegated,
    SomedayMaybe,
    WaitingFor,
    Inbox,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DeleteProjectMode {
    MoveTasksThenDelete(LocationTarget),
    Cascade,
}

/// One row in the Trash — the two entity kinds that can be trashed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TrashEntity {
    Task(String),
    Project(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DeleteAreaMode {
    MoveContentsThenDelete { new_area_id: Option<String> },
    Cascade,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TaskEditLocation {
    Inbox,
    Area(String),
    Project(String),
    SomedayMaybe,
    WaitingFor,
    Delegated,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TaskReorderPatch {
    pub order: String,
    pub project_id: Option<String>,
    pub area_id: Option<String>,
    /// Subtask nesting change decided during the drag: `None` leaves the
    /// parent untouched, `Some(Some(id))` nests under `id` (one level deep,
    /// add-subtask-ui D1), `Some(None)` detaches back to top level.
    pub parent: Option<Option<String>>,
    /// GTD status to re-apply on detach (D3: nesting strips the status;
    /// detaching restores the current view's context). Ignored unless
    /// `parent == Some(None)`.
    pub restore_status: Option<GtdStatus>,
    /// Subtasks carried by a moved parent (spec "Parent Moves Carry Their
    /// Subtasks"): `(id, rank)` rank-only writes in the same `ChangeSet`, so
    /// one undo restores the parent and every carried subtask.
    pub carried: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectReorderPatch {
    pub order: String,
    pub area_id: Option<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AreaReorderPatch {
    pub order: String,
}

#[derive(Debug, Clone)]
pub(crate) struct TaskEditPatch {
    pub title: String,
    pub notes: Option<String>,
    pub start_date: Option<String>,
    pub due_date: Option<String>,
    pub is_flagged: bool,
    pub is_in_today: bool,
    pub location: TaskEditLocation,
    pub tags: Vec<Tag>,
    /// The subtask completion option when the form offered it (top-level
    /// tasks): written into `options` only when it differs, keeping every
    /// other key. `None` leaves `options` untouched.
    pub completion_independent: Option<bool>,
    /// The follow-up when the form offered it: `Some(None)` removes the
    /// first `createTask` action, `Some(Some(a))` writes it; only a change
    /// marks `options` for sending. `None` leaves `options` untouched.
    pub on_complete: Option<Option<crate::core::task_options::CreateTaskAction>>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ChangeSet {
    pub added_tasks: Vec<Task>,
    pub updated_tasks: Vec<Task>,
    pub deleted_task_ids: Vec<String>,
    pub added_projects: Vec<Project>,
    pub updated_projects: Vec<Project>,
    pub deleted_project_ids: Vec<String>,
    pub added_areas: Vec<Area>,
    pub updated_areas: Vec<Area>,
    pub deleted_area_ids: Vec<String>,
    pub added_tags: Vec<Tag>,
    pub updated_tags: Vec<Tag>,
    pub deleted_tag_ids: Vec<String>,
    /// Plan writes (`cli-plans`): membership / active flag / create. Plans
    /// are never deleted from the CLI.
    pub added_plans: Vec<crate::models::Plan>,
    pub updated_plans: Vec<crate::models::Plan>,
}

impl ChangeSet {
    pub(crate) const fn is_empty(&self) -> bool {
        self.added_tasks.is_empty()
            && self.updated_tasks.is_empty()
            && self.deleted_task_ids.is_empty()
            && self.added_projects.is_empty()
            && self.updated_projects.is_empty()
            && self.deleted_project_ids.is_empty()
            && self.added_areas.is_empty()
            && self.updated_areas.is_empty()
            && self.deleted_area_ids.is_empty()
            && self.added_tags.is_empty()
            && self.updated_tags.is_empty()
            && self.deleted_tag_ids.is_empty()
            && self.added_plans.is_empty()
            && self.updated_plans.is_empty()
    }

    fn updated_task(&mut self, task: &Task) {
        self.updated_tasks.push(task.clone());
    }

    /// Record a task write, replacing an earlier entry for it in place.
    fn record_task(&mut self, task: &Task) {
        if let Some(slot) = self.updated_tasks.iter_mut().find(|t| t.id == task.id) {
            slot.clone_from(task);
        } else {
            self.updated_task(task);
        }
    }

    /// Record a task write as the last entry (write order is push order), in
    /// place of any earlier entry for it.
    fn record_task_last(&mut self, task: &Task) {
        self.updated_tasks.retain(|t| t.id != task.id);
        self.updated_task(task);
    }

    /// Append another change set's writes; a task already recorded is
    /// replaced in place by the later write.
    fn merge(&mut self, other: Self) {
        self.added_tasks.extend(other.added_tasks);
        for task in &other.updated_tasks {
            self.record_task(task);
        }
        self.deleted_task_ids.extend(other.deleted_task_ids);
        self.added_projects.extend(other.added_projects);
        self.updated_projects.extend(other.updated_projects);
        self.deleted_project_ids.extend(other.deleted_project_ids);
        self.added_areas.extend(other.added_areas);
        self.updated_areas.extend(other.updated_areas);
        self.deleted_area_ids.extend(other.deleted_area_ids);
        self.added_tags.extend(other.added_tags);
        self.updated_tags.extend(other.updated_tags);
        self.deleted_tag_ids.extend(other.deleted_tag_ids);
        self.added_plans.extend(other.added_plans);
        self.updated_plans.extend(other.updated_plans);
    }

    fn updated_project(&mut self, project: &Project) {
        self.updated_projects.push(project.clone());
    }

    fn updated_area(&mut self, area: &Area) {
        self.updated_areas.push(area.clone());
    }
}

fn resolve_location(
    projects: &[Project],
    target: &LocationTarget,
) -> (Option<String>, Option<String>) {
    match target {
        LocationTarget::Inbox | LocationTarget::NoProject => (None, None),
        LocationTarget::Area(id) => (None, Some(id.clone())),
        LocationTarget::Project(project_id) => {
            let area_id = projects
                .iter()
                .find(|p| p.id == *project_id)
                .and_then(|p| p.area_id.clone());
            (Some(project_id.clone()), area_id)
        }
    }
}

pub(crate) fn reorder_task(
    tasks: &mut [Task],
    task_id: &str,
    patch: TaskReorderPatch,
    now: &str,
    since: Option<chrono::NaiveDate>,
) -> ChangeSet {
    let mut changes = ChangeSet::default();
    // Guard every rank this patch stores against the whole task set, in
    // order (the moved row first, then its carried subtasks). The old ranks
    // of the rows being rewritten are going away, so they never collide.
    let mut writes: Vec<(String, String)> = std::iter::once((task_id.to_string(), patch.order))
        .chain(patch.carried)
        .collect();
    let mut rows: Vec<RankRow> = rank_rows(tasks.iter())
        .into_iter()
        .filter(|row| !writes.iter().any(|(id, _)| id == &row.id))
        .collect();
    for (id, rank) in &mut writes {
        match guarded_rank(&rows, id, rank) {
            Some(guarded) => {
                *rank = guarded.clone();
                rows.push(RankRow {
                    id: id.clone(),
                    rank: Some(guarded),
                    ..RankRow::default()
                });
            }
            None => rank.clear(),
        }
    }
    let mut writes = writes.into_iter();
    let order = writes.next().map(|(_, rank)| rank).unwrap_or_default();
    let carried: Vec<(String, String)> = writes.collect();
    if let Some(task) = tasks.iter_mut().find(|t| t.id == task_id) {
        // D3 is judged against the task before the write (its derived status
        // reads the container this drop may change).
        let before = gtd::current_status(task);
        let start_before = task.start_date.clone();
        if !order.is_empty() {
            task.order = Some(order);
        }
        // A subtask that keeps its parent is reordered rank-only: its own
        // status and defer date survive and its container stays the parent's
        // (`cli-subtasks` *Rank-Only Subtask Reorders*).
        let rank_only = task.parent_id.is_some() && patch.parent.is_none();
        if !rank_only {
            let assigns_container = patch.project_id.is_some() || patch.area_id.is_some();
            task.project_id = patch.project_id;
            task.area_id = patch.area_id;
            if assigns_container {
                // D2: assigning to a project/area clears inbox (falls back to anytime).
                gtd::apply_container_assignment(task);
            }
        }
        if let Some(parent) = patch.parent {
            let nested = parent.is_some();
            task.parent_id = parent;
            if nested {
                // Nesting clears the six flags: the new subtask inherits its
                // parent's placement until given its own (defer date kept).
                gtd::clear_status_flags(task);
            } else if let Some(status) = patch.restore_status {
                // Detaching re-applies the view context it landed in; a
                // status change releases an arrived start date (D3).
                gtd::apply_status(task, status);
                let today = hierarchy::local_today(now);
                gtd::release_arrival_on_transition(
                    task,
                    before,
                    start_before.as_deref(),
                    &today,
                    since,
                );
            }
        }
        task.updated_at = Some(now.to_string());
        changes.updated_task(task);
    }
    // Carried subtasks: rank-only writes (their status, dates, parent and
    // container are untouched), recorded in the same ChangeSet.
    for (id, rank) in carried {
        if rank.is_empty() {
            continue;
        }
        if let Some(child) = tasks.iter_mut().find(|t| t.id == id) {
            child.order = Some(rank);
            child.updated_at = Some(now.to_string());
            changes.updated_task(child);
        }
    }
    // Hierarchy container lock: a root's children follow its container.
    if tasks
        .iter()
        .any(|t| t.id == task_id && t.parent_id.is_none())
    {
        hierarchy::propagate_container(tasks, task_id, now, &mut changes);
    }
    changes
}

pub(crate) fn reorder_project(
    projects: &mut [Project],
    areas: &[Area],
    project_id: &str,
    patch: ProjectReorderPatch,
) -> ChangeSet {
    let mut changes = ChangeSet::default();
    let rows: Vec<RankRow> = rank_rows(projects.iter());
    let order = guarded_rank(&rows, project_id, &patch.order);
    if let Some(project) = projects.iter_mut().find(|p| p.id == project_id) {
        if let Some(order) = order {
            project.order = Some(order);
        }
        if let Some(new_area) = patch.area_id {
            project.area_name = new_area
                .as_ref()
                .and_then(|id| areas.iter().find(|area| &area.id == id))
                .map(|area| area.name.clone());
            project.area_id = new_area;
        }
        changes.updated_project(project);
    }
    changes
}

pub(crate) fn reorder_area(
    areas: &mut [Area],
    area_id: &str,
    patch: AreaReorderPatch,
) -> ChangeSet {
    let mut changes = ChangeSet::default();
    let rows: Vec<RankRow> = rank_rows(areas.iter());
    let order = guarded_rank(&rows, area_id, &patch.order);
    if let Some(area) = areas.iter_mut().find(|a| a.id == area_id) {
        if let Some(order) = order {
            area.order = Some(order);
        }
        changes.updated_area(area);
    }
    changes
}

pub(crate) fn toggle_flag(tasks: &mut [Task], task_id: &str, now: &str) -> ChangeSet {
    let mut changes = ChangeSet::default();
    if let Some(task) = tasks.iter_mut().find(|t| t.id == task_id) {
        task.is_flagged = !task.is_flagged;
        task.updated_at = Some(now.to_string());
        changes.updated_task(task);
    }
    changes
}

pub(crate) fn delete_task(tasks: &mut Vec<Task>, task_id: &str) -> ChangeSet {
    let mut changes = ChangeSet::default();
    let before = tasks.len();
    tasks.retain(|t| t.id != task_id);
    if tasks.len() != before {
        changes.deleted_task_ids.push(task_id.to_string());
    }
    changes
}

pub(crate) fn update_notes(
    tasks: &mut [Task],
    task_id: &str,
    notes: String,
    now: &str,
) -> ChangeSet {
    let mut changes = ChangeSet::default();
    if let Some(task) = tasks.iter_mut().find(|t| t.id == task_id) {
        task.notes = Some(notes);
        task.updated_at = Some(now.to_string());
        changes.updated_task(task);
    }
    changes
}

pub(crate) fn update_task_tags(
    tasks: &mut [Task],
    task_id: &str,
    tags: Vec<Tag>,
    now: &str,
) -> ChangeSet {
    let mut changes = ChangeSet::default();
    if let Some(task) = tasks.iter_mut().find(|t| t.id == task_id) {
        task.tags = tags;
        task.updated_at = Some(now.to_string());
        changes.updated_task(task);
    }
    changes
}

pub(crate) fn delete_project(
    projects: &mut Vec<Project>,
    tasks: &mut Vec<Task>,
    project_id: &str,
    mode: DeleteProjectMode,
    now: &str,
) -> ChangeSet {
    let mut changes = ChangeSet::default();

    match mode {
        DeleteProjectMode::MoveTasksThenDelete(target) => {
            let (new_project_id, new_area_id) = resolve_location(projects, &target);

            for task in tasks
                .iter_mut()
                .filter(|t| t.project_id.as_deref() == Some(project_id))
            {
                task.project_id = new_project_id.clone();
                task.area_id = new_area_id.clone();
                match &target {
                    LocationTarget::Inbox => gtd::apply_status(task, GtdStatus::Inbox),
                    LocationTarget::Project(_) | LocationTarget::Area(_) => {
                        gtd::apply_container_assignment(task);
                    }
                    LocationTarget::NoProject => {}
                }
                task.updated_at = Some(now.to_string());
                changes.updated_task(task);
            }
        }
        DeleteProjectMode::Cascade => {
            let doomed: Vec<String> = tasks
                .iter()
                .filter(|t| t.project_id.as_deref() == Some(project_id))
                .map(|t| t.id.clone())
                .collect();
            tasks.retain(|t| !doomed.iter().any(|id| id == &t.id));
            changes.deleted_task_ids.extend(doomed);
        }
    }

    let before = projects.len();
    projects.retain(|p| p.id != project_id);
    if projects.len() != before {
        changes.deleted_project_ids.push(project_id.to_string());
    }

    changes
}

pub(crate) fn delete_area(
    areas: &mut Vec<Area>,
    projects: &mut Vec<Project>,
    tasks: &mut Vec<Task>,
    area_id: &str,
    mode: DeleteAreaMode,
    now: &str,
) -> ChangeSet {
    let mut changes = ChangeSet::default();

    let child_project_ids: Vec<String> = projects
        .iter()
        .filter(|p| p.area_id.as_deref() == Some(area_id))
        .map(|p| p.id.clone())
        .collect();
    let area_root_task_ids: Vec<String> = tasks
        .iter()
        .filter(|t| t.project_id.is_none() && t.area_id.as_deref() == Some(area_id))
        .map(|t| t.id.clone())
        .collect();
    let project_task_ids: Vec<String> = tasks
        .iter()
        .filter(|t| {
            t.project_id
                .as_ref()
                .is_some_and(|pid| child_project_ids.iter().any(|child| child == pid))
        })
        .map(|t| t.id.clone())
        .collect();

    match mode {
        DeleteAreaMode::MoveContentsThenDelete { new_area_id } => {
            for project in projects
                .iter_mut()
                .filter(|p| child_project_ids.iter().any(|id| id == &p.id))
            {
                project.area_id = new_area_id.clone();
                project.updated_at = Some(now.to_string());
                changes.updated_project(project);
            }

            for task in tasks
                .iter_mut()
                .filter(|t| area_root_task_ids.iter().any(|id| id == &t.id))
            {
                task.area_id = new_area_id.clone();
                if new_area_id.is_some() {
                    // D2: area assignment clears inbox (falls back to anytime).
                    gtd::apply_container_assignment(task);
                }
                task.updated_at = Some(now.to_string());
                changes.updated_task(task);
            }
        }
        DeleteAreaMode::Cascade => {
            for task_id in project_task_ids.iter().chain(area_root_task_ids.iter()) {
                changes.deleted_task_ids.push(task_id.clone());
            }
            tasks.retain(|t| {
                !project_task_ids.iter().any(|id| id == &t.id)
                    && !area_root_task_ids.iter().any(|id| id == &t.id)
            });

            changes
                .deleted_project_ids
                .extend(child_project_ids.iter().cloned());
            projects.retain(|p| !child_project_ids.iter().any(|id| id == &p.id));
        }
    }

    let before = areas.len();
    areas.retain(|a| a.id != area_id);
    if areas.len() != before {
        changes.deleted_area_ids.push(area_id.to_string());
    }

    changes
}

pub(crate) fn mark_project_reviewed(
    projects: &mut [Project],
    project_id: &str,
    now: DateTime<Utc>,
) -> ChangeSet {
    let mut changes = ChangeSet::default();
    if let Some(project) = projects.iter_mut().find(|p| p.id == project_id) {
        project.last_reviewed_at = Some(now.to_rfc3339());
        project.is_overdue_for_review = false;
        project.is_due_soon_for_review = false;
        if let Some(interval) = project.review_interval {
            let next = now + Duration::days(i64::from(interval));
            project.next_review_date = Some(next.to_rfc3339());
        }
        changes.updated_project(project);
    }
    changes
}

#[cfg(test)]
mod arrival_tests;
#[cfg(test)]
mod tests;
