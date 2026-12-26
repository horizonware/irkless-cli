//! Trash predicates — the single exclusion point for soft-deleted rows.
//!
//! A Task or Project with `is_trashed` is absent from every live surface and
//! shown only in the Trash view. The partition happens once, at the load
//! boundary (`WorkspaceCache` for the TUI, `QueryData` for headless commands),
//! so no per-view filter has to remember it. Rows older than the retention
//! window are concealed outright: the server purges them on its own clock,
//! and hiding them by age keeps that clock invisible and removes the only
//! path by which a restore could resurrect a purged row.
//!
//! Pure: no UI, no store, no clock — callers pass `now`.

use chrono::{DateTime, Duration, Utc};

use crate::models::{Project, Task};

/// Retention window used when neither the server nor the config supplies one.
/// Matches the backend default, so the two agree until the header ships.
pub(crate) const DEFAULT_RETENTION_DAYS: u32 = 30;

/// Resolution order: server header → configured value → 30.
pub(crate) const fn resolve_retention_days(server: Option<u32>, config: Option<u32>) -> u32 {
    match (server, config) {
        (Some(days), _) | (None, Some(days)) => days,
        (None, None) => DEFAULT_RETENTION_DAYS,
    }
}

/// Parse an RFC 3339 `trashed_at`. Unparseable stamps are treated as absent
/// (never swept) rather than as expired.
pub(crate) fn parse_trashed_at(stamp: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(stamp)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

/// True when a trashed row's stamp is older than the retention window. A row
/// with no stamp (trashed locally, not yet round-tripped) never expires.
pub(crate) fn is_expired(
    trashed_at: Option<&str>,
    now: DateTime<Utc>,
    retention_days: u32,
) -> bool {
    trashed_at
        .and_then(parse_trashed_at)
        .is_some_and(|stamp| now - stamp > Duration::days(i64::from(retention_days)))
}

/// Whole days since the row was trashed (`None` without a stamp).
pub(crate) fn days_in_trash(trashed_at: Option<&str>, now: DateTime<Utc>) -> Option<i64> {
    trashed_at
        .and_then(parse_trashed_at)
        .map(|stamp| (now - stamp).num_days().max(0))
}

/// Whole days left before the row purges (`None` without a stamp).
pub(crate) fn days_until_purge(
    trashed_at: Option<&str>,
    now: DateTime<Utc>,
    retention_days: u32,
) -> Option<i64> {
    days_in_trash(trashed_at, now).map(|age| (i64::from(retention_days) - age).max(0))
}

pub(crate) const fn task_is_live(task: &Task) -> bool {
    !task.is_trashed
}

pub(crate) const fn project_is_live(project: &Project) -> bool {
    !project.is_trashed
}

/// Trashed and still inside the retention window — the Trash view's set.
pub(crate) fn task_is_visible_trashed(
    task: &Task,
    now: DateTime<Utc>,
    retention_days: u32,
) -> bool {
    task.is_trashed && !is_expired(task.trashed_at.as_deref(), now, retention_days)
}

pub(crate) fn project_is_visible_trashed(
    project: &Project,
    now: DateTime<Utc>,
    retention_days: u32,
) -> bool {
    project.is_trashed && !is_expired(project.trashed_at.as_deref(), now, retention_days)
}

/// Split a task list into `(live, visible_trashed)`. Expired rows are
/// dropped from both halves.
pub(crate) fn partition_tasks(
    tasks: Vec<Task>,
    now: DateTime<Utc>,
    retention_days: u32,
) -> (Vec<Task>, Vec<Task>) {
    let mut live = Vec::new();
    let mut trashed = Vec::new();
    for task in tasks {
        if task_is_live(&task) {
            live.push(task);
        } else if task_is_visible_trashed(&task, now, retention_days) {
            trashed.push(task);
        }
    }
    (live, trashed)
}

/// Split a project list into `(live, visible_trashed)`; expired rows dropped.
pub(crate) fn partition_projects(
    projects: Vec<Project>,
    now: DateTime<Utc>,
    retention_days: u32,
) -> (Vec<Project>, Vec<Project>) {
    let mut live = Vec::new();
    let mut trashed = Vec::new();
    for project in projects {
        if project_is_live(&project) {
            live.push(project);
        } else if project_is_visible_trashed(&project, now, retention_days) {
            trashed.push(project);
        }
    }
    (live, trashed)
}

/// Trash-view ordering key: `trashed_at` descending, with unstamped rows
/// (trashed locally, not yet round-tripped) first.
pub(crate) fn cmp_trashed_newest_first(a: Option<&str>, b: Option<&str>) -> std::cmp::Ordering {
    match (a, b) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Less,
        (Some(_), None) => std::cmp::Ordering::Greater,
        (Some(a), Some(b)) => b.cmp(a),
    }
}

/// Batch-root rule (mirrors `TrashService` server-side): a project is always
/// a root; a task is a root iff neither its parent nor its project is in the
/// same batch.
pub(crate) fn task_is_batch_root(
    task: &Task,
    batch_tasks: &[&Task],
    batch_projects: &[&Project],
) -> bool {
    let parent_in_batch = task
        .parent_id
        .as_deref()
        .is_some_and(|pid| batch_tasks.iter().any(|t| t.id == pid));
    let project_in_batch = task
        .project_id
        .as_deref()
        .is_some_and(|pid| batch_projects.iter().any(|p| p.id == pid));
    !parent_in_batch && !project_in_batch
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 9, 7, 12, 0, 0).unwrap()
    }

    fn task(id: &str, trashed: bool, stamp: Option<&str>) -> Task {
        Task {
            id: id.to_string(),
            title: id.to_string(),
            is_trashed: trashed,
            trashed_at: stamp.map(str::to_string),
            ..Task::default()
        }
    }

    fn project(id: &str, trashed: bool, stamp: Option<&str>) -> Project {
        Project {
            id: id.to_string(),
            name: id.to_string(),
            is_trashed: trashed,
            trashed_at: stamp.map(str::to_string),
            ..Project::default()
        }
    }

    #[test]
    fn retention_resolves_server_then_config_then_default() {
        assert_eq!(resolve_retention_days(Some(14), Some(45)), 14);
        assert_eq!(resolve_retention_days(None, Some(45)), 45);
        assert_eq!(resolve_retention_days(None, None), DEFAULT_RETENTION_DAYS);
    }

    #[test]
    fn expiry_is_strictly_older_than_the_window() {
        let n = now();
        assert!(!is_expired(None, n, 30));
        assert!(!is_expired(Some("2026-09-01T12:00:00+00:00"), n, 30));
        assert!(!is_expired(Some("2026-08-08T12:00:00+00:00"), n, 30)); // exactly 30d
        assert!(is_expired(Some("2026-08-08T11:59:59+00:00"), n, 30));
        assert!(
            !is_expired(Some("not a date"), n, 30),
            "garbage never sweeps"
        );
    }

    #[test]
    fn age_and_purge_countdown() {
        let n = now();
        assert_eq!(days_in_trash(Some("2026-09-04T12:00:00+00:00"), n), Some(3));
        assert_eq!(
            days_until_purge(Some("2026-09-04T12:00:00+00:00"), n, 30),
            Some(27)
        );
        assert_eq!(days_in_trash(None, n), None);
        assert_eq!(days_until_purge(None, n, 30), None);
        // Clamped at zero on both sides.
        assert_eq!(days_in_trash(Some("2026-09-08T12:00:00+00:00"), n), Some(0));
        assert_eq!(
            days_until_purge(Some("2026-06-01T12:00:00+00:00"), n, 30),
            Some(0)
        );
    }

    #[test]
    fn partition_drops_expired_and_keeps_unstamped() {
        let (live, trashed) = partition_tasks(
            vec![
                task("live", false, None),
                task("fresh", true, Some("2026-09-06T12:00:00+00:00")),
                task("unstamped", true, None),
                task("expired", true, Some("2026-01-01T12:00:00+00:00")),
            ],
            now(),
            30,
        );
        assert_eq!(
            live.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["live"]
        );
        assert_eq!(
            trashed.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["fresh", "unstamped"]
        );

        let (live, trashed) = partition_projects(
            vec![
                project("live", false, None),
                project("expired", true, Some("2026-01-01T12:00:00+00:00")),
                project("fresh", true, None),
            ],
            now(),
            30,
        );
        assert_eq!(live.len(), 1);
        assert_eq!(trashed.len(), 1);
        assert_eq!(trashed[0].id, "fresh");
    }

    #[test]
    fn newest_first_with_unstamped_leading() {
        let mut stamps = vec![
            Some("2026-09-01T00:00:00+00:00"),
            None,
            Some("2026-09-05T00:00:00+00:00"),
        ];
        stamps.sort_by(|a, b| cmp_trashed_newest_first(*a, *b));
        assert_eq!(
            stamps,
            vec![
                None,
                Some("2026-09-05T00:00:00+00:00"),
                Some("2026-09-01T00:00:00+00:00"),
            ]
        );
    }

    #[test]
    fn batch_root_rule() {
        let p = project("p", true, None);
        let mut parent = task("parent", true, None);
        parent.project_id = Some("p".to_string());
        let mut child = task("child", true, None);
        child.parent_id = Some("parent".to_string());
        let mut orphan = task("orphan", true, None);
        orphan.project_id = Some("other".to_string());
        let tasks = [&parent, &child, &orphan];

        assert!(
            !task_is_batch_root(&parent, &tasks, &[&p]),
            "project in batch"
        );
        assert!(
            task_is_batch_root(&parent, &tasks, &[]),
            "project not in batch"
        );
        assert!(!task_is_batch_root(&child, &tasks, &[]), "parent in batch");
        assert!(task_is_batch_root(&orphan, &tasks, &[&p]));
    }

    #[test]
    fn headless_query_data_sees_live_rows_only() {
        use crate::core::workspace::WorkspaceData;
        use crate::query::{QueryData, views};
        let mut live = task("live", false, None);
        live.is_in_today = true;
        let mut binned = task("binned", true, Some("2026-09-06T00:00:00+00:00"));
        binned.is_in_today = true;
        let data = QueryData::from_workspace(
            WorkspaceData {
                tasks: vec![live, binned],
                projects: vec![
                    project("p-live", false, None),
                    project("p-binned", true, None),
                ],
                ..WorkspaceData::default()
            },
            30,
        );
        assert_eq!(data.tasks.len(), 1);
        assert_eq!(data.projects.len(), 1);
        assert_eq!(data.projects[0].id, "p-live");
        let today = views::today(&data.tasks);
        assert_eq!(today.len(), 1);
        assert_eq!(today[0].id, "live");
    }

    #[test]
    fn headless_query_data_drops_recurring_templates() {
        use crate::core::workspace::WorkspaceData;
        use crate::query::QueryData;
        let mut template = task("tpl", false, None);
        template.is_template = true;
        template.due_date = Some("2026-12-28".to_string());
        let mut checklist = task("tpl-c", false, None);
        checklist.is_template = true;
        checklist.parent_id = Some("tpl".to_string());
        let mut instance = task("i1", false, None);
        instance.template_id = Some("tpl".to_string());
        instance.due_date = Some("2026-12-28".to_string());
        let data = QueryData::from_workspace(
            WorkspaceData {
                tasks: vec![template, checklist, instance],
                ..WorkspaceData::default()
            },
            30,
        );
        let ids: Vec<&str> = data.tasks.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(
            ids,
            ["i1"],
            "forecast, tasks, tag and counts see instances only"
        );
    }
}
