//! Status-line feedback for mutations: what a handler reports, as data, and
//! the one table that turns it into the words the user sees. Raw error text
//! never reaches the status line; the detail goes to `irkless.log`.

use crate::core::recurrence::NOT_UNDOABLE;
use crate::core::status_groups::GroupMove;
use crate::undo::{Direction, ReplayNotes};

/// Status-line text for a local write that failed. Nothing was applied, so
/// it says so; the detail goes to the log file, not over the TUI.
pub(crate) const SAVE_FAILED: &str =
    "Couldn't save that change on this computer, so nothing changed (details in irkless.log)";

/// Status-line text when a tag saved but its copies on tasks didn't update.
pub(crate) const TAG_COPIES_FAILED: &str =
    "Saved the tag, but couldn't update it on its tasks on this computer (details in irkless.log)";

/// Status-line text for an undo/redo whose replay hit a failed write. Some
/// of it may have landed; the reloaded list shows exactly what did.
pub(crate) const UNDO_FAILED: &str = "Couldn't fully undo that on this computer; the list shows what was saved (details in irkless.log)";
pub(crate) const REDO_FAILED: &str = "Couldn't fully redo that on this computer; the list shows what was saved (details in irkless.log)";

/// What to do about [`Feedback::HistoryGivenUp`], while the window is open.
pub(crate) const TRY_AGAIN: &str = "; close it, then try again";

/// What a mutation tells the user on the status line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Feedback {
    /// A local write failed and nothing was applied.
    SaveFailed,
    /// The change landed only in part: some rows are no longer there.
    Gone(String),
    /// Another process keeps the profile's files to itself.
    FilesBusy,
    FilesLinked(crate::file_lock::Linked),
    /// Polished text produced by the domain layer (task-options follow-ups,
    /// plan writes, refusal reasons): shown as is.
    Notice(String),
    /// A task moved into another status group.
    GroupMoved(GroupMove),
    /// Rows moved to Trash.
    Trashed {
        tasks: usize,
        projects: usize,
    },
    /// Rows restored from Trash, plus each cascade correction.
    Restored {
        count: usize,
        notes: Vec<String>,
    },
    /// A header row deleted outright (spec *Deleting a header deletes it
    /// outright*).
    HeaderDeleted,
    ConvertedToProject,
    ConvertedToTask,
    /// A tag saved, but its copies on tasks didn't update locally.
    TagCopiesFailed,
    /// Only part of a quick-add batch could be saved.
    QuickAddPartial {
        saved: usize,
        total: usize,
    },
    DeletedPermanently,
    NotInTrash,
    EmptyTrashOffline,
    EmptyTrashFailed,
    TrashEmptied(usize),
    /// Attachment calls with no server (mock mode).
    AttachmentsOffline,
    Attached(String),
    AttachmentDeleted(String),
    /// Saved to this path, as shown to the user.
    AttachmentSaved(String),
    /// Not saved, and why.
    AttachmentNotSaved {
        name: String,
        why: String,
    },
    /// A preview 404'd and the server no longer lists the attachment.
    AttachmentRemovedElsewhere(String),
    /// A preview 404'd but the server still lists the attachment.
    AttachmentFileMissing(String),
    /// A preview 404'd and the server's list couldn't be read.
    AttachmentLoadFailed(String),
    /// A repeat rule saved; `shown` = the template read-back landed.
    RepeatSet {
        summary: String,
        shown: bool,
    },
    RepeatStopped,
    SeriesHasNoRule,
    NothingToUndo,
    NothingToRedo,
    /// `kept` = edited follow-ups the undo left in place.
    Undone {
        label: String,
        kept: usize,
        kept_tag: bool,
    },
    Redone(String),
    /// An undo (or redo) that waited too long for another process.
    HistoryGivenUp {
        undo: bool,
        label: String,
    },
    /// An undo or redo that brought a task back, but not a tag it had.
    ReplayedWithoutTag(String),
    /// A replay hit a failed write; the reloaded list shows what landed.
    UndoFailed,
    RedoFailed,
}

impl Feedback {
    /// An undo or redo of `label` that landed.
    pub(crate) fn replayed(dir: Direction, label: String, notes: &ReplayNotes) -> Self {
        let done = match dir {
            Direction::Undo => Self::Undone {
                label,
                kept: notes.kept,
                kept_tag: notes.kept_tag,
            },
            Direction::Redo => Self::Redone(label),
        };
        if notes.lost_tag {
            return Self::ReplayedWithoutTag(done.text());
        }
        done
    }

    /// The status-line words.
    pub(crate) fn text(&self) -> String {
        match self {
            Self::SaveFailed => SAVE_FAILED.to_string(),
            Self::FilesBusy => crate::file_lock::Busy.to_string(),
            Self::FilesLinked(linked) => linked.to_string(),
            Self::Notice(text) | Self::Gone(text) => text.clone(),
            Self::GroupMoved(target) => group_moved(target),
            Self::Trashed { tasks, projects } => trashed(*tasks, *projects),
            Self::Restored { count, notes } => restored(*count, notes),
            Self::HeaderDeleted => "Header deleted — Ctrl+Z to undo".to_string(),
            Self::ConvertedToProject => "Converted to project".to_string(),
            Self::ConvertedToTask => "Converted to task".to_string(),
            Self::TagCopiesFailed => TAG_COPIES_FAILED.to_string(),
            Self::QuickAddPartial { saved, total } => quick_add_partial(*saved, *total),
            Self::DeletedPermanently => "Deleted permanently".to_string(),
            Self::NotInTrash => "It is no longer in the Trash".to_string(),
            Self::EmptyTrashOffline => "Empty Trash needs a connection".to_string(),
            Self::EmptyTrashFailed => {
                "Couldn't empty Trash on the server. Try again (details in irkless.log)".to_string()
            }
            Self::TrashEmptied(n) => {
                format!("Trash emptied ({n} item{})", if *n == 1 { "" } else { "s" })
            }
            Self::AttachmentsOffline => {
                "Attachments need a connection — nothing was queued".to_string()
            }
            Self::Attached(name) => format!("Attached {name} — {NOT_UNDOABLE}"),
            Self::AttachmentDeleted(name) => format!("Deleted {name} — {NOT_UNDOABLE}"),
            // A narrow status line cuts the end: the outcome goes first.
            Self::AttachmentSaved(path) => format!("Saved: {path}"),
            Self::AttachmentNotSaved { name, why } => format!("Not saved: {why} ({name})"),
            Self::AttachmentRemovedElsewhere(name) => {
                format!("{name} was removed on another device — list updated")
            }
            Self::AttachmentFileMissing(name) => {
                format!("{name} is still attached, but the server can't find its file")
            }
            Self::AttachmentLoadFailed(name) => format!(
                "Couldn't load {name} — it may have been removed elsewhere; the next sync will tell"
            ),
            Self::RepeatSet {
                summary,
                shown: true,
            } => format!("Repeat set: {summary} — {NOT_UNDOABLE}"),
            Self::RepeatSet {
                summary,
                shown: false,
            } => format!(
                "Repeat set: {summary} — {NOT_UNDOABLE}; the rule shows after the next sync"
            ),
            Self::RepeatStopped => format!("Stopped repeating — {NOT_UNDOABLE}"),
            Self::SeriesHasNoRule => "That series has no rule".to_string(),
            Self::NothingToUndo => "Nothing to undo".to_string(),
            Self::NothingToRedo => "Nothing to redo".to_string(),
            Self::Undone {
                label,
                kept: 0,
                kept_tag: true,
            } => format!("Undo: {label} (kept the new tag: it is in use)"),
            Self::Undone { label, kept, .. } => match kept {
                0 => format!("Undo: {label}"),
                1 => format!("Undo: {label} (kept edited follow-up)"),
                n => format!("Undo: {label} (kept {n} edited follow-ups)"),
            },
            Self::ReplayedWithoutTag(done) => format!("{done} (without a tag that is gone)"),
            Self::Redone(label) => format!("Redo: {label}"),
            Self::HistoryGivenUp { undo, label } => {
                let what = if *undo { "undone" } else { "redone" };
                format!(
                    "Not {what}: {label}. Another irkless window or command is still sending \
                     that change and doesn't finish{TRY_AGAIN}"
                )
            }
            Self::UndoFailed => UNDO_FAILED.to_string(),
            Self::RedoFailed => REDO_FAILED.to_string(),
        }
    }
}

/// `Moved task to Active`, `Moved task to Someday`, `Scheduled task for Tue
/// 22 Sep`.
fn group_moved(target: &GroupMove) -> String {
    match target {
        GroupMove::Active => "Moved task to Active".to_string(),
        GroupMove::Someday => "Moved task to Someday".to_string(),
        GroupMove::Upcoming(date) => chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
            .map_or_else(
                |_| format!("Scheduled task for {date}"),
                |d| format!("Scheduled task for {}", d.format("%a %-d %b")),
            ),
    }
}

fn quick_add_partial(saved: usize, total: usize) -> String {
    if saved == total {
        // Every task landed; the plan link was what failed.
        format!(
            "Added {saved} {}, but couldn't add {} to this plan (details in irkless.log)",
            if saved == 1 { "task" } else { "tasks" },
            if saved == 1 { "it" } else { "them" },
        )
    } else {
        format!(
            "Added {saved} of {total} tasks; the rest couldn't be saved (details in irkless.log)"
        )
    }
}

fn trashed(tasks: usize, projects: usize) -> String {
    let mut parts = Vec::new();
    if projects > 0 {
        parts.push(format!(
            "{projects} project{}",
            if projects == 1 { "" } else { "s" }
        ));
    }
    if tasks > 0 {
        parts.push(format!("{tasks} task{}", if tasks == 1 { "" } else { "s" }));
    }
    format!("Moved {} to Trash", parts.join(" and "))
}

fn restored(count: usize, notes: &[String]) -> String {
    let mut msg = format!("Restored {count} item{}", if count == 1 { "" } else { "s" });
    if !notes.is_empty() {
        msg.push_str(" — ");
        msg.push_str(&notes.join("; "));
    }
    msg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_moves_confirm_with_the_target_or_the_date() {
        assert_eq!(
            Feedback::GroupMoved(GroupMove::Active).text(),
            "Moved task to Active"
        );
        assert_eq!(
            Feedback::GroupMoved(GroupMove::Someday).text(),
            "Moved task to Someday"
        );
        assert_eq!(
            Feedback::GroupMoved(GroupMove::Upcoming("2026-09-22".to_string())).text(),
            "Scheduled task for Tue 22 Sep"
        );
    }

    #[test]
    fn partial_quick_add_names_what_landed() {
        let p = |saved, total| Feedback::QuickAddPartial { saved, total }.text();
        assert_eq!(
            p(2, 5),
            "Added 2 of 5 tasks; the rest couldn't be saved (details in irkless.log)"
        );
        assert!(p(1, 1).starts_with("Added 1 task, but couldn't add it"));
    }

    #[test]
    fn trash_and_restore_counts() {
        let t = |tasks, projects| Feedback::Trashed { tasks, projects }.text();
        assert_eq!(t(1, 0), "Moved 1 task to Trash");
        assert_eq!(t(3, 1), "Moved 1 project and 3 tasks to Trash");
        let r = Feedback::Restored {
            count: 2,
            notes: vec!["moved to Inbox".into()],
        };
        assert_eq!(r.text(), "Restored 2 items — moved to Inbox");
    }
}
