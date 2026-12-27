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
        self.strip_tags(|id| id == tag_id, false)
    }

    /// Take a tag the server refused, and never had, off the tasks that carry
    /// it: they would be refused with it. The links go to the set-aside file
    /// like the tag did.
    pub(crate) fn strip_refused_tag(&self, tag_id: &str) -> Result<()> {
        self.strip_tags(|id| id == tag_id, true)
    }

    /// After the server's full tag list was merged: take the tags that no
    /// longer exist off the tasks still to be pushed, which would be refused
    /// with them, and those with a delete still to be sent off every task.
    pub(crate) fn strip_gone_tags(&self) -> Result<()> {
        self.strip_deleted_tags()?;
        let known = self.tag_ids(|_| true)?;
        self.strip_tags(|id| !known.contains(id), true)
    }

    /// A pull brings tasks with tags whose delete is still to be sent: take
    /// them off again.
    pub(crate) fn strip_deleted_tags(&self) -> Result<()> {
        let deleted = self.tag_ids(|state| *state == SyncState::Deleted)?;
        if deleted.is_empty() {
            return Ok(());
        }
        self.strip_tags(|id| deleted.contains(id), false)
    }

    fn tag_ids(&self, wanted: impl Fn(&SyncState) -> bool) -> Result<HashSet<String>> {
        let tags: Vec<WithSync<Tag>> = self.load()?;
        Ok(tags
            .into_iter()
            .filter(|t| wanted(&t.sync.sync_state))
            .map(|t| t.entity.id)
            .collect())
    }

    /// Take the tags `gone` says are gone off the tasks, without touching any
    /// sync metadata. `unpushed_only`: just the tasks still to be pushed (a
    /// synced one is as the server has it), each copied to the set-aside file
    /// first, and left alone if it can't be.
    fn strip_tags(&self, gone: impl Fn(&str) -> bool, unpushed_only: bool) -> Result<()> {
        let mut tasks: Vec<WithSync<Task>> = self.load()?;
        let mut carriers: Vec<&mut WithSync<Task>> = tasks
            .iter_mut()
            .filter(|t| !unpushed_only || holds_edit(t))
            .filter(|t| t.entity.tags.iter().any(|g| gone(&g.id)))
            .collect();
        if carriers.is_empty() {
            return Ok(());
        }
        if unpushed_only {
            let copies: Vec<WithSync<Task>> = carriers.iter().map(|t| (**t).clone()).collect();
            if !self.set_aside(&copies, "its tag is gone") {
                return Ok(());
            }
        }
        for task in &mut carriers {
            task.entity.tags.retain(|t| !gone(&t.id));
        }
        self.save(&tasks)
    }
}
