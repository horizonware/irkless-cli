//! The tags of what a replay writes back. An entry has its tasks as they were,
//! with the tags of that time; one of those may be gone since, or have given
//! way to another of the same name. The server refuses a task with such a tag.

use super::{EntitySnapshot, UndoEntry, UndoOp};
use crate::core::commands::tag_named;
use crate::core::entity::EntityKind;
use crate::models::Tag;

/// The tags as a replay goes on.
pub(crate) struct ReplayedTags<'a> {
    tags: Vec<Tag>,
    /// Those an undo in this window took away with the entry that made them.
    undone: &'a [Tag],
    /// A task came back without one of its tags.
    pub(crate) has_lost_one: bool,
}

impl<'a> ReplayedTags<'a> {
    pub(crate) const fn new(tags: Vec<Tag>, undone: &'a [Tag]) -> Self {
        Self {
            tags,
            undone,
            has_lost_one: false,
        }
    }

    pub(crate) fn has(&self, id: &str) -> bool {
        self.tags.iter().any(|t| t.id == id)
    }

    /// The replay itself wrote or deleted a tag.
    pub(crate) fn put(&mut self, tag: &Tag) {
        self.remove(&tag.id);
        self.tags.push(tag.clone());
    }

    pub(crate) fn remove(&mut self, id: &str) {
        self.tags.retain(|t| t.id != id);
    }

    /// The tag to write if `id` is one that an undo here took away. Any other
    /// that is missing was deleted, maybe on another device: it stays gone.
    pub(crate) fn make_again(&mut self, id: &str) -> Option<Tag> {
        let mut tag = self.undone.iter().find(|t| t.id == id)?.clone();
        if self.has(id) || tag_named(&self.tags, &tag.name).is_some() {
            return None;
        }
        tag.parent_id = tag.parent_id.filter(|parent| self.has(parent));
        self.tags.push(tag.clone());
        Some(tag)
    }

    /// `snap` with only tags there are, and the tags to write before it.
    pub(crate) fn settle(&mut self, snap: &EntitySnapshot) -> (EntitySnapshot, Vec<Tag>) {
        let mut snap = snap.clone();
        let mut made = Vec::new();
        if let EntitySnapshot::Task(task) = &mut snap
            && task.tags.iter().any(|t| !self.has(&t.id))
        {
            for mut tag in std::mem::take(&mut task.tags) {
                if !self.has(&tag.id) {
                    if let Some(again) = self.make_again(&tag.id) {
                        made.push(again.clone());
                        tag = again;
                    } else if let Some(twin) = tag_named(&self.tags, &tag.name) {
                        tag = twin.clone();
                    } else {
                        self.has_lost_one = true;
                        continue;
                    }
                }
                if task.tags.iter().all(|t| t.id != tag.id) {
                    task.tags.push(tag);
                }
            }
        }
        (snap, made)
    }
}

/// The tags among `undone` that replaying `entry` may make again for its
/// tasks: more rows for the sync-race guard.
pub(crate) fn remade_ids(entry: &UndoEntry, undone: &[Tag]) -> Vec<(EntityKind, String)> {
    let snaps = entry.ops.iter().flat_map(|op| match op {
        UndoOp::Create { after: snap } | UndoOp::Delete { before: snap } => vec![snap],
        UndoOp::Update { before, after } => vec![before, after],
        UndoOp::Reorder { before, after } => before.iter().chain(after).collect(),
        UndoOp::TagLinks { .. } => Vec::new(),
    });
    snaps
        .filter_map(|snap| match snap {
            EntitySnapshot::Task(task) => Some(&task.tags),
            _ => None,
        })
        .flatten()
        .filter(|tag| undone.iter().any(|t| t.id == tag.id))
        .map(|tag| (EntityKind::Tags, tag.id.clone()))
        .collect()
}
