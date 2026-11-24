//! GTD status grouping (`cli-gtd-status-grouping`; web
//! `services/domain/gtd-status-groups.ts`). Pure: descriptors, classifier
//! and the three group transitions. The list layout that filters a view's
//! rows into these groups is `app::task_logic::status_grouping`.
//!
//! - **Groups are data** ([`STATUS_GROUPS`]): render order and
//!   classification order are separate fields, and the one descriptor with
//!   no classification rank is the fallback. A fourth group ("Other people")
//!   is one more descriptor — nothing here matches on "three".
//! - **Grouping filters, never sorts**: each group is a subsequence of the
//!   rank-ordered list, so the rank maths of a flat list stays valid inside
//!   a group. Upcoming in particular is **not** sorted by date (the fault
//!   that killed the web's first attempt, guide §8).
//! - **Transitions write status and dates only** — never `order`, project,
//!   area or `parent_id` (rank contract rule 8).

use crate::core::gtd::{self, GtdBox, GtdStatus};
use crate::models::Task;

/// A status group's identity (web group ids are strings too).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct StatusGroupId(pub &'static str);

impl StatusGroupId {
    pub(crate) const ACTIVE: Self = Self("active");
    pub(crate) const UPCOMING: Self = Self("upcoming");
    pub(crate) const SOMEDAY: Self = Self("someday");
}

/// One status group.
#[derive(Clone, Copy)]
pub(crate) struct StatusGroup {
    pub id: StatusGroupId,
    /// Position in the rendered list (ascending).
    pub render_rank: u8,
    /// Position in the classification walk (ascending); `None` = the
    /// fallback group every unmatched task lands in.
    pub classify_rank: Option<u8>,
    /// The sidebar list whose label and glyph the group header borrows;
    /// `None` = no header (Active).
    pub list: Option<GtdBox>,
    /// Does a task's own placement select this group? `today` is the local
    /// `YYYY-MM-DD`.
    pub matches: fn(&Task, &str) -> bool,
}

const fn any(_: &Task, _: &str) -> bool {
    true
}

fn is_deferred(task: &Task, today: &str) -> bool {
    gtd::start_date_is_future(task.start_date.as_deref(), today)
}

const fn is_someday(task: &Task, _: &str) -> bool {
    task.is_in_someday_maybe
}

/// Active → Upcoming → Someday/Maybe on screen; Someday beats a defer date
/// when classifying; Active is the fallback (guide §3).
pub(crate) const STATUS_GROUPS: &[StatusGroup] = &[
    StatusGroup {
        id: StatusGroupId::ACTIVE,
        render_rank: 0,
        classify_rank: None,
        list: None,
        matches: any,
    },
    StatusGroup {
        id: StatusGroupId::UPCOMING,
        render_rank: 1,
        classify_rank: Some(1),
        list: Some(GtdBox::Scheduled),
        matches: is_deferred,
    },
    StatusGroup {
        id: StatusGroupId::SOMEDAY,
        render_rank: 2,
        classify_rank: Some(0),
        list: Some(GtdBox::SomedayMaybe),
        matches: is_someday,
    },
];

/// The descriptor for `id` in `groups`.
pub(crate) fn group(groups: &[StatusGroup], id: StatusGroupId) -> Option<&StatusGroup> {
    groups.iter().find(|g| g.id == id)
}

/// `groups` in render order.
pub(crate) fn render_order(groups: &[StatusGroup]) -> Vec<&StatusGroup> {
    let mut ordered: Vec<&StatusGroup> = groups.iter().collect();
    ordered.sort_by_key(|g| g.render_rank);
    ordered
}

/// The group a task's **own** attributes select. Completion is ignored: a
/// completed, unlogged task stays in the group its flags and date give it.
pub(crate) fn classify_own(groups: &[StatusGroup], task: &Task, today: &str) -> StatusGroupId {
    let mut ranked: Vec<&StatusGroup> = groups
        .iter()
        .filter(|g| g.classify_rank.is_some())
        .collect();
    ranked.sort_by_key(|g| g.classify_rank);
    ranked
        .into_iter()
        .find(|g| (g.matches)(task, today))
        .or_else(|| groups.iter().find(|g| g.classify_rank.is_none()))
        .map_or(StatusGroupId::ACTIVE, |g| g.id)
}

/// The group a row belongs to: a subtask with its own placement is placed
/// by it; one without inherits its `parent`'s group.
pub(crate) fn classify(
    groups: &[StatusGroup],
    task: &Task,
    parent: Option<&Task>,
    today: &str,
) -> StatusGroupId {
    match parent {
        Some(parent) if task.parent_id.is_some() && !gtd::has_own_placement(task) => {
            classify_own(groups, parent, today)
        }
        _ => classify_own(groups, task, today),
    }
}

/// A move into a status group (the D7 transitions).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GroupMove {
    Active,
    Someday,
    /// Defer to this local date (`YYYY-MM-DD`).
    Upcoming(String),
}

/// Apply a group transition to one task. Status and `start_date` only.
///
/// - **Active**: clear Someday; clear `start_date` only when it is in the
///   future; keep every other flag (Today stays Today, Waiting stays
///   Waiting); Anytime only if no flag is left.
/// - **Someday**: the canonical Someday status, `start_date` cleared.
/// - **Upcoming**: the defer date; a future date leaves Today; Someday
///   cleared; Anytime only if no flag is left.
pub(crate) fn apply_group_move(task: &mut Task, target: &GroupMove, today: &str) {
    match target {
        GroupMove::Active => {
            task.is_in_someday_maybe = false;
            if is_deferred(task, today) {
                task.start_date = None;
            }
            if !gtd::has_own_status(task) {
                task.is_anytime = true;
            }
        }
        GroupMove::Someday => {
            gtd::apply_status(task, GtdStatus::Someday);
            task.start_date = None;
        }
        GroupMove::Upcoming(date) => {
            task.start_date = Some(format!("{date}T00:00:00Z"));
            gtd::clear_today_if_deferred(task, today);
            task.is_in_someday_maybe = false;
            if !gtd::has_own_status(task) {
                task.is_anytime = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: &str = "2026-09-14";

    fn task(id: &str) -> Task {
        Task {
            id: id.to_string(),
            title: id.to_string(),
            project_id: Some("p".to_string()),
            is_anytime: true,
            ..Task::default()
        }
    }

    fn deferred(id: &str, date: &str) -> Task {
        Task {
            start_date: Some(format!("{date}T00:00:00Z")),
            ..task(id)
        }
    }

    fn someday(id: &str) -> Task {
        Task {
            is_anytime: false,
            is_in_someday_maybe: true,
            ..task(id)
        }
    }

    fn own(t: &Task) -> StatusGroupId {
        classify_own(STATUS_GROUPS, t, TODAY)
    }

    /// Guide §3, row by row.
    #[test]
    fn classification_follows_the_guide_table() {
        assert_eq!(own(&someday("s")), StatusGroupId::SOMEDAY);
        let mut someday_dated = someday("sd");
        someday_dated.start_date = Some("2026-10-01T00:00:00Z".to_string());
        assert_eq!(
            own(&someday_dated),
            StatusGroupId::SOMEDAY,
            "Someday beats a date"
        );
        assert_eq!(own(&deferred("f", "2026-09-15")), StatusGroupId::UPCOMING);
        assert_eq!(own(&deferred("t", TODAY)), StatusGroupId::ACTIVE, "today");
        assert_eq!(
            own(&deferred("p", "2026-09-01")),
            StatusGroupId::ACTIVE,
            "past"
        );
        assert_eq!(own(&task("n")), StatusGroupId::ACTIVE, "no date");
        let done = Task {
            is_completed: true,
            ..deferred("c", "2026-09-20")
        };
        assert_eq!(own(&done), StatusGroupId::UPCOMING, "completion is ignored");
        let waiting = Task {
            is_anytime: false,
            is_waiting_for: true,
            ..task("w")
        };
        assert_eq!(own(&waiting), StatusGroupId::ACTIVE);
    }

    #[test]
    fn a_subtask_is_placed_by_its_own_placement_else_its_parents_group() {
        let parent = deferred("parent", "2026-10-01");
        let inheriting = Task {
            parent_id: Some("parent".to_string()),
            is_anytime: false,
            ..task("kid")
        };
        assert_eq!(
            classify(STATUS_GROUPS, &inheriting, Some(&parent), TODAY),
            StatusGroupId::UPCOMING
        );
        let placed = Task {
            parent_id: Some("parent".to_string()),
            ..task("placed")
        };
        assert_eq!(
            classify(STATUS_GROUPS, &placed, Some(&parent), TODAY),
            StatusGroupId::ACTIVE,
            "own Anytime flag"
        );
    }

    /// Spec "Task matches exactly one group" / "Group order follows the
    /// descriptor order".
    #[test]
    fn groups_render_active_upcoming_someday_with_one_fallback() {
        let order: Vec<&str> = render_order(STATUS_GROUPS).iter().map(|g| g.id.0).collect();
        assert_eq!(order, ["active", "upcoming", "someday"]);
        assert_eq!(
            STATUS_GROUPS
                .iter()
                .filter(|g| g.classify_rank.is_none())
                .count(),
            1,
            "exactly one fallback"
        );
        assert!(group(STATUS_GROUPS, StatusGroupId::ACTIVE).is_some_and(|g| g.list.is_none()));
    }

    #[test]
    fn a_fourth_descriptor_repartitions_without_code_changes() {
        fn other_people(t: &Task, _: &str) -> bool {
            t.is_waiting_for || t.is_delegated
        }
        let mut groups: Vec<StatusGroup> = STATUS_GROUPS.to_vec();
        groups.push(StatusGroup {
            id: StatusGroupId("other"),
            render_rank: 3,
            classify_rank: Some(0),
            list: Some(GtdBox::WaitingFor),
            matches: other_people,
        });
        let waiting = Task {
            is_anytime: false,
            is_waiting_for: true,
            ..deferred("w", "2026-10-01")
        };
        assert_eq!(
            classify_own(&groups, &waiting, TODAY),
            StatusGroupId("other")
        );
        assert_eq!(
            classify_own(&groups, &task("a"), TODAY),
            StatusGroupId::ACTIVE
        );
        let order: Vec<&str> = render_order(&groups).iter().map(|g| g.id.0).collect();
        assert_eq!(order, ["active", "upcoming", "someday", "other"]);
    }

    #[test]
    fn into_active_clears_someday_and_a_future_date_only() {
        let mut t = Task {
            is_anytime: false,
            is_waiting_for: true,
            ..deferred("w", "2026-10-01")
        };
        apply_group_move(&mut t, &GroupMove::Active, TODAY);
        assert!(t.is_waiting_for && !t.is_anytime, "still Waiting For");
        assert_eq!(t.start_date, None);

        let mut past = deferred("p", "2026-09-01");
        apply_group_move(&mut past, &GroupMove::Active, TODAY);
        assert!(past.start_date.is_some(), "a past date stays");

        let mut s = someday("s");
        apply_group_move(&mut s, &GroupMove::Active, TODAY);
        assert!(
            !s.is_in_someday_maybe && s.is_anytime,
            "Anytime when no flag is left"
        );

        let mut today = Task {
            is_anytime: false,
            is_in_today: true,
            ..deferred("t", "2026-09-20")
        };
        apply_group_move(&mut today, &GroupMove::Active, TODAY);
        assert!(today.is_in_today && !today.is_anytime, "Today stays Today");
    }

    #[test]
    fn into_someday_is_the_canonical_status_without_a_date() {
        let mut t = Task {
            is_in_today: true,
            ..deferred("t", "2026-10-01")
        };
        apply_group_move(&mut t, &GroupMove::Someday, TODAY);
        assert!(t.is_in_someday_maybe && !t.is_in_today && !t.is_anytime);
        assert_eq!(t.start_date, None);
    }

    #[test]
    fn into_upcoming_defers_leaves_today_and_clears_someday() {
        let mut t = Task {
            is_anytime: false,
            is_in_today: true,
            ..task("t")
        };
        apply_group_move(
            &mut t,
            &GroupMove::Upcoming("2026-09-22".to_string()),
            TODAY,
        );
        assert_eq!(t.start_date.as_deref(), Some("2026-09-22T00:00:00Z"));
        assert!(!t.is_in_today && t.is_anytime);

        let mut s = someday("s");
        apply_group_move(
            &mut s,
            &GroupMove::Upcoming("2026-09-22".to_string()),
            TODAY,
        );
        assert!(!s.is_in_someday_maybe && s.is_anytime);
        assert_eq!(own(&s), StatusGroupId::UPCOMING);

        let mut past = task("p");
        apply_group_move(&mut past, &GroupMove::Upcoming(TODAY.to_string()), TODAY);
        assert_eq!(own(&past), StatusGroupId::ACTIVE, "today lands in Active");
    }

    #[test]
    fn transitions_never_touch_rank_container_or_parent() {
        for target in [
            GroupMove::Active,
            GroupMove::Someday,
            GroupMove::Upcoming("2026-10-01".to_string()),
        ] {
            let mut t = Task {
                order: Some("0|hz".to_string()),
                area_id: Some("a".to_string()),
                parent_id: Some("parent".to_string()),
                ..deferred("x", "2026-09-20")
            };
            let before = t.clone();
            apply_group_move(&mut t, &target, TODAY);
            assert_eq!(t.order, before.order);
            assert_eq!(t.project_id, before.project_id);
            assert_eq!(t.area_id, before.area_id);
            assert_eq!(t.parent_id, before.parent_id);
        }
    }
}
