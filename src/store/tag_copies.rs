//! The copies of tags that tasks carry, kept in line with the tags themselves.

use super::{Store, SyncState, WithSync, holds_edit};
use crate::models::{Tag, Task};
use anyhow::Result;
use std::collections::HashSet;

impl Store {
    /// Replace the tag copies embedded in tasks with the given authoritative
    /// tags (matched by id), without touching any sync metadata. Run after
    /// the server's tags were restored over a refused local edit.
    pub(crate) fn refresh_embedded_tags(&self, tags: &[Tag]) -> Result<()> {
        let mut tasks: Vec<WithSync<Task>> = self.load()?;
        let mut changed = false;
        for entry in &mut tasks {
            for slot in &mut entry.entity.tags {
                if let Some(server) = tags.iter().find(|t| t.id == slot.id)
                    && serde_json::to_value(&*slot)? != serde_json::to_value(server)?
                {
                    slot.clone_from(server);
                    changed = true;
                }
            }
        }
        if changed {
            self.save(&tasks)?;
        }
        Ok(())
    }

    /// Remove a tag from every task's embedded copies, without touching any
    /// sync metadata: the server drops the links itself when the tag is
    /// deleted, so no task push is wanted (task PUTs are whole-row writes).
    pub(crate) fn strip_embedded_tag(&self, tag_id: &str) -> Result<()> {
        self.strip_tags(|id| id == tag_id, false).map(|_| ())
    }

    /// Take a tag the server refused, and never had, off the tasks that carry
    /// it: they would be refused with it. The links go to the set-aside file
    /// like the tag did.
    pub(crate) fn strip_refused_tag(&self, tag_id: &str) -> Result<()> {
        self.strip_tags(|id| id == tag_id, true).map(|_| ())
    }

    /// After the server's full tag list was merged: take the tags that no
    /// longer exist off the tasks still to be pushed, which would be refused
    /// with them, and those with a delete still to be sent off every task.
    pub(crate) fn strip_gone_tags(&self) -> Result<()> {
        self.strip_deleted_tags()?;
        let tags: Vec<WithSync<Tag>> = self.load()?;
        let known: HashSet<String> = tags.into_iter().map(|t| t.entity.id).collect();
        let copied = self.strip_tags(|id| !known.contains(id), true)?;
        self.note_set_aside(copied);
        Ok(())
    }

    /// A pull brings tasks with tags whose delete is still to be sent: take
    /// them off again, and remember which, for [`Store::relink_tag`].
    pub(crate) fn strip_deleted_tags(&self) -> Result<()> {
        let mut tags: Vec<WithSync<Tag>> = self.load()?;
        if tags.iter().all(|t| t.sync.sync_state != SyncState::Deleted) {
            return Ok(());
        }
        let tasks: Vec<WithSync<Task>> = self.load()?;
        let mut deleted = HashSet::new();
        let mut found = false;
        for tag in &mut tags {
            if tag.sync.sync_state != SyncState::Deleted {
                continue;
            }
            for task in &tasks {
                if task.entity.tags.iter().any(|t| t.id == tag.entity.id) {
                    tag.sync.unlinked_tasks.push(task.entity.id.clone());
                    found = true;
                }
            }
            tag.sync.unlinked_tasks.sort();
            tag.sync.unlinked_tasks.dedup();
            deleted.insert(tag.entity.id.clone());
        }
        if !found {
            return Ok(());
        }
        self.save(&tags)?;
        self.strip_tags(|id| deleted.contains(id), false)
            .map(|_| ())
    }

    /// A deleted tag's row goes: keep what [`Store::relink_tag`] needs. The
    /// undo history lives no longer than this process either.
    pub(super) fn keep_unlinked(&self, tag_id: &str, tasks: Vec<String>) {
        if !tasks.is_empty()
            && let Ok(mut unlinked) = self.unlinked.lock()
        {
            unlinked.insert(tag_id.to_string(), tasks);
        }
    }

    /// The delete of a tag was undone: put it back on the tasks
    /// [`Store::strip_deleted_tags`] took it off. They are pushed again, since
    /// the delete may have reached the server.
    pub(crate) fn relink_tag(&self, tag_id: &str) -> Result<()> {
        let mut tags: Vec<WithSync<Tag>> = self.load()?;
        let Some(tag) = tags.iter_mut().find(|t| t.entity.id == tag_id) else {
            return Ok(());
        };
        let mut tasks = std::mem::take(&mut tag.sync.unlinked_tasks);
        if let Ok(mut unlinked) = self.unlinked.lock() {
            tasks.extend(unlinked.remove(tag_id).unwrap_or_default());
        }
        if tasks.is_empty() {
            return Ok(());
        }
        let tag = tag.entity.clone();
        for id in &tasks {
            self.update_entity::<Task>(id, |t| {
                if t.tags.iter().all(|g| g.id != tag.id) {
                    t.tags.push(tag.clone());
                }
            })?;
        }
        self.save(&tags)
    }

    /// Take the tags `gone` says are gone off the tasks, without touching any
    /// sync metadata. `unpushed_only`: just the tasks still to be pushed (a
    /// synced one is as the server has it), each copied to the set-aside file
    /// first, and left alone if it can't be. Returns how many were copied.
    fn strip_tags(&self, gone: impl Fn(&str) -> bool, unpushed_only: bool) -> Result<usize> {
        let mut tasks: Vec<WithSync<Task>> = self.load()?;
        let mut carriers: Vec<&mut WithSync<Task>> = tasks
            .iter_mut()
            .filter(|t| !unpushed_only || holds_edit(t))
            .filter(|t| t.entity.tags.iter().any(|g| gone(&g.id)))
            .collect();
        if carriers.is_empty() {
            return Ok(0);
        }
        if unpushed_only {
            let copies: Vec<WithSync<Task>> = carriers.iter().map(|t| (**t).clone()).collect();
            if !self.set_aside(&copies, "its tag is gone") {
                return Ok(0);
            }
        }
        let copied = if unpushed_only { carriers.len() } else { 0 };
        for task in &mut carriers {
            task.entity.tags.retain(|t| !gone(&t.id));
        }
        self.save(&tasks)?;
        Ok(copied)
    }
}
