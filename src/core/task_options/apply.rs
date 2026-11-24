//! The completion post-step (design D1): runs after the subtask completion
//! mirror on every local mutation's `ChangeSet`, so every completion path —
//! toggle, click, multi-select, *complete all*, a mirror-completed parent —
//! fires exactly once, in the same undo entry and push batch.

use crate::core::commands::ChangeSet;
use crate::core::rank::Slot;
use crate::core::rank::service::ranks_for_slot;
use crate::core::rank::sets::to_rank_row;
use crate::core::workspace::WorkspaceData;
use crate::models::Task;

use super::{build_follow_up, is_unmodified, origin_of, parse_actions};

/// True when `task` was created by an `onComplete` action.
pub(crate) fn is_follow_up(task: &Task) -> bool {
    origin_of(task).is_some()
}

/// The content a user edits (D4 undo guard): sync metadata and `order` are
/// excluded — the server may re-rank a follow-up without it being "edited".
pub(crate) fn follow_up_content_eq(a: &Task, b: &Task) -> bool {
    let tag_ids = |t: &Task| t.tags.iter().map(|g| g.id.clone()).collect::<Vec<_>>();
    a.title == b.title
        && a.notes == b.notes
        && a.is_in_inbox == b.is_in_inbox
        && a.is_in_today == b.is_in_today
        && a.is_anytime == b.is_anytime
        && a.is_in_someday_maybe == b.is_in_someday_maybe
        && a.is_waiting_for == b.is_waiting_for
        && a.is_delegated == b.is_delegated
        && a.project_id == b.project_id
        && a.area_id == b.area_id
        && a.parent_id == b.parent_id
        && tag_ids(a) == tag_ids(b)
        && a.start_date == b.start_date
        && a.due_date == b.due_date
        && a.is_flagged == b.is_flagged
        && a.is_completed == b.is_completed
        && a.is_trashed == b.is_trashed
}

#[derive(Default)]
struct Tally {
    created: Vec<(String, &'static str)>,
    removed: Vec<String>,
    kept: Vec<String>,
}

impl Tally {
    /// D7: one message per mutation; `None` leaves the caller's own.
    fn feedback(&self) -> Option<String> {
        let created = match self.created.as_slice() {
            [] => None,
            [(title, list)] => Some(format!("Created \"{title}\" in {list}")),
            many => Some(format!("Created {} follow-up tasks", many.len())),
        };
        let removed = match (self.removed.as_slice(), self.kept.as_slice()) {
            ([], []) => None,
            ([], [title]) => Some(format!("Kept edited follow-up \"{title}\"")),
            ([], kept) => Some(format!("Kept {} edited follow-ups", kept.len())),
            ([title], kept) => Some(format!(
                "Removed follow-up \"{title}\"{}",
                kept_suffix(kept)
            )),
            (many, kept) => Some(format!(
                "Removed {} follow-ups{}",
                many.len(),
                kept_suffix(kept)
            )),
        };
        match (created, removed) {
            (Some(c), Some(r)) => Some(format!("{c}; {r}")),
            (c, r) => c.or(r),
        }
    }
}

fn kept_suffix(kept: &[String]) -> String {
    if kept.is_empty() {
        String::new()
    } else {
        format!(", kept {} edited", kept.len())
    }
}

/// Run `onComplete` for every completion transition in `changes`, judged
/// against `before` (the store's pre-image): false→true creates one
/// follow-up per `createTask` action; true→false trashes the source's live,
/// incomplete, unmodified follow-ups under one fresh batch id. Subtasks are
/// processed before parents, and each follow-up is ranked against the set
/// including those already built, so a batch never repeats a rank. `ws` is
/// the post-write workspace and gains the same writes. Returns the D7
/// status-line message, if anything happened.
pub(crate) fn apply_on_complete(
    before: &[Task],
    ws: &mut WorkspaceData,
    changes: &mut ChangeSet,
    now: &str,
) -> Option<String> {
    let mut sources: Vec<Task> = changes
        .updated_tasks
        .iter()
        .filter(|t| !t.is_header())
        .cloned()
        .collect();
    sources.sort_by_key(|t| t.parent_id.as_deref().is_none_or(str::is_empty));

    let mut tally = Tally::default();
    let mut batch_id: Option<String> = None;
    for source in &sources {
        let Some(pre) = before.iter().find(|t| t.id == source.id) else {
            continue;
        };
        match (pre.is_completed, source.is_completed) {
            (false, true) => create_follow_ups(source, ws, changes, now, &mut tally),
            (true, false) => {
                let batch = batch_id.get_or_insert_with(|| uuid::Uuid::new_v4().to_string());
                retract_follow_ups(source, ws, changes, batch, now, &mut tally);
            }
            _ => {}
        }
    }
    tally.feedback()
}

fn create_follow_ups(
    source: &Task,
    ws: &mut WorkspaceData,
    changes: &mut ChangeSet,
    now: &str,
    tally: &mut Tally,
) {
    let actions = parse_actions(source.options.as_ref());
    if actions.is_empty() {
        return;
    }
    let completed_at = source
        .completed_at
        .clone()
        .unwrap_or_else(|| now.to_string());
    for (_, action) in actions {
        let rows: Vec<_> = ws.tasks.iter().map(to_rank_row).collect();
        let rank = ranks_for_slot(&rows, &Slot::tail(), 1, &[]).remove(0);
        let follow_up = build_follow_up(source, &action, ws, &completed_at, rank);
        tally
            .created
            .push((follow_up.title.clone(), action.gtd.label()));
        ws.tasks.push(follow_up.clone());
        changes.added_tasks.push(follow_up);
    }
}

fn retract_follow_ups(
    source: &Task,
    ws: &mut WorkspaceData,
    changes: &mut ChangeSet,
    batch_id: &str,
    now: &str,
    tally: &mut Tally,
) {
    let actions = parse_actions(source.options.as_ref());
    let candidates: Vec<String> = ws
        .tasks
        .iter()
        .filter(|t| !t.is_trashed && !t.is_completed)
        .filter(|t| origin_of(t).is_some_and(|(id, _)| id == source.id))
        .map(|t| t.id.clone())
        .collect();
    for id in candidates {
        let Some(follow_up) = ws.tasks.iter().find(|t| t.id == id) else {
            continue;
        };
        let unmodified = actions
            .iter()
            .any(|(_, a)| is_unmodified(follow_up, source, a, ws));
        if !unmodified {
            tally.kept.push(follow_up.title.clone());
            continue;
        }
        let Some(follow_up) = ws.tasks.iter_mut().find(|t| t.id == id) else {
            continue;
        };
        follow_up.is_trashed = true;
        // Provisional, as `trash_task`: the server re-stamps.
        follow_up.trashed_at = Some(now.to_string());
        follow_up.trashed_batch_id = Some(batch_id.to_string());
        follow_up.updated_at = Some(now.to_string());
        tally.removed.push(follow_up.title.clone());
        let written = follow_up.clone();
        changes.updated_tasks.retain(|t| t.id != written.id);
        changes.updated_tasks.push(written);
    }
}
