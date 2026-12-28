//! Undo/redo history for the TUI, mirroring the frontend system.
//!
//! Per-view dual LIFO stacks of [`UndoEntry`]. Each entry holds one or more
//! delta [`UndoOp`]s carrying typed entity snapshots sufficient to reverse and
//! re-apply a single logical user action. Recording happens at the mutation
//! sink (one [`ChangeSet`](crate::core::commands::ChangeSet) / handler call =
//! one entry, so cascades and bulk cleanup are atomic). Replay only mutates
//! the local store and marks entities tainted; the existing background sync
//! pushes the change. History is in-memory only.

use std::collections::HashMap;

mod replayed_tags;
pub(crate) use replayed_tags::{ReplayedTags, remade_ids};

use crate::core::entity::EntityKind;
use crate::core::workspace::{WorkspaceData, WorkspaceKinds};
use crate::models::{Area, Plan, Project, Tag, Task};

/// Default undo depth per view when config does not specify one.
pub(crate) const DEFAULT_MAX_STEPS: usize = 10;
/// Hard bounds the configured depth is clamped to.
pub(crate) const MIN_MAX_STEPS: usize = 1;
pub(crate) const MAX_MAX_STEPS: usize = 20;

/// A typed, full snapshot of one entity at a point in time.
#[derive(Debug, Clone)]
pub(crate) enum EntitySnapshot {
    Task(Box<Task>),
    Project(Box<Project>),
    Area(Box<Area>),
    Tag(Box<Tag>),
    Plan(Box<Plan>),
}

impl EntitySnapshot {
    pub(crate) const fn kind(&self) -> EntityKind {
        match self {
            Self::Task(_) => EntityKind::Tasks,
            Self::Project(_) => EntityKind::Projects,
            Self::Area(_) => EntityKind::Areas,
            Self::Tag(_) => EntityKind::Tags,
            Self::Plan(_) => EntityKind::Plans,
        }
    }

    pub(crate) fn id(&self) -> &str {
        match self {
            Self::Task(t) => &t.id,
            Self::Project(p) => &p.id,
            Self::Area(a) => &a.id,
            Self::Tag(t) => &t.id,
            Self::Plan(p) => &p.id,
        }
    }
}

/// One reversible operation. `before`/`after` are full entity snapshots so
/// undo and redo are symmetric and order is restored exactly.
#[derive(Debug, Clone)]
pub(crate) enum UndoOp {
    Create {
        after: EntitySnapshot,
    },
    Update {
        before: EntitySnapshot,
        after: EntitySnapshot,
    },
    Delete {
        before: EntitySnapshot,
    },
    /// A pure positional change of one or more sibling entities (`LexoRank`
    /// `order`). Behaviourally equivalent to a batch of `Update`s but kept
    /// distinct so the label and intent are clear.
    Reorder {
        before: Vec<EntitySnapshot>,
        after: Vec<EntitySnapshot>,
    },
    /// The tasks that carried a tag when it was deleted (recorded beside its
    /// `Delete`). The delete itself never pushes tasks (the server drops the
    /// links); undo must, because only a task PUT carrying `tagIds` restores
    /// the links server-side. So undo re-adds the tag to exactly these tasks
    /// and marks exactly these for push; redo strips it again, quietly.
    TagLinks {
        tag: Box<Tag>,
        task_ids: Vec<String>,
    },
}

/// One logical user action: a label, the view it happened in, and its ops.
#[derive(Debug, Clone)]
pub(crate) struct UndoEntry {
    pub label: String,
    pub ops: Vec<UndoOp>,
    /// Monotonic sequence for deterministic cross-view fallback ordering.
    pub seq: u64,
}

#[derive(Debug, Default, Clone)]
struct Stacks {
    undo: Vec<UndoEntry>,
    redo: Vec<UndoEntry>,
}

/// Per-view dual LIFO stacks with FIFO eviction at `max_per_view`.
#[derive(Debug, Clone)]
pub(crate) struct UndoHistory {
    stacks: HashMap<String, Stacks>,
    max_per_view: usize,
    seq: u64,
    /// The tags an undo took away with the entry that made them, as they were
    /// then. Only these may be made again by another entry that has them.
    undone_tags: Vec<Tag>,
}

impl Default for UndoHistory {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_STEPS)
    }
}

impl UndoHistory {
    /// Create a history clamping `max` to `[MIN_MAX_STEPS, MAX_MAX_STEPS]`.
    pub(crate) fn new(max: usize) -> Self {
        Self {
            stacks: HashMap::new(),
            max_per_view: max.clamp(MIN_MAX_STEPS, MAX_MAX_STEPS),
            seq: 0,
            undone_tags: Vec::new(),
        }
    }

    #[cfg(test)]
    pub(crate) const fn max_per_view(&self) -> usize {
        self.max_per_view
    }

    /// Clear every stack (tests; a session starts with a fresh history).
    #[cfg(test)]
    pub(crate) fn clear(&mut self) {
        self.stacks.clear();
    }

    /// Drop every undo/redo entry that references one of `ids` — used after a
    /// permanent delete or Empty Trash, when the server has irreversibly
    /// removed the rows and replaying an older entry would PUT one back.
    pub(crate) fn forget_entities(&mut self, ids: &[(EntityKind, String)]) {
        if ids.is_empty() {
            return;
        }
        let touches = |entry: &UndoEntry| {
            referenced_ids(entry)
                .iter()
                .any(|r| ids.iter().any(|d| d == r))
        };
        for stack in self.stacks.values_mut() {
            stack.undo.retain(|e| !touches(e));
            stack.redo.retain(|e| !touches(e));
        }
        self.stacks
            .retain(|_, s| !(s.undo.is_empty() && s.redo.is_empty()));
    }

    /// Record a new entry. Empty op lists are ignored (no-op group). Pushing
    /// into a view clears that view's redo stack and FIFO-evicts the oldest
    /// undo entry when the view exceeds `max_per_view`.
    pub(crate) fn record(
        &mut self,
        view_key: impl Into<String>,
        label: impl Into<String>,
        ops: Vec<UndoOp>,
    ) {
        if ops.is_empty() {
            return;
        }
        let view_key = view_key.into();
        self.seq += 1;
        let entry = UndoEntry {
            label: label.into(),
            ops,
            seq: self.seq,
        };
        let stack = self.stacks.entry(view_key).or_default();
        stack.redo.clear();
        stack.undo.push(entry);
        if stack.undo.len() > self.max_per_view {
            stack.undo.remove(0);
        }
    }

    /// Resolve which view an undo should target: the current view if it has
    /// history, otherwise the globally most-recent entry (cross-view
    /// fallback).
    pub(crate) fn resolve_undo_view(&self, current: &str) -> Option<String> {
        if self.stacks.get(current).is_some_and(|s| !s.undo.is_empty()) {
            return Some(current.to_string());
        }
        self.stacks
            .iter()
            .filter_map(|(k, s)| s.undo.last().map(|e| (k.clone(), e.seq)))
            .max_by_key(|(_, seq)| *seq)
            .map(|(k, _)| k)
    }

    /// Symmetric resolution for redo.
    pub(crate) fn resolve_redo_view(&self, current: &str) -> Option<String> {
        if self.stacks.get(current).is_some_and(|s| !s.redo.is_empty()) {
            return Some(current.to_string());
        }
        self.stacks
            .iter()
            .filter_map(|(k, s)| s.redo.last().map(|e| (k.clone(), e.seq)))
            .max_by_key(|(_, seq)| *seq)
            .map(|(k, _)| k)
    }

    pub(crate) fn peek_undo(&self, view: &str) -> Option<&UndoEntry> {
        self.stacks.get(view).and_then(|s| s.undo.last())
    }

    pub(crate) fn peek_redo(&self, view: &str) -> Option<&UndoEntry> {
        self.stacks.get(view).and_then(|s| s.redo.last())
    }

    pub(crate) fn undone_tags(&self) -> &[Tag] {
        &self.undone_tags
    }

    pub(crate) fn note_undone_tags(&mut self, tags: Vec<Tag>) {
        self.undone_tags.extend(tags);
    }

    /// Those there are again: what becomes of them now is not undo's doing.
    pub(crate) fn forget_undone_tags(&mut self, there: &[Tag]) {
        self.undone_tags
            .retain(|tag| there.iter().all(|t| t.id != tag.id));
    }

    /// Pop the top undo entry for `view` and move it onto that view's redo
    /// stack. Call only after any sync-race guard has cleared.
    pub(crate) fn commit_undo(&mut self, view: &str) -> Option<UndoEntry> {
        let stack = self.stacks.get_mut(view)?;
        let entry = stack.undo.pop()?;
        stack.redo.push(entry.clone());
        Some(entry)
    }

    /// Pop the top redo entry for `view` and move it back onto undo.
    pub(crate) fn commit_redo(&mut self, view: &str) -> Option<UndoEntry> {
        let stack = self.stacks.get_mut(view)?;
        let entry = stack.redo.pop()?;
        stack.undo.push(entry.clone());
        Some(entry)
    }
}

// ---------------------------------------------------------------------------
// Recording: diff a pre-mutation workspace against a ChangeSet into UndoOps
// ---------------------------------------------------------------------------

use crate::core::commands::ChangeSet;

fn find_task<'a>(ws: &'a WorkspaceData, id: &str) -> Option<&'a Task> {
    ws.tasks.iter().find(|t| t.id == id)
}
fn find_project<'a>(ws: &'a WorkspaceData, id: &str) -> Option<&'a Project> {
    ws.projects.iter().find(|p| p.id == id)
}
fn find_area<'a>(ws: &'a WorkspaceData, id: &str) -> Option<&'a Area> {
    ws.areas.iter().find(|a| a.id == id)
}
fn find_plan<'a>(ws: &'a WorkspaceData, id: &str) -> Option<&'a Plan> {
    ws.plans.iter().find(|p| p.id == id)
}
fn find_tag<'a>(ws: &'a WorkspaceData, id: &str) -> Option<&'a Tag> {
    ws.tags.iter().find(|t| t.id == id)
}

/// The entity kinds `ops_from_changeset` reads from `before` for `changes`
/// — the only files the store must load for its pre-image. Keep in step with
/// every `before` lookup below: updates and deletes per kind, plus the tasks
/// a deleted tag was linked to.
pub(crate) const fn preimage_kinds(changes: &ChangeSet) -> WorkspaceKinds {
    WorkspaceKinds {
        tasks: !changes.updated_tasks.is_empty()
            || !changes.deleted_task_ids.is_empty()
            || !changes.deleted_tag_ids.is_empty(),
        projects: !changes.updated_projects.is_empty() || !changes.deleted_project_ids.is_empty(),
        areas: !changes.updated_areas.is_empty() || !changes.deleted_area_ids.is_empty(),
        tags: !changes.updated_tags.is_empty() || !changes.deleted_tag_ids.is_empty(),
        plans: !changes.updated_plans.is_empty(),
    }
}

/// Build undo ops from the entities a [`ChangeSet`] touched, using `before`
/// (the workspace state captured immediately *before* the mutation) for the
/// pre-images of updates and deletes.
///
/// When `is_reorder` is true the affected updates are bundled into a single
/// [`UndoOp::Reorder`]; otherwise each entity yields its own
/// Create/Update/Delete op.
pub(crate) fn ops_from_changeset(
    before: &WorkspaceData,
    changes: &ChangeSet,
    is_reorder: bool,
) -> Vec<UndoOp> {
    let mut ops = Vec::new();

    // Creates
    for t in &changes.added_tasks {
        ops.push(UndoOp::Create {
            after: EntitySnapshot::Task(Box::new(t.clone())),
        });
    }
    for p in &changes.added_projects {
        ops.push(UndoOp::Create {
            after: EntitySnapshot::Project(Box::new(p.clone())),
        });
    }
    for a in &changes.added_areas {
        ops.push(UndoOp::Create {
            after: EntitySnapshot::Area(Box::new(a.clone())),
        });
    }
    for t in &changes.added_tags {
        ops.push(UndoOp::Create {
            after: EntitySnapshot::Tag(Box::new(t.clone())),
        });
    }
    for p in &changes.added_plans {
        ops.push(UndoOp::Create {
            after: EntitySnapshot::Plan(Box::new(p.clone())),
        });
    }

    // Updates — either one bundled Reorder or individual Updates.
    let mut reorder_before = Vec::new();
    let mut reorder_after = Vec::new();
    macro_rules! upd {
        ($items:expr, $finder:ident, $variant:ident) => {
            for e in $items {
                let after = EntitySnapshot::$variant(Box::new(e.clone()));
                let before_snap =
                    $finder(before, &e.id).map(|b| EntitySnapshot::$variant(Box::new(b.clone())));
                match before_snap {
                    Some(b) if is_reorder => {
                        reorder_before.push(b);
                        reorder_after.push(after);
                    }
                    Some(b) => ops.push(UndoOp::Update { before: b, after }),
                    // No pre-image: behave like a create so undo removes it.
                    None => ops.push(UndoOp::Create { after }),
                }
            }
        };
    }
    upd!(&changes.updated_tasks, find_task, Task);
    // An options edit undone must send the old options back: the payload
    // carries `options` only while the row is marked edited.
    for op in &mut ops {
        if let UndoOp::Update {
            before: EntitySnapshot::Task(b),
            after: EntitySnapshot::Task(a),
        } = op
            && b.options != a.options
        {
            b.options_edited = true;
        }
    }
    upd!(&changes.updated_projects, find_project, Project);
    // Same for project fields sent only when edited: replaying `before` must
    // send each field the edit changed.
    for op in &mut ops {
        if let UndoOp::Update {
            before: EntitySnapshot::Project(b),
            after: EntitySnapshot::Project(a),
        } = op
        {
            let changed = b.clone();
            b.edits.mark_changed(&changed, a);
        }
    }
    upd!(&changes.updated_areas, find_area, Area);
    upd!(&changes.updated_tags, find_tag, Tag);
    upd!(&changes.updated_plans, find_plan, Plan);
    if !reorder_before.is_empty() {
        ops.push(UndoOp::Reorder {
            before: reorder_before,
            after: reorder_after,
        });
    }

    // Deletes — pre-image required to resurrect.
    for id in &changes.deleted_task_ids {
        if let Some(b) = find_task(before, id) {
            ops.push(UndoOp::Delete {
                before: EntitySnapshot::Task(Box::new(b.clone())),
            });
        }
    }
    for id in &changes.deleted_project_ids {
        if let Some(b) = find_project(before, id) {
            ops.push(UndoOp::Delete {
                before: EntitySnapshot::Project(Box::new(b.clone())),
            });
        }
    }
    for id in &changes.deleted_area_ids {
        if let Some(b) = find_area(before, id) {
            ops.push(UndoOp::Delete {
                before: EntitySnapshot::Area(Box::new(b.clone())),
            });
        }
    }
    for id in &changes.deleted_tag_ids {
        if let Some(b) = find_tag(before, id) {
            ops.push(UndoOp::Delete {
                before: EntitySnapshot::Tag(Box::new(b.clone())),
            });
            let task_ids: Vec<String> = before
                .tasks
                .iter()
                .filter(|t| t.tags.iter().any(|g| g.id == *id))
                .map(|t| t.id.clone())
                .collect();
            if !task_ids.is_empty() {
                ops.push(UndoOp::TagLinks {
                    tag: Box::new(b.clone()),
                    task_ids,
                });
            }
        }
    }

    ops
}

// ---------------------------------------------------------------------------
// In-memory replay (used by the mock handler and unit tests)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    Undo,
    Redo,
}

fn ws_put(ws: &mut WorkspaceData, snap: &EntitySnapshot) {
    match snap {
        EntitySnapshot::Task(t) => {
            if let Some(slot) = ws.tasks.iter_mut().find(|x| x.id == t.id) {
                *slot = (**t).clone();
            } else {
                ws.tasks.push((**t).clone());
            }
        }
        EntitySnapshot::Project(p) => {
            if let Some(slot) = ws.projects.iter_mut().find(|x| x.id == p.id) {
                *slot = (**p).clone();
            } else {
                ws.projects.push((**p).clone());
            }
        }
        EntitySnapshot::Area(a) => {
            if let Some(slot) = ws.areas.iter_mut().find(|x| x.id == a.id) {
                *slot = (**a).clone();
            } else {
                ws.areas.push((**a).clone());
            }
        }
        EntitySnapshot::Tag(t) => {
            if let Some(slot) = ws.tags.iter_mut().find(|x| x.id == t.id) {
                *slot = (**t).clone();
            } else {
                ws.tags.push((**t).clone());
            }
        }
        EntitySnapshot::Plan(p) => {
            if let Some(slot) = ws.plans.iter_mut().find(|x| x.id == p.id) {
                *slot = (**p).clone();
            } else {
                ws.plans.push((**p).clone());
            }
        }
    }
}

fn ws_remove(ws: &mut WorkspaceData, snap: &EntitySnapshot) {
    let id = snap.id();
    match snap.kind() {
        EntityKind::Tasks => ws.tasks.retain(|x| x.id != id),
        EntityKind::Projects => ws.projects.retain(|x| x.id != id),
        EntityKind::Areas => ws.areas.retain(|x| x.id != id),
        EntityKind::Tags => ws.tags.retain(|x| x.id != id),
        // EntitySnapshot never carries collections (no undo support).
        EntityKind::Plans => ws.plans.retain(|x| x.id != id),
        EntityKind::Collections => {}
    }
}

/// Whether a tag is on a task or has tags under it. Undoing its creation
/// keeps it then: the tasks and tags the entry made are gone by that time, so
/// something else has come to use it.
pub(crate) fn is_tag_in_use(ws: &WorkspaceData, id: &str) -> bool {
    let is_carried = |task: &Task| task.tags.iter().any(|tag| tag.id == id);
    let is_under = |tag: &Tag| tag.parent_id.as_deref() == Some(id);
    ws.tasks.iter().any(is_carried) || ws.tags.iter().any(is_under)
}

/// The tag that `op` made.
pub(crate) const fn created_tag(op: &UndoOp) -> Option<&Tag> {
    match op {
        UndoOp::Create {
            after: EntitySnapshot::Tag(tag),
        } => Some(tag),
        _ => None,
    }
}

/// What there is to say about a replay, and to remember.
#[derive(Debug, Default)]
pub(crate) struct ReplayNotes {
    /// Follow-ups an undo kept, since they were edited after their creation.
    pub(crate) kept: usize,
    /// A created tag stays, since something else uses it by now.
    pub(crate) kept_tag: bool,
    /// A task came back without a tag that is gone.
    pub(crate) lost_tag: bool,
    /// The tags taken away with the entry that made them.
    pub(crate) undone_tags: Vec<Tag>,
}

/// Apply one entry's ops to an in-memory workspace. Undo reverses op order so
/// cascades restore parents before children; redo keeps original order.
/// `undone`: [`UndoHistory::undone_tags`].
pub(crate) fn apply_to_workspace(
    ws: &mut WorkspaceData,
    entry: &UndoEntry,
    dir: Direction,
    undone: &[Tag],
) -> ReplayNotes {
    let mut notes = ReplayNotes::default();
    let mut tags = ReplayedTags::new(ws.tags.clone(), undone);
    if dir == Direction::Redo {
        for tag in entry.ops.iter().filter_map(created_tag) {
            ws.tags.extend(tags.make_again(&tag.id));
        }
    }
    let mut put = |ws: &mut WorkspaceData, snap: &EntitySnapshot| {
        let (snap, made) = tags.settle(snap);
        ws.tags.extend(made);
        ws_put(ws, &snap);
        if let EntitySnapshot::Tag(tag) = &snap {
            tags.put(tag);
        }
    };
    let mut ops: Vec<&UndoOp> = entry.ops.iter().collect();
    if dir == Direction::Undo {
        ops.reverse();
    }
    for op in ops {
        if created_tag(op).is_some() {
            continue;
        }
        match (op, dir) {
            (UndoOp::Create { after }, Direction::Undo) => ws_remove(ws, after),
            (UndoOp::Create { after }, Direction::Redo) => put(ws, after),
            (UndoOp::Update { before, .. }, Direction::Undo) => put(ws, before),
            (UndoOp::Update { after, .. }, Direction::Redo) => put(ws, after),
            (UndoOp::Delete { before }, Direction::Undo) => put(ws, before),
            (UndoOp::Delete { before }, Direction::Redo) => ws_remove(ws, before),
            (UndoOp::Reorder { before, .. }, Direction::Undo) => {
                for s in before {
                    put(ws, s);
                }
            }
            (UndoOp::Reorder { after, .. }, Direction::Redo) => {
                for s in after {
                    put(ws, s);
                }
            }
            (UndoOp::TagLinks { tag, task_ids }, Direction::Undo) => {
                for task in ws.tasks.iter_mut().filter(|t| task_ids.contains(&t.id)) {
                    if task.tags.iter().all(|g| g.id != tag.id) {
                        task.tags.push((**tag).clone());
                    }
                }
            }
            (UndoOp::TagLinks { tag, .. }, Direction::Redo) => {
                for task in &mut ws.tasks {
                    task.tags.retain(|g| g.id != tag.id);
                }
            }
        }
    }
    if dir == Direction::Undo {
        for tag in entry.ops.iter().filter_map(created_tag) {
            if is_tag_in_use(ws, &tag.id) {
                notes.kept_tag = true;
            } else {
                notes
                    .undone_tags
                    .extend(ws.tags.extract_if(.., |t| t.id == tag.id));
            }
        }
    }
    notes.lost_tag = tags.has_lost_one;
    notes
}

/// Entity ids referenced by an entry, for the sync-race guard.
pub(crate) fn referenced_ids(entry: &UndoEntry) -> Vec<(EntityKind, String)> {
    let mut out = Vec::new();
    for op in &entry.ops {
        let snaps: Vec<&EntitySnapshot> = match op {
            UndoOp::Create { after } => vec![after],
            UndoOp::Update { before, after } => vec![before, after],
            UndoOp::Delete { before } => vec![before],
            UndoOp::Reorder { before, after } => before.iter().chain(after).collect(),
            UndoOp::TagLinks { task_ids, .. } => {
                out.extend(task_ids.iter().map(|id| (EntityKind::Tasks, id.clone())));
                continue;
            }
        };
        out.extend(snaps.iter().map(|s| (s.kind(), s.id().to_string())));
    }
    out
}

#[cfg(test)]
mod tests;
