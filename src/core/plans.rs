//! Plans — the pure layer (`cli-plans`, design D2–D4, D7).
//!
//! A plan is a named set of member task ids and project ids; at most one is
//! active (server `isActive`) and occupies the Today slot. Everything here
//! returns data or a [`ChangeSet`] of whole plans: membership never writes a
//! task, and the runtime persists / undoes / pushes the plans like any other
//! entity. The view layout mirrors web `layoutPlanView`
//! (`frontend/src/services/domain/plan-layout.ts`).

use std::cmp::Ordering;
use std::collections::HashSet;

use crate::core::commands::ChangeSet;
use crate::core::rank::sets::compare_by_rank;
use crate::models::{Area, Plan, Project, Task};

/// Stored glyph a new plan starts with, and the fallback for a null or
/// unknown glyph (web `DEFAULT_PLAN_ICON`).
pub(crate) const DEFAULT_GLYPH: &str = "sun";

/// The web's 20 plan glyph names (`PLAN_ICONS`, stored lower-case), in the
/// web picker's order, each with a single-width terminal glyph (D7).
pub(crate) const PLAN_GLYPHS: [(&str, &str); 20] = [
    ("sun", "☀"),
    ("moon", "☾"),
    ("sunrise", "◒"),
    ("sunset", "◓"),
    // ☕ / ⚡ are emoji-presentation (two cells): text-width stand-ins.
    ("coffee", "♨"),
    ("mountain", "▲"),
    ("home", "⌂"),
    ("briefcase", "▣"),
    ("calendar", "▦"),
    ("clock", "◷"),
    ("star", "★"),
    ("flag", "⚑"),
    ("heart", "♥"),
    ("zap", "ϟ"),
    ("target", "◎"),
    ("bookmark", "◈"),
    ("plane", "✈"),
    ("car", "◰"),
    ("dumbbell", "◉"),
    ("book", "▤"),
];

/// Days ahead a due date still counts as "due soon" (web `DUE_SOON_DAYS`).
pub(crate) const DUE_SOON_DAYS: i64 = 1;

/// Terminal glyph for a stored glyph name; null / unknown → the default.
pub(crate) fn glyph_for(name: Option<&str>) -> &'static str {
    let lookup = |n: &str| {
        PLAN_GLYPHS
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(n))
            .map(|(_, g)| *g)
    };
    name.and_then(lookup)
        .or_else(|| lookup(DEFAULT_GLYPH))
        .unwrap_or("☀")
}

/// The stored glyph name after `current`, cycling by `step` (±1) through
/// [`PLAN_GLYPHS`]; an unknown name starts from the default.
pub(crate) fn cycle_glyph(current: &str, step: isize) -> &'static str {
    let len = PLAN_GLYPHS.len() as isize;
    let at = PLAN_GLYPHS
        .iter()
        .position(|(k, _)| k.eq_ignore_ascii_case(current))
        .unwrap_or(0) as isize;
    PLAN_GLYPHS[(at + step).rem_euclid(len) as usize].0
}

/// The plan's `includeDue` option.
pub(crate) fn include_due(plan: &Plan) -> bool {
    plan.options
        .as_ref()
        .and_then(|o| o.get("includeDue"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// Plans in display order: `sortOrder`, then `createdAt`, then `id`.
pub(crate) fn sorted(plans: &[Plan]) -> Vec<&Plan> {
    let mut out: Vec<&Plan> = plans.iter().filter(|p| p.deleted_at.is_none()).collect();
    out.sort_by(|a, b| {
        a.sort_order
            .cmp(&b.sort_order)
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

/// The plan occupying the Today slot (server `isActive`, D2), if any.
pub(crate) fn active_plan(plans: &[Plan]) -> Option<&Plan> {
    sorted(plans).into_iter().find(|p| p.is_active)
}

/// Make `target` the slot's plan, or — `None` — hand the slot back to Today.
/// Every plan whose flag changes is written whole (D2: the previous active
/// plan is cleared locally too, as the server does). Empty when nothing
/// changes.
pub(crate) fn select(plans: &[Plan], target: Option<&str>) -> ChangeSet {
    let mut changes = ChangeSet::default();
    if target.is_some_and(|id| !plans.iter().any(|p| p.id == id && p.deleted_at.is_none())) {
        return changes;
    }
    for plan in sorted(plans) {
        let want = target == Some(plan.id.as_str());
        if plan.is_active != want {
            let mut next = plan.clone();
            next.is_active = want;
            changes.updated_plans.push(next);
        }
    }
    changes
}

/// A new plan from the create popover (D3/D7): no members, sorted after the
/// last plan, active — so it takes the slot at once and clears the previous
/// active plan in the same change set.
pub(crate) fn create(
    plans: &[Plan],
    id: String,
    name: &str,
    glyph: &str,
    include_due: bool,
    now: &str,
) -> ChangeSet {
    let sort_order = sorted(plans)
        .iter()
        .map(|p| p.sort_order + 1)
        .max()
        .unwrap_or(0);
    let plan = Plan {
        id,
        name: name.trim().to_string(),
        glyph: Some(glyph.to_string()),
        options: Some(serde_json::json!({ "includeDue": include_due })),
        sort_order,
        is_active: true,
        created_at: Some(now.to_string()),
        updated_at: Some(now.to_string()),
        ..Plan::default()
    };
    let mut changes = select(plans, None);
    changes.added_plans.push(plan);
    changes
}

/// Apply a plan change set to an in-memory plan list (upsert by id).
pub(crate) fn apply_changes(plans: &mut Vec<Plan>, changes: &ChangeSet) {
    for plan in changes.added_plans.iter().chain(&changes.updated_plans) {
        match plans.iter_mut().find(|p| p.id == plan.id) {
            Some(slot) => *slot = plan.clone(),
            None => plans.push(plan.clone()),
        }
    }
}

/// `plan` with `task_id` added; `None` when it is already a member.
pub(crate) fn add_task(plan: &Plan, task_id: &str) -> Option<Plan> {
    if plan.task_ids.iter().any(|id| id == task_id) {
        return None;
    }
    let mut next = plan.clone();
    next.task_ids.push(task_id.to_string());
    Some(next)
}

/// `plan` with every id in `task_ids` not yet a member appended (a capture
/// in the plan view, D9); `None` when nothing is new.
pub(crate) fn add_tasks(plan: &Plan, task_ids: &[String]) -> Option<Plan> {
    let mut next = plan.clone();
    for id in task_ids {
        if !next.task_ids.contains(id) {
            next.task_ids.push(id.clone());
        }
    }
    (next.task_ids.len() != plan.task_ids.len()).then_some(next)
}

/// `plan` without `task_id`; `None` when it is not a stored member.
pub(crate) fn remove_task(plan: &Plan, task_id: &str) -> Option<Plan> {
    if !plan.task_ids.iter().any(|id| id == task_id) {
        return None;
    }
    let mut next = plan.clone();
    next.task_ids.retain(|id| id != task_id);
    Some(next)
}

/// `plan` with `project_id` added; `None` when it is already a member.
pub(crate) fn add_project(plan: &Plan, project_id: &str) -> Option<Plan> {
    if plan.project_ids.iter().any(|id| id == project_id) {
        return None;
    }
    let mut next = plan.clone();
    next.project_ids.push(project_id.to_string());
    Some(next)
}

/// Why a row is in the plan view — what Backspace may do with it (D6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PlanRowSource {
    /// A stored member: Backspace removes it from the plan.
    Member,
    /// Listed through a member project's group.
    MemberProject(String),
    /// Listed only through `includeDue`.
    Due,
}

/// Classify a row shown in `plan`'s view. A stored member wins over a
/// member project (it is shown in the project's group, yet removable).
pub(crate) fn row_source(plan: &Plan, task: &Task) -> PlanRowSource {
    if plan.task_ids.contains(&task.id) {
        return PlanRowSource::Member;
    }
    match task.project_id.as_deref() {
        Some(pid) if plan.project_ids.iter().any(|id| id == pid) => {
            PlanRowSource::MemberProject(pid.to_string())
        }
        _ => PlanRowSource::Due,
    }
}

/// Open, due or overdue within the due-soon window (web
/// `isDueWithinDueSoonWindow`). `today` is `YYYY-MM-DD` (local).
pub(crate) fn is_due_soon(task: &Task, today: &str) -> bool {
    if task.is_completed {
        return false;
    }
    let (Some(due), Ok(today)) = (
        task.due_date
            .as_deref()
            .and_then(|d| d.get(..10))
            .and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()),
        chrono::NaiveDate::parse_from_str(today.get(..10).unwrap_or(today), "%Y-%m-%d"),
    ) else {
        return false;
    };
    due <= today + chrono::Duration::days(DUE_SOON_DAYS)
}

/// Due within the due-soon window but not yet overdue: the amber ring cue
/// (web `isTaskBecomingDue`). Completed and undated tasks never are.
pub(crate) fn is_becoming_due(task: &Task, today: &str) -> bool {
    let not_overdue = task
        .due_date
        .as_deref()
        .and_then(|d| d.get(..10))
        .zip(today.get(..10))
        .is_some_and(|(due, today)| due >= today);
    not_overdue && is_due_soon(task, today)
}

/// One project group in the plan view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlanProjectGroup {
    pub project_id: String,
    /// Row ids in global rank order.
    pub task_ids: Vec<String>,
    /// `true`: a member project (all its open root tasks); `false`: a
    /// non-member project holding only member tasks (web option B).
    pub is_member: bool,
}

/// Rows and groups of one area — or of no area.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PlanSection {
    /// Member tasks with no (known) project, rank order.
    pub members: Vec<String>,
    /// Groups of member tasks whose project is not a member (project rank).
    pub task_projects: Vec<PlanProjectGroup>,
    /// Member project groups (plan member order).
    pub projects: Vec<PlanProjectGroup>,
}

impl PlanSection {
    fn is_empty(&self) -> bool {
        self.members.is_empty() && self.task_projects.is_empty() && self.projects.is_empty()
    }
}

/// The plan view (D4 = web `layoutPlanView`): arealess section → one section
/// per area (area rank order) → Due.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PlanLayout {
    pub arealess: PlanSection,
    /// `(area_id, section)` in area rank order; only non-empty sections.
    pub areas: Vec<(String, PlanSection)>,
    /// Open tasks listed only through `includeDue`, rank order.
    pub due: Vec<String>,
}

impl PlanLayout {
    /// Every row id, in display order.
    pub(crate) fn row_ids(&self) -> Vec<&str> {
        fn section<'a>(s: &'a PlanSection, out: &mut Vec<&'a str>) {
            out.extend(s.members.iter().map(String::as_str));
            for g in s.task_projects.iter().chain(&s.projects) {
                out.extend(g.task_ids.iter().map(String::as_str));
            }
        }
        let mut out = Vec::new();
        section(&self.arealess, &mut out);
        for (_, s) in &self.areas {
            section(s, &mut out);
        }
        out.extend(self.due.iter().map(String::as_str));
        out
    }
}

/// Lay out `plan` over the live workspace. `tasks` are the live (untrashed)
/// tasks; logged rows never show. A member task of a member project is shown
/// once, in the project's group; a member project's group holds its open
/// root tasks plus its completed MEMBER tasks (visible until swept).
pub(crate) fn layout(
    plan: &Plan,
    tasks: &[&Task],
    projects: &[Project],
    areas: &[Area],
    today: &str,
) -> PlanLayout {
    let live_projects: Vec<&Project> = projects.iter().filter(|p| !p.is_trashed).collect();
    let project_of = |id: &str| live_projects.iter().find(|p| p.id == id).copied();
    let known_area = |id: Option<&str>| {
        id.filter(|id| areas.iter().any(|a| a.id == *id))
            .map(str::to_string)
    };
    let member_tasks: HashSet<&str> = plan.task_ids.iter().map(String::as_str).collect();
    let member_projects: Vec<&str> = plan
        .project_ids
        .iter()
        .map(String::as_str)
        .filter(|id| project_of(id).is_some())
        .collect();
    let with_due = include_due(plan);
    let visible = |t: &&Task| !t.is_logged && !t.is_trashed;

    let mut rows: Vec<&Task> = tasks
        .iter()
        .copied()
        .filter(visible)
        .filter(|t| member_tasks.contains(t.id.as_str()) || (with_due && is_due_soon(t, today)))
        .filter(|t| {
            !t.project_id
                .as_deref()
                .is_some_and(|pid| member_projects.contains(&pid))
        })
        .collect();
    rows.sort_by(|a, b| compare_by_rank(*a, *b));

    let mut out = PlanLayout::default();

    // Member / due rows.
    let mut arealess = PlanSection::default();
    let mut by_area: Vec<(String, PlanSection)> = Vec::new();
    let mut task_project_rows: Vec<(String, Vec<String>)> = Vec::new();
    for task in rows {
        if !member_tasks.contains(task.id.as_str()) {
            out.due.push(task.id.clone());
            continue;
        }
        if let Some(pid) = task
            .project_id
            .as_deref()
            .filter(|pid| project_of(pid).is_some())
        {
            match task_project_rows.iter_mut().find(|(id, _)| id == pid) {
                Some((_, ids)) => ids.push(task.id.clone()),
                None => task_project_rows.push((pid.to_string(), vec![task.id.clone()])),
            }
            continue;
        }
        match known_area(task.area_id.as_deref()) {
            None => arealess.members.push(task.id.clone()),
            Some(area) => section_mut(&mut by_area, area)
                .members
                .push(task.id.clone()),
        }
    }

    // Member-task project groups, project rank order, under their area.
    task_project_rows.sort_by(|(a, _), (b, _)| cmp_projects(project_of(a), project_of(b)));
    for (pid, task_ids) in task_project_rows {
        let group = PlanProjectGroup {
            project_id: pid.clone(),
            task_ids,
            is_member: false,
        };
        match known_area(project_of(&pid).and_then(|p| p.area_id.as_deref())) {
            None => arealess.task_projects.push(group),
            Some(area) => section_mut(&mut by_area, area).task_projects.push(group),
        }
    }

    // Member project groups, plan member order.
    for pid in member_projects {
        let mut ids: Vec<&Task> = tasks
            .iter()
            .copied()
            .filter(visible)
            .filter(|t| t.project_id.as_deref() == Some(pid) && t.parent_id.is_none())
            .filter(|t| !t.is_completed || member_tasks.contains(t.id.as_str()))
            .collect();
        ids.sort_by(|a, b| compare_by_rank(*a, *b));
        let group = PlanProjectGroup {
            project_id: pid.to_string(),
            task_ids: ids.into_iter().map(|t| t.id.clone()).collect(),
            is_member: true,
        };
        match known_area(project_of(pid).and_then(|p| p.area_id.as_deref())) {
            None => arealess.projects.push(group),
            Some(area) => section_mut(&mut by_area, area).projects.push(group),
        }
    }

    by_area.retain(|(_, s)| !s.is_empty());
    by_area.sort_by(|(a, _), (b, _)| {
        let find = |id: &str| areas.iter().find(|x| x.id == id);
        match (find(a), find(b)) {
            (Some(x), Some(y)) => compare_by_rank(x, y),
            _ => a.cmp(b),
        }
    });
    out.arealess = arealess;
    out.areas = by_area;
    out
}

fn section_mut(sections: &mut Vec<(String, PlanSection)>, area: String) -> &mut PlanSection {
    let at = match sections.iter().position(|(id, _)| *id == area) {
        Some(at) => at,
        None => {
            sections.push((area, PlanSection::default()));
            sections.len() - 1
        }
    };
    &mut sections[at].1
}

fn cmp_projects(a: Option<&Project>, b: Option<&Project>) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => compare_by_rank(a, b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

#[cfg(test)]
mod tests;
