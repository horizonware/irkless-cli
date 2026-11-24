//! Task ⇄ project conversion (`app/openspec/specs/task-project-conversion`,
//! guide `app/docs/guides/task-project-conversion-guide.md`; CLI entry point
//! `add-cli-task-project-conversion`). Each conversion is one `ChangeSet`:
//! one undo entry, pushed as ordinary creates, updates and trash transitions.
//! The push order is areas → projects → tasks → plans and, within a kind,
//! write order — so the writes below are recorded in the guide's §4 order.

use super::project_edit::date_part;
use super::trash::trash_task;
use super::{ChangeSet, LocationTarget, resolve_location};
use crate::core::gtd::{self, GtdStatus};
use crate::core::rank::gap::Slot;
use crate::core::rank::service;
use crate::core::rank::sets::{compare_by_rank, rank_rows};
use crate::core::workspace::WorkspaceData;
use crate::models::{CopyAttachmentsFrom, CopySource, Project, ProjectEdits, Task};

/// Why a conversion wrote nothing (guide §2). The text is the status line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConversionRefusal {
    Missing,
    Header,
    Recurring,
    Finished,
    HoldsRecurring,
}

impl ConversionRefusal {
    pub(crate) const fn reason(self) -> &'static str {
        match self {
            Self::Missing => "Nothing to convert",
            Self::Header => "Headers can't be converted",
            Self::Recurring => "Recurring tasks can't become projects",
            Self::Finished => "Only active items can be converted",
            Self::HoldsRecurring => "Projects holding a recurring task can't become tasks",
        }
    }
}

/// Ids the caller generates, so the command stays pure and testable.
#[derive(Debug, Clone)]
pub(crate) struct ConversionIds {
    /// The new project (promote) or task (demote).
    pub new_id: String,
    /// Trash batch of the source row.
    pub batch_id: String,
}

const fn is_recurring(task: &Task) -> bool {
    task.is_template || task.template_id.is_some()
}

/// Why `task` can't be promoted, if it can't (guide §2).
pub(crate) const fn promote_refusal(task: &Task) -> Option<ConversionRefusal> {
    if task.is_header() {
        Some(ConversionRefusal::Header)
    } else if is_recurring(task) {
        Some(ConversionRefusal::Recurring)
    } else if task.is_completed || task.is_logged || task.is_trashed {
        Some(ConversionRefusal::Finished)
    } else {
        None
    }
}

/// Why `project` can't be demoted, if it can't (guide §2).
pub(crate) fn demote_refusal(project: &Project, tasks: &[Task]) -> Option<ConversionRefusal> {
    if project.is_completed || project.is_logged || project.is_trashed {
        Some(ConversionRefusal::Finished)
    } else if tasks.iter().any(|t| {
        t.project_id.as_deref() == Some(project.id.as_str()) && !t.is_trashed && is_recurring(t)
    }) {
        Some(ConversionRefusal::HoldsRecurring)
    } else {
        None
    }
}

/// Promote one active task to a new project, last in the project sequence
/// (so last of `area_id`'s projects). Its subtasks become root tasks of the
/// project; the task goes to Trash.
pub(crate) fn promote_task(
    ws: &mut WorkspaceData,
    task_id: &str,
    area_id: Option<String>,
    ids: &ConversionIds,
    now: &str,
) -> Result<ChangeSet, ConversionRefusal> {
    let source = ws
        .tasks
        .iter()
        .find(|t| t.id == task_id)
        .cloned()
        .ok_or(ConversionRefusal::Missing)?;
    if let Some(refusal) = promote_refusal(&source) {
        return Err(refusal);
    }
    let mut changes = ChangeSet::default();

    // 1. The project, at the tail of the one project sequence.
    let order = service::rank_for_slot(&rank_rows(ws.projects.iter()), &Slot::tail(), &[]);
    let area_name = area_id
        .as_deref()
        .and_then(|id| ws.areas.iter().find(|a| a.id == id))
        .map(|a| a.name.clone());
    let notes = source.notes.clone().filter(|n| !n.trim().is_empty());
    let start_date = date_part(source.start_date.as_deref());
    let due_date = date_part(source.due_date.as_deref());
    let project = Project {
        id: ids.new_id.clone(),
        name: source.title.clone(),
        area_id: area_id.clone(),
        area_name,
        order: Some(order),
        review_interval: Some(14),
        created_at: Some(now.to_string()),
        updated_at: Some(now.to_string()),
        // Sent on the create: every field the task carried over.
        edits: ProjectEdits {
            notes: notes.is_some(),
            flag: source.is_flagged,
            start: start_date.is_some(),
            due: due_date.is_some(),
            someday: source.is_in_someday_maybe,
            completion: false,
        },
        is_someday_maybe: source.is_in_someday_maybe,
        notes,
        is_flagged: source.is_flagged,
        start_date,
        due_date,
        copy_attachments_from: Some(CopyAttachmentsFrom {
            kind: CopySource::Task,
            id: source.id.clone(),
        }),
        ..Project::default()
    };
    ws.projects.push(project.clone());
    changes.added_projects.push(project);

    // 2. Live subtasks → a consecutive root block right after the source's.
    let mut subtasks: Vec<&Task> = ws
        .tasks
        .iter()
        .filter(|t| t.parent_id.as_deref() == Some(task_id) && !t.is_trashed)
        .collect();
    subtasks.sort_by(|a, b| compare_by_rank(*a, *b));
    let moved: Vec<String> = subtasks.iter().map(|t| t.id.clone()).collect();
    let slot = Slot::Root {
        before_id: Some(task_id.to_string()),
        after_id: None,
    };
    let ranks = service::ranks_for_slot(&rank_rows(ws.tasks.iter()), &slot, moved.len(), &moved);
    for (id, rank) in moved.iter().zip(ranks) {
        if let Some(task) = ws.tasks.iter_mut().find(|t| &t.id == id) {
            task.parent_id = None;
            task.project_id = Some(ids.new_id.clone());
            task.project_name = Some(source.title.clone());
            task.area_id.clone_from(&area_id);
            gtd::apply_container_assignment(task);
            task.order = Some(rank);
            task.is_trashed = false;
            task.updated_at = Some(now.to_string());
            changes.record_task(task);
        }
    }

    // 3. Plans holding the task hold the project instead.
    swap_plan_member(
        ws,
        &mut changes,
        task_id,
        &ids.new_id,
        Member::TaskToProject,
        now,
    );

    // 4. The task to Trash; its subtasks have moved, so nothing cascades.
    changes.merge(trash_task(&mut ws.tasks, task_id, &ids.batch_id, now));
    Ok(changes)
}

/// Demote one active project to a new task at the tail of the task sequence,
/// landing in `target` (Inbox, no container, an area or a project — the move
/// picker's targets). The
/// project's live tasks become its subtasks in pre-order; its headers are
/// deleted; the project goes to Trash.
pub(crate) fn demote_project(
    ws: &mut WorkspaceData,
    project_id: &str,
    target: &LocationTarget,
    ids: &ConversionIds,
    now: &str,
) -> Result<ChangeSet, ConversionRefusal> {
    let source = ws
        .projects
        .iter()
        .find(|p| p.id == project_id)
        .cloned()
        .ok_or(ConversionRefusal::Missing)?;
    if let Some(refusal) = demote_refusal(&source, &ws.tasks) {
        return Err(refusal);
    }
    let in_project = |t: &Task| t.project_id.as_deref() == Some(project_id) && !t.is_trashed;
    let mut changes = ChangeSet::default();

    // 1. The task, at the tail of the task sequence, in the landing list.
    let order = service::rank_for_slot(&rank_rows(ws.tasks.iter()), &Slot::tail(), &[]);
    let description = source.description.clone().filter(|d| !d.trim().is_empty());
    let notes = match (
        source.notes.clone().filter(|n| !n.trim().is_empty()),
        description,
    ) {
        (Some(notes), Some(desc)) => Some(format!("{notes}\n\n{desc}")),
        (notes, desc) => notes.or(desc),
    };
    let mut task = Task {
        id: ids.new_id.clone(),
        title: source.name.clone(),
        notes,
        is_flagged: source.is_flagged,
        start_date: date_part(source.start_date.as_deref()),
        due_date: date_part(source.due_date.as_deref()),
        order: Some(order),
        created_at: Some(now.to_string()),
        updated_at: Some(now.to_string()),
        copy_attachments_from: Some(CopyAttachmentsFrom {
            kind: CopySource::Project,
            id: source.id.clone(),
        }),
        ..Task::default()
    };
    // A Someday project stays in Someday as a task (an Inbox target still wins below).
    let status = if source.is_someday_maybe {
        GtdStatus::Someday
    } else {
        GtdStatus::Anytime
    };
    gtd::apply_status(&mut task, status);
    let (project, area) = resolve_location(&ws.projects, target);
    task.project_name = project
        .as_deref()
        .and_then(|id| ws.projects.iter().find(|p| p.id == id))
        .map(|p| p.name.clone());
    task.area_name = area
        .as_deref()
        .and_then(|id| ws.areas.iter().find(|a| a.id == id))
        .map(|a| a.name.clone());
    task.project_id = project;
    task.area_id = area;
    if matches!(target, LocationTarget::Inbox) {
        gtd::apply_status(&mut task, GtdStatus::Inbox);
    }
    ws.tasks.push(task.clone());
    changes.added_tasks.push(task.clone());

    // 2. Headers go outright (a header is never a subtask).
    let headers: Vec<String> = ws
        .tasks
        .iter()
        .filter(|t| in_project(t) && t.is_header())
        .map(|t| t.id.clone())
        .collect();
    for id in &headers {
        changes.merge(super::delete_header(&mut ws.tasks, id));
    }

    // 3. Live tasks in pre-order, all one level under the new task. Former
    //    subtasks are written before their old parents: a row that still has
    //    children cannot nest.
    let preorder = preorder_ids(&ws.tasks, project_id);
    let ranks = service::ranks_for_slot(
        &rank_rows(ws.tasks.iter()),
        &Slot::NestAppend {
            parent_id: ids.new_id.clone(),
        },
        preorder.len(),
        &preorder,
    );
    let ranked: Vec<(String, String)> = preorder.into_iter().zip(ranks).collect();
    let (former_subtasks, former_roots): (Vec<_>, Vec<_>) =
        ranked.into_iter().partition(|(id, _)| {
            ws.tasks
                .iter()
                .find(|t| &t.id == id)
                .is_some_and(|t| t.parent_id.is_some())
        });
    for (id, rank) in former_subtasks.into_iter().chain(former_roots) {
        if let Some(row) = ws.tasks.iter_mut().find(|t| t.id == id) {
            row.parent_id = Some(task.id.clone());
            row.project_id.clone_from(&task.project_id);
            row.project_name.clone_from(&task.project_name);
            row.area_id.clone_from(&task.area_id);
            row.area_name.clone_from(&task.area_name);
            row.order = Some(rank);
            row.is_trashed = false;
            row.updated_at = Some(now.to_string());
            changes.record_task(row);
        }
    }

    // 4. Plans holding the project hold the task instead.
    swap_plan_member(
        ws,
        &mut changes,
        project_id,
        &ids.new_id,
        Member::ProjectToTask,
        now,
    );

    // 5. The project to Trash; it holds no live tasks any more.
    changes.merge(super::trash_project(
        &mut ws.projects,
        &mut ws.tasks,
        project_id,
        super::DeleteProjectMode::Cascade,
        &ids.batch_id,
        now,
    ));
    Ok(changes)
}

/// The project's live, non-header tasks: each root (rank order) followed by
/// its subtasks (rank order). A subtask whose parent is not in the project
/// counts as a root.
fn preorder_ids(tasks: &[Task], project_id: &str) -> Vec<String> {
    let live =
        |t: &&Task| t.project_id.as_deref() == Some(project_id) && !t.is_trashed && !t.is_header();
    let mut members: Vec<&Task> = tasks.iter().filter(live).collect();
    members.sort_by(|a, b| compare_by_rank(*a, *b));
    let is_member = |id: &str| members.iter().any(|m| m.id == id);
    let mut out = Vec::with_capacity(members.len());
    for root in members
        .iter()
        .filter(|t| t.parent_id.as_deref().is_none_or(|p| !is_member(p)))
    {
        out.push(root.id.clone());
        out.extend(
            members
                .iter()
                .filter(|t| t.parent_id.as_deref() == Some(root.id.as_str()))
                .map(|t| t.id.clone()),
        );
    }
    out
}

#[derive(Clone, Copy)]
enum Member {
    TaskToProject,
    ProjectToTask,
}

fn swap_plan_member(
    ws: &mut WorkspaceData,
    changes: &mut ChangeSet,
    from: &str,
    to: &str,
    direction: Member,
    now: &str,
) {
    for plan in &mut ws.plans {
        let (old, new) = match direction {
            Member::TaskToProject => (&mut plan.task_ids, &mut plan.project_ids),
            Member::ProjectToTask => (&mut plan.project_ids, &mut plan.task_ids),
        };
        if !old.iter().any(|id| id == from) {
            continue;
        }
        old.retain(|id| id != from);
        if !new.iter().any(|id| id == to) {
            new.push(to.to_string());
        }
        plan.updated_at = Some(now.to_string());
        changes.updated_plans.push(plan.clone());
    }
}

#[cfg(test)]
mod tests;
