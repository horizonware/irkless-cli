//! What is left of claimed data: the rows that never left this computer, and
//! of what those name only the rows that are left too, or in the account. The
//! server refuses a row that names one it doesn't have, each time it is sent.

use anyhow::Result;
use std::collections::HashSet;

use crate::core::gtd::{GtdStatus, apply_status, has_own_status};
use crate::models::{Area, Collection, Plan, Project, Tag, Task};
use crate::store::{Store, StoredEntity, WithSync};

/// The ids that may be named.
struct Kept {
    areas: HashSet<String>,
    projects: HashSet<String>,
    tags: HashSet<String>,
    tasks: HashSet<String>,
}

impl Store {
    /// Rows that name others are saved before those: should this stop half-way,
    /// what remains is still seen not to be the account's, or needs no more.
    /// `server` has the ids in the account. Returns how many headers had to go
    /// though they never left this computer.
    pub(super) fn keep_only_never_sent(&self, server: &HashSet<String>) -> Result<usize> {
        let _held = self.hold()?;
        self.store_forgotten_tags()?;
        let [mut areas, mut projects, mut tags] = [server.clone(), server.clone(), server.clone()];
        areas.extend(self.never_sent::<Area>()?.into_iter().map(|r| r.entity.id));
        projects.extend(
            self.never_sent::<Project>()?
                .into_iter()
                .map(|r| r.entity.id),
        );
        tags.extend(self.never_sent::<Tag>()?.into_iter().map(|r| r.entity.id));
        let mut kept = Kept {
            areas,
            projects,
            tags,
            tasks: HashSet::new(),
        };
        let mut tasks = self.never_sent::<Task>()?;
        let all = tasks.len();
        tasks.retain(|row| !kept.is_loose_header(&row.entity));
        let loose = all - tasks.len();
        kept.tasks = server.clone();
        kept.tasks
            .extend(tasks.into_iter().map(|row| row.entity.id));

        self.cut::<Plan>(|plan| {
            plan.task_ids.retain(|id| kept.tasks.contains(id));
            plan.project_ids.retain(|id| kept.projects.contains(id));
            true
        })?;
        self.cut::<Task>(|task| {
            kept.cut_task(task);
            kept.tasks.contains(&task.id)
        })?;
        self.cut::<Project>(|project| {
            if clear_unless(&mut project.area_id, &kept.areas) {
                project.area_name = None;
            }
            // Its source is gone, or was only ever here.
            project.copy_attachments_from = None;
            true
        })?;
        self.cut::<Tag>(|tag| {
            clear_unless(&mut tag.parent_id, &kept.tags);
            true
        })?;
        self.cut::<Collection>(|_| true)?;
        self.cut::<Area>(|_| true)?;
        Ok(loose)
    }

    fn never_sent<T: StoredEntity>(&self) -> Result<Vec<WithSync<T>>> {
        let mut rows = self.load::<T>()?;
        rows.retain(|row| row.sync.is_local_only());
        Ok(rows)
    }

    /// Keep the never-sent rows that `keep` keeps, as it leaves them.
    fn cut<T: StoredEntity>(&self, mut keep: impl FnMut(&mut T) -> bool) -> Result<()> {
        if self.load::<T>()?.is_empty() {
            return Ok(());
        }
        let mut rows = self.never_sent::<T>()?;
        rows.retain_mut(|row| keep(&mut row.entity));
        self.save(&rows)
    }
}

impl Kept {
    /// A divider whose section is gone: no list would show it.
    fn is_loose_header(&self, task: &Task) -> bool {
        let has = |id: &Option<String>, kept: &HashSet<String>| {
            id.as_ref().is_some_and(|id| kept.contains(id))
        };
        task.is_header()
            && !has(&task.project_id, &self.projects)
            && !has(&task.area_id, &self.areas)
    }

    /// A task that loses its place gets one where it can be seen.
    fn cut_task(&self, task: &mut Task) {
        task.tags.retain(|tag| self.tags.contains(&tag.id));
        for tag in &mut task.tags {
            clear_unless(&mut tag.parent_id, &self.tags);
        }
        task.subtasks.retain(|id| self.tasks.contains(id));
        task.copy_attachments_from = None;

        let project = clear_unless(&mut task.project_id, &self.projects);
        if project {
            task.project_name = None;
        }
        let area = clear_unless(&mut task.area_id, &self.areas);
        if area {
            task.area_name = None;
        }
        let parent = clear_unless(&mut task.parent_id, &self.tasks);
        // A step of a repeating task, hidden with it, is one no longer.
        if parent && task.recurrence.is_none() {
            task.is_template = false;
        }
        let placed = task.parent_id.is_some()
            || task.project_id.is_some()
            || task.area_id.is_some()
            || has_own_status(task);
        if (project || area || parent) && !placed {
            let status = if task.start_date.is_some() {
                GtdStatus::Anytime
            } else {
                GtdStatus::Inbox
            };
            apply_status(task, status);
        }
    }
}

/// Whether `id` named a row that isn't there any more. It is cleared then.
fn clear_unless(id: &mut Option<String>, kept: &HashSet<String>) -> bool {
    let gone = id.as_ref().is_some_and(|id| !kept.contains(id));
    if gone {
        *id = None;
    }
    gone
}

#[cfg(test)]
#[path = "cut_tests.rs"]
mod tests;
