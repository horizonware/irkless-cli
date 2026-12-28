//! Pure subtask display helpers (add-subtask-ui, task 5.1).
//!
//! One level of nesting only (design D1). Tasks with a `parent_id` never
//! appear as independent top-level rows (D3); they render indented under
//! their parent, ordered by LexoRank `order` within the sibling set. The
//! parent row shows an `n/m` completed-subtask count (D2). Display-only —
//! no mutation/interaction here.

use std::collections::HashMap;

use crate::core::rank::compare_by_rank;
use crate::models::Task;

/// A task is a subtask when it points at a parent task.
pub(crate) fn is_subtask(task: &Task) -> bool {
    task.parent_id.is_some()
}

/// Children of `parent_id` in display order: rank value → createdAt → id.
pub(crate) fn subtasks_of<'a>(tasks: &'a [Task], parent_id: &str) -> Vec<&'a Task> {
    let mut children: Vec<&Task> = tasks
        .iter()
        .filter(|t| t.parent_id.as_deref() == Some(parent_id))
        .collect();
    children.sort_by(compare_by_rank);
    children
}

/// [`subtasks_of`] for every parent at once, for lists long enough that going
/// through all tasks again for each row takes noticeable time.
pub(crate) fn subtasks_by_parent(tasks: &[Task]) -> HashMap<&str, Vec<&Task>> {
    let mut families: HashMap<&str, Vec<&Task>> = HashMap::new();
    for task in tasks {
        if let Some(parent) = task.parent_id.as_deref() {
            families.entry(parent).or_default().push(task);
        }
    }
    for children in families.values_mut() {
        children.sort_by(compare_by_rank);
    }
    families
}

/// The live (non-trashed) children of `parent_id`, in store order.
pub(crate) fn live_subtasks<'a>(
    tasks: &'a [Task],
    parent_id: &'a str,
) -> impl Iterator<Item = &'a Task> {
    tasks
        .iter()
        .filter(move |t| !t.is_trashed && t.parent_id.as_deref() == Some(parent_id))
}

/// `(completed, total)` across the live (non-trashed) children of
/// `parent_id`; `None` when it has none (no count badge on childless rows).
pub(crate) fn subtask_progress(tasks: &[Task], parent_id: &str) -> Option<(usize, usize)> {
    let (done, total) = live_subtasks(tasks, parent_id)
        .fold((0, 0), |(d, n), t| (d + usize::from(t.is_completed), n + 1));
    (total > 0).then_some((done, total))
}

/// The completion state the mirror gives `parent_id` after a subtask event
/// (`cli-subtasks` *Subtask Completion Mirror*; web `completionMirrorPatch`):
/// `Some(true)` when every live subtask is done and the parent is open,
/// `Some(false)` when one is open and the parent is done, `None` when the
/// parent already agrees or is exempt — logged, `independent`, or with no
/// live subtasks left (it keeps its state).
pub(crate) fn completion_mirror(tasks: &[Task], parent_id: &str) -> Option<bool> {
    let parent = tasks.iter().find(|t| t.id == parent_id)?;
    if parent.is_logged || parent.is_completion_independent() {
        return None;
    }
    let mut live = live_subtasks(tasks, parent_id).peekable();
    live.peek()?;
    let all_done = live.all(|t| t.is_completed);
    (all_done != parent.is_completed).then_some(all_done)
}

/// Why a nest was refused (`cli-subtasks` *Nesting Eligibility*). Each
/// carries the status-line text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NestRefusal {
    /// The target is itself a subtask (one level of nesting only).
    TooDeep,
    /// The payload has subtasks of its own.
    PayloadHasChildren,
    /// A recurring template or instance, as payload or target (R1).
    Recurring,
    /// The target is completed or logged.
    ClosedTarget,
    /// A header row, as payload or target.
    Header,
    /// Payload and target are the same row, or a row is unknown.
    Invalid,
}

impl NestRefusal {
    pub(crate) const fn message(self) -> &'static str {
        match self {
            Self::TooDeep => "Subtasks nest one level deep",
            Self::PayloadHasChildren => "A task with subtasks can't be nested",
            Self::Recurring => "Recurring tasks can't be subtasks",
            Self::ClosedTarget => "Can't nest under a completed task",
            Self::Header => "Headers can't be subtasks",
            Self::Invalid => "Can't nest here",
        }
    }
}

/// A recurring template or one of its instances.
pub(crate) const fn is_recurring_task(task: &Task) -> bool {
    task.is_recurring || task.is_template || task.template_id.is_some()
}

/// Can a next sibling be captured under `parent` (`cli-subtasks` *Next
/// Sibling Capture*)? Not under a logged, header or recurring parent — the
/// capture falls back to an ordinary top-level task there.
pub(crate) const fn can_host_sibling(parent: &Task) -> bool {
    !parent.is_logged && !parent.is_header() && !is_recurring_task(parent)
}

/// May `payload_id` become a subtask of `target_id`? The target must be a
/// top-level, open, non-header, non-recurring task other than the payload;
/// the payload must be a non-header, non-recurring task with no children.
pub(crate) fn can_nest(
    tasks: &[Task],
    payload_id: &str,
    target_id: &str,
) -> Result<(), NestRefusal> {
    let find = |id: &str| tasks.iter().find(|t| t.id == id);
    let (Some(payload), Some(target)) = (find(payload_id), find(target_id)) else {
        return Err(NestRefusal::Invalid);
    };
    if payload.id == target.id {
        return Err(NestRefusal::Invalid);
    }
    if payload.is_header() || target.is_header() {
        return Err(NestRefusal::Header);
    }
    if is_recurring_task(payload) || is_recurring_task(target) {
        return Err(NestRefusal::Recurring);
    }
    if target.parent_id.is_some() {
        return Err(NestRefusal::TooDeep);
    }
    if target.is_completed || target.is_logged {
        return Err(NestRefusal::ClosedTarget);
    }
    if tasks
        .iter()
        .any(|t| t.parent_id.as_deref() == Some(payload_id))
    {
        return Err(NestRefusal::PayloadHasChildren);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn can_nest_refuses_each_ineligible_case() {
        let row = |id: &str| Task {
            id: id.to_string(),
            title: id.to_string(),
            ..Task::default()
        };
        let base = || vec![row("payload"), row("target")];
        let refused = |tasks: Vec<Task>| can_nest(&tasks, "payload", "target");
        assert_eq!(refused(base()), Ok(()));

        let mut t = base();
        t[1].task_type = Some(crate::models::TaskType::Header);
        assert_eq!(refused(t), Err(NestRefusal::Header));
        let mut t = base();
        t[0].task_type = Some(crate::models::TaskType::Header);
        assert_eq!(refused(t), Err(NestRefusal::Header));
        let mut t = base();
        t[1].is_completed = true;
        assert_eq!(refused(t), Err(NestRefusal::ClosedTarget));
        let mut t = base();
        t[1].is_logged = true;
        assert_eq!(refused(t), Err(NestRefusal::ClosedTarget));
        let mut t = base();
        t[0].template_id = Some("tpl".into());
        assert_eq!(refused(t), Err(NestRefusal::Recurring));
        let mut t = base();
        t[1].is_template = true;
        assert_eq!(refused(t), Err(NestRefusal::Recurring));
        assert_eq!(
            NestRefusal::Recurring.message(),
            "Recurring tasks can't be subtasks"
        );
        let mut t = base();
        t[1].parent_id = Some("x".into());
        assert_eq!(refused(t), Err(NestRefusal::TooDeep));
        let mut t = base();
        t.push(Task {
            parent_id: Some("payload".into()),
            ..row("kid")
        });
        assert_eq!(refused(t), Err(NestRefusal::PayloadHasChildren));
        assert_eq!(
            can_nest(&base(), "payload", "payload"),
            Err(NestRefusal::Invalid)
        );
    }

    fn task(id: &str, parent: Option<&str>, order: Option<&str>, completed: bool) -> Task {
        Task {
            id: id.to_string(),
            title: id.to_string(),
            parent_id: parent.map(str::to_string),
            order: order.map(str::to_string),
            is_completed: completed,
            ..Task::default()
        }
    }

    #[test]
    fn is_subtask_reflects_parent_id() {
        assert!(!is_subtask(&task("a", None, None, false)));
        assert!(is_subtask(&task("b", Some("a"), None, false)));
    }

    #[test]
    fn subtasks_of_returns_only_children_of_parent() {
        let tasks = vec![
            task("p", None, Some("0|a"), false),
            task("c1", Some("p"), Some("0|b"), false),
            task("other", Some("q"), Some("0|c"), false),
            task("c2", Some("p"), Some("0|d"), false),
        ];
        let children = subtasks_of(&tasks, "p");
        let ids: Vec<&str> = children.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec!["c1", "c2"]);
    }

    #[test]
    fn families_match_a_lookup_per_parent() {
        let tasks = vec![
            task("p", None, None, false),
            task("c-late", Some("p"), Some("0|t"), false),
            task("c-early", Some("p"), Some("0|c"), false),
            task("other", Some("q"), Some("0|c"), false),
        ];
        let families = subtasks_by_parent(&tasks);
        for parent in ["p", "q"] {
            let ids = |rows: &[&Task]| rows.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
            assert_eq!(ids(&families[parent]), ids(&subtasks_of(&tasks, parent)));
        }
        assert!(!families.contains_key("c-late"));
    }

    #[test]
    fn subtasks_of_sorts_by_lexorank_order() {
        let tasks = vec![
            task("p", None, None, false),
            task("c-late", Some("p"), Some("0|t"), false),
            task("c-early", Some("p"), Some("0|c"), false),
            task("c-mid", Some("p"), Some("0|m"), false),
        ];
        let ids: Vec<&str> = subtasks_of(&tasks, "p")
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(ids, vec!["c-early", "c-mid", "c-late"]);
    }

    /// Spec scenario "Two tasks share a rank": the one created earlier first.
    #[test]
    fn subtasks_sharing_a_rank_value_order_by_created_at_then_id() {
        let with_created = |id: &str, order: &str, created: &str| Task {
            created_at: Some(created.to_string()),
            ..task(id, Some("p"), Some(order), false)
        };
        let tasks = vec![
            with_created("b-late", "0|m", "2026-01-02T00:00:00Z"),
            with_created("a-late", "0|m0", "2026-01-02T00:00:00Z"),
            with_created("z-early", "0|m", "2026-01-01T00:00:00Z"),
        ];
        let ids: Vec<&str> = subtasks_of(&tasks, "p")
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(ids, vec!["z-early", "a-late", "b-late"]);
    }

    #[test]
    fn subtasks_of_unordered_children_sort_last_but_stable_input() {
        let tasks = vec![
            task("c-none", Some("p"), None, false),
            task("c-ranked", Some("p"), Some("0|c"), false),
        ];
        let ids: Vec<&str> = subtasks_of(&tasks, "p")
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(ids, vec!["c-ranked", "c-none"]);
    }

    #[test]
    fn subtask_progress_counts_completed_over_total() {
        let tasks = vec![
            task("p", None, None, false),
            task("c1", Some("p"), None, true),
            task("c2", Some("p"), None, false),
            task("c3", Some("p"), None, true),
        ];
        assert_eq!(subtask_progress(&tasks, "p"), Some((2, 3)));
    }

    #[test]
    fn subtask_progress_none_when_no_children() {
        let tasks = vec![task("p", None, None, false)];
        assert_eq!(subtask_progress(&tasks, "p"), None);
    }

    /// Spec scenario "Trashed subtask leaves the count".
    #[test]
    fn subtask_progress_counts_live_subtasks_only() {
        let tasks = vec![
            task("p", None, None, false),
            Task {
                is_trashed: true,
                ..task("c1", Some("p"), None, false)
            },
            task("c2", Some("p"), None, true),
            task("c3", Some("p"), None, false),
        ];
        assert_eq!(subtask_progress(&tasks, "p"), Some((1, 2)));
    }

    #[test]
    fn completion_mirror_follows_live_subtasks_with_the_exemptions() {
        let family = |parent_done: bool, kids: &[bool]| {
            let mut tasks = vec![task("p", None, None, parent_done)];
            for (i, done) in kids.iter().enumerate() {
                tasks.push(task(&format!("c{i}"), Some("p"), None, *done));
            }
            tasks
        };
        assert_eq!(
            completion_mirror(&family(false, &[true, true]), "p"),
            Some(true)
        );
        assert_eq!(
            completion_mirror(&family(true, &[true, false]), "p"),
            Some(false)
        );
        assert_eq!(completion_mirror(&family(false, &[true, false]), "p"), None);
        assert_eq!(
            completion_mirror(&family(true, &[true]), "p"),
            None,
            "agrees"
        );
        assert_eq!(
            completion_mirror(&family(true, &[]), "p"),
            None,
            "no children"
        );

        let mut trashed_open = family(false, &[true, false]);
        trashed_open[2].is_trashed = true;
        assert_eq!(
            completion_mirror(&trashed_open, "p"),
            Some(true),
            "trashed ignored"
        );

        let mut logged = family(true, &[false]);
        logged[0].is_logged = true;
        assert_eq!(completion_mirror(&logged, "p"), None);

        let mut independent = family(false, &[true]);
        independent[0].options = Some(serde_json::json!({"subtaskCompletion": "independent"}));
        assert_eq!(completion_mirror(&independent, "p"), None);
    }
}
