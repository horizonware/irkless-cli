//! Filter and sort logic for CLI queries.

use chrono::{DateTime, Utc};

use super::{DateBasis, FilterArgs, QueryData, SortArgs, SortField};
use crate::core::month;
use crate::core::rank::compare_by_rank;
use crate::models::{Area, Project, Tag, Task};

// ---------------------------------------------------------------------------
// Task filters
// ---------------------------------------------------------------------------

/// Apply filters to all non-completed tasks (entity query mode).
pub(crate) fn apply_task_filters(data: &QueryData, args: &FilterArgs) -> Vec<Task> {
    let tasks: Vec<Task> = data
        .tasks
        .iter()
        .filter(|t| !t.is_completed)
        .cloned()
        .collect();
    apply_task_filters_to(tasks, data, args)
}

/// Apply filters to a pre-filtered task list (view query mode).
pub(crate) fn apply_task_filters_to(
    tasks: Vec<Task>,
    data: &QueryData,
    args: &FilterArgs,
) -> Vec<Task> {
    tasks
        .into_iter()
        .filter(|t| {
            if let Some(ref q) = args.filter {
                let q = q.to_lowercase();
                let title_match = t.title.to_lowercase().contains(&q);
                let notes_match = t
                    .notes
                    .as_ref()
                    .is_some_and(|n| n.to_lowercase().contains(&q));
                if !title_match && !notes_match {
                    return false;
                }
            }

            if args.flagged && !t.is_flagged {
                return false;
            }
            if args.overdue && !t.is_overdue {
                return false;
            }

            // Area filter (UUID or name substring)
            if let Some(area_q) = &args.area
                && !match_area(t.area_id.as_deref(), area_q, &data.areas)
            {
                return false;
            }

            // Project filter (UUID or name substring)
            if let Some(proj_q) = &args.project
                && !match_project(t.project_id.as_deref(), proj_q, &data.projects)
            {
                return false;
            }

            if let Some(ref tag_q) = args.tag {
                let q = tag_q.to_lowercase();
                if !t
                    .tags
                    .iter()
                    .any(|tag| tag.name.to_lowercase().contains(&q))
                {
                    return false;
                }
            }

            // Date range (matches either dueDate or startDate)
            if let Some(before) = &args.before
                && !date_before_any(t.due_date.as_deref(), t.start_date.as_deref(), before)
            {
                return false;
            }
            if let Some(after) = &args.after
                && !date_after_any(t.due_date.as_deref(), t.start_date.as_deref(), after)
            {
                return false;
            }

            true
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Forecast
// ---------------------------------------------------------------------------

/// Tasks whose due/defer date falls on or before `days` from today.
///
/// Past-due tasks are included (their date is ≤ horizon), so a forecast
/// surfaces both overdue and upcoming work. Completed tasks are excluded.
pub(crate) fn apply_forecast(tasks: Vec<Task>, days: i64, basis: &DateBasis) -> Vec<Task> {
    let horizon = month::add_days(Utc::now().date_naive(), days).map_or_else(
        || if days < 0 { "0001-01-01" } else { "9999-12-31" }.to_string(),
        |day| day.to_string(),
    );
    tasks
        .into_iter()
        .filter(|t| !t.is_completed)
        .filter(|t| {
            let due = || date_on_or_before(t.due_date.as_deref(), &horizon);
            let defer = || date_on_or_before(t.start_date.as_deref(), &horizon);
            match basis {
                DateBasis::Due => due(),
                DateBasis::Defer => defer(),
                DateBasis::Either => due() || defer(),
            }
        })
        .collect()
}

fn date_on_or_before(date: Option<&str>, horizon: &str) -> bool {
    date.is_some_and(|d| extract_date_part(d) <= horizon)
}

// ---------------------------------------------------------------------------
// Project filters
// ---------------------------------------------------------------------------

pub(crate) fn apply_project_filters(data: &QueryData, args: &FilterArgs) -> Vec<Project> {
    // Logged projects live in the Logbook only (web parity).
    let listed = data
        .projects
        .iter()
        .filter(|p| crate::core::project_state::is_listed(p))
        .cloned()
        .collect();
    apply_project_filters_to(listed, data, args)
}

/// Apply text/area filters to a pre-filtered project list.
pub(crate) fn apply_project_filters_to(
    projects: Vec<Project>,
    data: &QueryData,
    args: &FilterArgs,
) -> Vec<Project> {
    projects
        .into_iter()
        .filter(|p| {
            if let Some(ref q) = args.filter {
                let q = q.to_lowercase();
                if !p.name.to_lowercase().contains(&q) {
                    return false;
                }
            }
            if let Some(area_q) = &args.area
                && !match_area(p.area_id.as_deref(), area_q, &data.areas)
            {
                return false;
            }
            true
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Review
// ---------------------------------------------------------------------------

/// Projects that are due for review: never reviewed (with an interval set),
/// overdue, or due soon. When `within` is set, also includes projects whose
/// `next_review_date` falls within that many days from now.
///
/// Mirrors the TUI review grouping (`app::mod` review view): a project with
/// no `review_interval` is never "due".
pub(crate) fn review_due(projects: &[Project], within: Option<i64>) -> Vec<Project> {
    let now = Utc::now();
    projects
        .iter()
        .filter(|p| crate::core::project_state::is_listed(p))
        .filter(|p| {
            let has_interval = p.review_interval.unwrap_or(0) > 0;
            if p.last_reviewed_at.is_none() && has_interval {
                return true;
            }
            if p.is_overdue_for_review || p.is_due_soon_for_review {
                return true;
            }
            if let Some(days) = within
                && let Some(ref next) = p.next_review_date
                && let Ok(dt) = DateTime::parse_from_rfc3339(next)
            {
                return (dt.with_timezone(&Utc) - now).num_days() <= days;
            }
            false
        })
        .cloned()
        .collect()
}

// ---------------------------------------------------------------------------
// Sort
// ---------------------------------------------------------------------------

pub(crate) fn sort_tasks(mut tasks: Vec<Task>, args: &SortArgs) -> Vec<Task> {
    let field = args.sort.clone().unwrap_or(SortField::Order);
    tasks.sort_by(|a, b| {
        let cmp = match field {
            SortField::Order => compare_by_rank(a, b),
            SortField::Title => a.title.to_lowercase().cmp(&b.title.to_lowercase()),
            SortField::DueDate => cmp_opt_str(a.due_date.as_deref(), b.due_date.as_deref()),
            SortField::CreatedAt => cmp_opt_str(a.created_at.as_deref(), b.created_at.as_deref()),
        };
        if args.reverse { cmp.reverse() } else { cmp }
    });
    tasks
}

pub(crate) fn sort_projects(mut projects: Vec<Project>, args: &SortArgs) -> Vec<Project> {
    let field = args.sort.clone().unwrap_or(SortField::Order);
    projects.sort_by(|a, b| {
        let cmp = if matches!(field, SortField::Title) {
            a.name.to_lowercase().cmp(&b.name.to_lowercase())
        } else {
            compare_by_rank(a, b)
        };
        if args.reverse { cmp.reverse() } else { cmp }
    });
    projects
}

pub(crate) fn sort_areas(mut areas: Vec<Area>, args: &SortArgs) -> Vec<Area> {
    let field = args.sort.clone().unwrap_or(SortField::Order);
    areas.sort_by(|a, b| {
        let cmp = if matches!(field, SortField::Title) {
            a.name.to_lowercase().cmp(&b.name.to_lowercase())
        } else {
            compare_by_rank(a, b)
        };
        if args.reverse { cmp.reverse() } else { cmp }
    });
    areas
}

pub(crate) fn sort_tags(mut tags: Vec<Tag>, args: &SortArgs) -> Vec<Tag> {
    tags.sort_by(|a, b| {
        let cmp = a.name.to_lowercase().cmp(&b.name.to_lowercase());
        if args.reverse { cmp.reverse() } else { cmp }
    });
    tags
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn match_area(entity_area_id: Option<&str>, query: &str, areas: &[Area]) -> bool {
    // Direct UUID match
    if entity_area_id == Some(query) {
        return true;
    }
    // Name substring match
    let q = query.to_lowercase();
    if let Some(area_id) = entity_area_id {
        areas
            .iter()
            .any(|a| a.id == area_id && a.name.to_lowercase().contains(&q))
    } else {
        false
    }
}

fn match_project(entity_proj_id: Option<&str>, query: &str, projects: &[Project]) -> bool {
    if entity_proj_id == Some(query) {
        return true;
    }
    let q = query.to_lowercase();
    if let Some(proj_id) = entity_proj_id {
        projects
            .iter()
            .any(|p| p.id == proj_id && p.name.to_lowercase().contains(&q))
    } else {
        false
    }
}

fn extract_date_part(date_str: &str) -> &str {
    date_str.split('T').next().unwrap_or(date_str)
}

fn date_before_any(due: Option<&str>, start: Option<&str>, before: &str) -> bool {
    let check = |d: &str| extract_date_part(d) <= before;
    due.is_some_and(&check) || start.is_some_and(check)
}

fn date_after_any(due: Option<&str>, start: Option<&str>, after: &str) -> bool {
    let check = |d: &str| extract_date_part(d) >= after;
    due.is_some_and(&check) || start.is_some_and(check)
}

fn cmp_opt_str(a: Option<&str>, b: Option<&str>) -> std::cmp::Ordering {
    match (a, b) {
        (Some(a), Some(b)) => a.cmp(b),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

#[cfg(test)]
mod tests;
