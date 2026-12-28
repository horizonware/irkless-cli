//! What a mutation handler returns, and [`App::apply_outcome`]: the one place
//! a mutation's result changes `App`.
//!
//! A handler computes and writes; it reports the change that landed, the
//! undo record, feedback and UI effects as data. Applying them here keeps the
//! order fixed: nothing a failed write produced reaches the UI, and an undo
//! entry is recorded only for a change that landed.

use super::feedback::{Feedback, TRY_AGAIN};
use super::{App, PendingMutation};
use crate::core::attachments::AttachParent;
use crate::core::entity::EntityKind;
use crate::core::workspace::WorkspaceData;
use crate::models::{Attachment, Collection, Plan, Tag, Task};
use crate::undo::{Direction, UndoOp};
use std::time::{Duration, Instant};

/// What a handler may read: an owned snapshot of `App`, taken by dispatch
/// just before the handler runs. Handlers never see `App` itself.
#[derive(Debug, Clone, Default)]
pub(crate) struct MutationContext {
    /// The full cached workspace, trashed rows included.
    pub(crate) workspace: WorkspaceData,
    /// The area a new task without a project or area files into.
    pub(crate) focus_area: Option<String>,
    /// The plan whose view is showing (new tasks join it).
    pub(crate) current_plan: Option<Plan>,
    pub(crate) collections: Vec<Collection>,
}

/// The result of one mutation.
#[derive(Debug, Default)]
pub(crate) struct MutationOutcome {
    /// The change that landed; `None` = nothing was written.
    pub(crate) landed: Option<Landed>,
    /// Recorded only when `landed` is set.
    pub(crate) undo: Option<UndoRecord>,
    /// `None` leaves the status line as it is.
    pub(crate) feedback: Option<Feedback>,
    pub(crate) effects: Vec<UiEffect>,
    /// Undo/redo: move the entry between stacks. Set only when every write
    /// of its replay landed, so a failed replay can be retried.
    pub(crate) history: Option<HistoryStep>,
    /// The sync-race guard deferred an undo/redo: cool down, then retry.
    pub(crate) deferred: Option<Deferred>,
}

/// An undo/redo that fully replayed.
#[derive(Debug, Clone)]
pub(crate) struct HistoryStep {
    pub(crate) dir: Direction,
    /// The view whose stack the entry came from.
    pub(crate) view: String,
    /// The tags the undo took away with the entry that made them.
    pub(crate) undone_tags: Vec<Tag>,
}

/// An undo/redo to retry once the in-flight push has cleared.
#[derive(Debug, Clone)]
pub(crate) struct Deferred {
    pub(crate) retry_after: Duration,
    pub(crate) dir: Direction,
    /// It is another process that is pushing.
    pub(crate) elsewhere: bool,
}

/// A change that reached the store: the workspace to show.
#[derive(Debug)]
pub(crate) struct Landed {
    pub(crate) workspace: WorkspaceData,
    pub(crate) rebuild_sidebar: bool,
}

/// One undo entry, for the view current when it is applied.
#[derive(Debug)]
pub(crate) struct UndoRecord {
    pub(crate) label: String,
    pub(crate) ops: Vec<UndoOp>,
}

/// A UI change a mutation asks for, as data a test can assert on.
#[derive(Debug, Clone)]
pub(crate) enum UiEffect {
    /// An undo or redo was given up: those pressed right after it counted on
    /// it, and would now hit something else.
    DropNextHistory,
    /// Put the task-list cursor on this task.
    SelectTask(String),
    /// Drop every multi-select mark.
    ClearMarks,
    /// Rebuild the sidebar (a change outside the workspace, e.g. collections).
    RebuildSidebar,
    /// Insert or replace (by id) a cached collection.
    PutCollection(Collection),
    /// This cached collection is gone.
    ForgetCollection(String),
    /// Forget an area's sidebar collapse state (the area is gone).
    ForgetCollapsedArea(String),
    /// Drop undo entries touching these rows: they are gone for good, so
    /// no older entry may write one back.
    ForgetUndo(Vec<(EntityKind, String)>),
    /// The server stored this attachment on `parent`.
    CacheAttachmentAdded(AttachParent, Attachment),
    /// The attachment is gone from `parent`.
    CacheAttachmentRemoved(AttachParent, String),
    /// The server's copy of a repeat template.
    CacheTemplate(Box<Task>),
    /// The series was stopped: its template is gone.
    CacheSeriesStopped(String),
    /// Open the repeat editor on `template`'s rule, focused on `focus`.
    OpenRepeatEditor {
        focus: Box<Task>,
        template: Box<Task>,
    },
}

impl MutationOutcome {
    /// A local write failed: log the detail, tell the user in plain words,
    /// change nothing else.
    pub(crate) fn save_failed(e: &anyhow::Error) -> Self {
        log::error!("{e:#}");
        Self {
            feedback: Some(if e.downcast_ref::<crate::file_lock::Busy>().is_some() {
                Feedback::FilesBusy
            } else if let Some(linked) = e.downcast_ref::<crate::file_lock::Linked>() {
                Feedback::FilesLinked(linked.clone())
            } else {
                Feedback::SaveFailed
            }),
            ..Self::default()
        }
    }

    /// Nothing written; just these words on the status line.
    pub(crate) fn notice(text: impl Into<String>) -> Self {
        Self {
            feedback: Some(Feedback::Notice(text.into())),
            ..Self::default()
        }
    }

    /// Say how it went, unless there is something the user must know instead.
    pub(crate) fn say(&mut self, feedback: Feedback) {
        if !matches!(self.feedback, Some(Feedback::Gone(_))) {
            self.feedback = Some(feedback);
        }
    }

    /// Whether a local write failed (callers skip their success feedback).
    pub(crate) fn is_failure(&self) -> bool {
        matches!(
            self.feedback,
            Some(Feedback::SaveFailed | Feedback::FilesBusy | Feedback::FilesLinked(_))
        )
    }
}

impl App {
    /// The snapshot a handler computes against.
    pub(crate) fn mutation_context(&self) -> MutationContext {
        MutationContext {
            workspace: self.data.full_workspace(),
            focus_area: self.focus_creation_area(),
            current_plan: self.current_plan().cloned(),
            collections: self.data.collections.clone(),
        }
    }

    /// Apply a mutation's outcome: undo record and workspace (only if the
    /// change landed), sidebar, feedback, then effects.
    pub(crate) fn apply_outcome(&mut self, outcome: MutationOutcome) {
        let MutationOutcome {
            landed,
            undo,
            feedback,
            effects,
            history,
            deferred,
        } = outcome;
        // What was selected may be the row that is gone.
        let place = matches!(feedback, Some(Feedback::Gone(_))).then(|| self.place());
        if let Some(Landed {
            workspace,
            rebuild_sidebar,
        }) = landed
        {
            if let Some(UndoRecord { label, ops }) = undo {
                let view = self.current_view_key();
                self.undo.history.record(view, label, ops);
            }
            self.apply_workspace(workspace);
            if rebuild_sidebar {
                self.rebuild_sidebar();
            }
        }
        self.undo.history.forget_undone_tags(&self.data.tags);
        if let Some(HistoryStep {
            dir,
            view,
            undone_tags,
        }) = history
        {
            self.undo.history.note_undone_tags(undone_tags);
            match dir {
                Direction::Undo => self.undo.history.commit_undo(&view),
                Direction::Redo => self.undo.history.commit_redo(&view),
            };
        }
        if let Some(feedback) = feedback {
            self.undo.feedback = Some(feedback.text());
        }
        for effect in effects {
            match effect {
                UiEffect::SelectTask(id) => self.select_task_row(Some(&id)),
                UiEffect::DropNextHistory => {
                    self.pending_mutations.drop_next_history();
                    // The message goes with the window.
                    if self.loop_flags.should_quit
                        && let Some(said) = &self.undo.feedback
                    {
                        let note = said.trim_end_matches(TRY_AGAIN).to_string();
                        self.attach.exit_notes.push(note);
                    }
                }
                UiEffect::ClearMarks => self.marks.clear(),
                UiEffect::RebuildSidebar => self.rebuild_sidebar(),
                UiEffect::ForgetCollapsedArea(id) => {
                    self.sidebar.collapsed_areas.remove(&id);
                }
                UiEffect::ForgetCollection(id) => {
                    self.data.collections.retain(|c| c.id != id);
                    self.rebuild_sidebar();
                }
                UiEffect::ForgetUndo(gone) => self.undo.history.forget_entities(&gone),
                UiEffect::CacheAttachmentAdded(parent, attachment) => {
                    self.cache_attachment_added(&parent, attachment);
                }
                UiEffect::CacheAttachmentRemoved(parent, id) => {
                    self.cache_attachment_removed(&parent, &id);
                }
                UiEffect::CacheTemplate(template) => self.cache_template(*template),
                UiEffect::CacheSeriesStopped(id) => self.cache_series_stopped(&id),
                UiEffect::OpenRepeatEditor { focus, template } => {
                    self.show_repeat_form(&focus, &template, false);
                }
                UiEffect::PutCollection(collection) => {
                    match self
                        .data
                        .collections
                        .iter_mut()
                        .find(|c| c.id == collection.id)
                    {
                        Some(slot) => *slot = collection,
                        None => self.data.collections.push(collection),
                    }
                }
            }
        }
        if let Some(place) = place {
            self.return_to(&place);
        }
        if let Some(deferred) = deferred {
            self.defer(deferred);
        }
    }

    /// Undo/redo deferred by the sync-race guard: re-arm it at the front of
    /// the queue behind a short cooldown.
    fn defer(&mut self, deferred: Deferred) {
        let Deferred {
            retry_after,
            dir,
            elsewhere,
        } = deferred;
        if elsewhere {
            self.undo.elsewhere.note(Instant::now());
        }
        self.undo.cooldown_until = Some(Instant::now() + retry_after);
        self.undo.feedback = Some(match dir {
            Direction::Undo => "Undoing once a change has been sent…".to_string(),
            Direction::Redo => "Redoing once a change has been sent…".to_string(),
        });
        self.requeue_mutation_front(match dir {
            Direction::Undo => PendingMutation::Undo,
            Direction::Redo => PendingMutation::Redo,
        });
    }

    /// Replace the cached entities with `workspace`.
    pub(crate) fn apply_workspace(&mut self, workspace: WorkspaceData) {
        self.data.areas = workspace.areas;
        self.replace_projects(workspace.projects);
        self.data.tags = workspace.tags;
        self.data.plans = workspace.plans;
        self.remember_slot_plan();
        // Tasks last: departure reasons resolve project/area names from the app.
        self.replace_tasks(workspace.tasks);
    }
}

#[cfg(test)]
mod tests;
