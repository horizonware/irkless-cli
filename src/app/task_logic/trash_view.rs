//! The Trash view: sidebar (time bands, then one entry per multi-row batch),
//! the task+project list ordered newest-trashed first with same-batch
//! subtasks nested under their parent, and the per-row metadata
//! ("Trashed 3d ago · purges in 27d · Work / Kitchen Refit").
//!
//! Reads only `data.trashed_tasks` / `data.trashed_projects` — the live
//! vectors never contain trashed rows (see `WorkspaceCache`).

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Local, Utc};

use super::super::{App, DisplayItem, SidebarItem, SidebarView, TrashBand};
use crate::models::{Project, Task};
use crate::query::{trash, trash_bands};

/// What the Trash list is narrowed to: a time band, or one batch.
#[derive(Clone, Copy)]
pub(crate) enum TrashScope<'a> {
    Band(TrashBand),
    Batch(&'a str),
}

/// Row metadata for a trashed entity.
pub(crate) struct TrashRowMeta {
    /// `Trashed 3d ago · purges in 27d` (or `Trashed · purges in 30d` when
    /// the server has not stamped the row yet).
    pub timing: String,
    /// Original context (`Inbox`, `Work / Kitchen Refit`, `Logbook`) and
    /// whether that container is itself in the Trash (rendered de-emphasised).
    pub context: Option<(String, bool)>,
}

impl App {
    pub(crate) fn is_trash_view(&self) -> bool {
        self.sidebar.view == SidebarView::Trash
    }

    /// Every visible trashed row, tasks and projects together.
    pub(crate) fn trash_item_count(&self) -> usize {
        self.data.trashed_tasks.len() + self.data.trashed_projects.len()
    }

    /// Every trashed row, projects included.
    pub(crate) fn trashed_ids(&self) -> Vec<String> {
        let tasks = self.data.trashed_tasks.iter().map(|t| &t.id);
        let projects = self.data.trashed_projects.iter().map(|p| &p.id);
        tasks.chain(projects).cloned().collect()
    }

    /// Trashed rows stamped inside `band`, nested ones included (web
    /// `countTrashBands`). Counted live at render so it never goes stale.
    pub(crate) fn trash_band_count(&self, band: TrashBand) -> usize {
        let stamps = self
            .data
            .trashed_tasks
            .iter()
            .map(|t| t.trashed_at.as_deref())
            .chain(
                self.data
                    .trashed_projects
                    .iter()
                    .map(|p| p.trashed_at.as_deref()),
            );
        trash_bands::count_in_band(stamps, band, &Local::now())
    }

    /// Sidebar index of the band row (All when entering Trash).
    pub(crate) fn trash_band_index(&self, band: TrashBand) -> Option<usize> {
        self.sidebar
            .items
            .iter()
            .position(|i| *i == SidebarItem::TrashBand(band))
    }

    /// Sidebar: the time bands (All last), then — under a divider — one
    /// entry per batch with more than one member, labelled by the batch's
    /// root row. Single-row batches are effectively ungrouped.
    pub(crate) fn build_trash_sidebar(&self) -> Vec<SidebarItem> {
        let mut items: Vec<SidebarItem> = self
            .sidebar
            .before_trash
            .is_some()
            .then_some(SidebarItem::TrashBack)
            .into_iter()
            .chain(
                TrashBand::SIDEBAR_ORDER
                    .into_iter()
                    .map(SidebarItem::TrashBand),
            )
            .collect();
        let mut seen: Vec<&str> = Vec::new();
        let mut batches: Vec<(String, String, usize, Option<&str>)> = Vec::new();

        let ordered: Vec<(Option<&str>, Option<&str>)> = self
            .data
            .trashed_projects
            .iter()
            .map(|p| (p.trashed_batch_id.as_deref(), p.trashed_at.as_deref()))
            .chain(
                self.data
                    .trashed_tasks
                    .iter()
                    .map(|t| (t.trashed_batch_id.as_deref(), t.trashed_at.as_deref())),
            )
            .collect();

        for (batch, stamp) in ordered {
            let Some(batch) = batch else { continue };
            if seen.contains(&batch) {
                continue;
            }
            seen.push(batch);
            let projects: Vec<&Project> = self
                .data
                .trashed_projects
                .iter()
                .filter(|p| p.trashed_batch_id.as_deref() == Some(batch))
                .collect();
            let tasks: Vec<&Task> = self
                .data
                .trashed_tasks
                .iter()
                .filter(|t| t.trashed_batch_id.as_deref() == Some(batch))
                .collect();
            let count = projects.len() + tasks.len();
            if count < 2 {
                continue;
            }
            let label = Self::trash_batch_label(&projects, &tasks);
            batches.push((batch.to_string(), label, count, stamp));
        }

        // Newest batch first, like the list itself.
        batches.sort_by(|a, b| trash::cmp_trashed_newest_first(a.3, b.3));
        if !batches.is_empty() {
            items.push(SidebarItem::Divider);
        }
        items.extend(
            batches
                .into_iter()
                .map(|(id, label, count, _)| SidebarItem::TrashBatch(id, label, count)),
        );
        items
    }

    /// Batch label = the root row's name (project first; else the task whose
    /// parent and project are both outside the batch).
    fn trash_batch_label(projects: &[&Project], tasks: &[&Task]) -> String {
        if let Some(p) = projects.first() {
            return p.name.clone();
        }
        tasks
            .iter()
            .find(|t| trash::task_is_batch_root(t, tasks, projects))
            .or(tasks.first())
            .map_or_else(|| "Batch".to_string(), |t| t.title.clone())
    }

    /// A trashed subtask nests under its parent only when the parent is
    /// trashed in the **same** batch (spec *A trashed batch renders
    /// together*); trashed alone, it stays top-level with its own context.
    pub(crate) fn trash_row_is_nested(&self, t: &Task) -> bool {
        let (Some(pid), Some(batch)) = (t.parent_id.as_deref(), t.trashed_batch_id.as_deref())
        else {
            return false;
        };
        self.data
            .trashed_tasks
            .iter()
            .any(|p| p.id == pid && p.trashed_batch_id.as_deref() == Some(batch))
    }

    /// Top-level rows, tasks and projects together, `trashed_at` descending
    /// with unstamped rows first; each task is followed by its same-batch
    /// children. The band (or batch) narrows the top-level rows and nested
    /// rows travel with their parent. The Trash view is not a fold host.
    pub(crate) fn grouped_tasks_for_trash(&self, scope: TrashScope<'_>) -> Vec<DisplayItem> {
        let in_scope = |b: Option<&str>| match scope {
            TrashScope::Batch(wanted) => b == Some(wanted),
            TrashScope::Band(_) => true,
        };

        let mut rows: Vec<(Option<&str>, DisplayItem)> = self
            .data
            .trashed_projects
            .iter()
            .filter(|p| in_scope(p.trashed_batch_id.as_deref()))
            .filter(|p| self.matches_project_filter_input(p))
            .map(|p| {
                (
                    p.trashed_at.as_deref(),
                    DisplayItem::TrashedProject(Box::new(p.clone())),
                )
            })
            .collect();
        rows.extend(
            self.data
                .trashed_tasks
                .iter()
                .filter(|t| in_scope(t.trashed_batch_id.as_deref()))
                .filter(|t| !self.trash_row_is_nested(t))
                .filter(|t| self.matches_filter_input(t))
                .filter(|t| !self.filters.flagged || t.is_flagged)
                .filter(|t| !self.filters.overdue || t.is_overdue)
                .map(|t| {
                    (
                        t.trashed_at.as_deref(),
                        DisplayItem::Task(Box::new(t.clone())),
                    )
                }),
        );
        if self.trash_item_count() == 0 {
            return vec![DisplayItem::Hint(self.trash_empty_hint())];
        }
        rows.sort_by(|a, b| trash::cmp_trashed_newest_first(a.0, b.0));
        if let TrashScope::Band(band) = scope {
            rows = trash_bands::filter_top_level(rows, |r| r.0, band, &Local::now());
        }
        if rows.is_empty() {
            return vec![DisplayItem::Hint(trash_band_empty_hint(scope))];
        }
        let children = self.nested_trash_children();
        let mut seen = HashSet::new();
        let mut items = Vec::with_capacity(rows.len());
        for (_, item) in rows {
            let parent = match &item {
                DisplayItem::Task(t) => Some(t.id.clone()),
                _ => None,
            };
            items.push(item);
            if let Some(parent) = parent {
                push_nested_trash_children(&parent, &children, &mut seen, &mut items);
            }
        }
        items
    }

    /// Same-batch trashed children by parent id, last-ranked first (the order
    /// `push_nested_trash_children` takes them off its stack).
    fn nested_trash_children(&self) -> HashMap<&str, Vec<&Task>> {
        let mut children: HashMap<&str, Vec<&Task>> = HashMap::new();
        for task in &self.data.trashed_tasks {
            if let Some(parent) = task.parent_id.as_deref()
                && self.trash_row_is_nested(task)
            {
                children.entry(parent).or_default().push(task);
            }
        }
        for nested in children.values_mut() {
            nested.sort_by(|a, b| crate::core::rank::compare_by_rank(*a, *b));
            nested.reverse();
        }
        children
    }

    fn matches_project_filter_input(&self, project: &Project) -> bool {
        self.filters.input.is_empty()
            || project
                .name
                .to_lowercase()
                .contains(&self.filters.input.to_lowercase())
    }

    fn trash_timing(&self, trashed_at: Option<&str>, now: DateTime<Utc>) -> String {
        let retention = self.sync.trash_retention_days;
        match (
            trash::days_in_trash(trashed_at, now),
            trash::days_until_purge(trashed_at, now, retention),
        ) {
            (Some(0), Some(left)) => format!("Trashed today · purges in {left}d"),
            (Some(age), Some(left)) => format!("Trashed {age}d ago · purges in {left}d"),
            _ => format!("Trashed · purges in {retention}d"),
        }
    }

    /// Original context of a trashed task: GTD list, `Area / Project`, or
    /// Logbook. The flag says whether the container is itself trashed.
    fn task_original_context(&self, t: &Task) -> Option<(String, bool)> {
        if t.is_logged {
            return Some(("Logbook".to_string(), false));
        }
        if let Some(pid) = t.project_id.as_deref() {
            let live = self.data.projects.iter().find(|p| p.id == pid);
            let binned = self.data.trashed_projects.iter().find(|p| p.id == pid);
            if let Some(p) = live.or(binned) {
                let area = p
                    .area_id
                    .as_deref()
                    .and_then(|aid| self.data.areas.iter().find(|a| a.id == aid))
                    .map(|a| a.name.as_str());
                let label =
                    area.map_or_else(|| p.name.clone(), |area| format!("{area} / {}", p.name));
                return Some((label, binned.is_some()));
            }
        }
        if let Some(a) = t
            .area_id
            .as_deref()
            .and_then(|aid| self.data.areas.iter().find(|a| a.id == aid))
        {
            return Some((a.name.clone(), false));
        }
        let list = if t.is_in_inbox {
            "Inbox"
        } else if t.is_in_today {
            "Today"
        } else if t.is_in_someday_maybe {
            "Someday"
        } else if t.is_waiting_for {
            "Waiting"
        } else if t.is_delegated {
            "Delegated"
        } else if t.is_scheduled {
            "Upcoming"
        } else if t.is_anytime {
            "Anytime"
        } else {
            return None;
        };
        Some((list.to_string(), false))
    }

    pub(crate) fn trash_meta_for_task(&self, t: &Task) -> TrashRowMeta {
        let now = Utc::now();
        TrashRowMeta {
            timing: self.trash_timing(t.trashed_at.as_deref(), now),
            context: self.task_original_context(t),
        }
    }

    pub(crate) fn trash_meta_for_project(&self, p: &Project) -> TrashRowMeta {
        let now = Utc::now();
        let context = p
            .area_id
            .as_deref()
            .and_then(|aid| self.data.areas.iter().find(|a| a.id == aid))
            .map(|a| (a.name.clone(), false));
        TrashRowMeta {
            timing: self.trash_timing(p.trashed_at.as_deref(), now),
            context,
        }
    }

    /// Empty-state copy for the Trash view.
    pub(crate) fn trash_empty_hint(&self) -> String {
        format!(
            "Trash is empty. Deleted tasks and projects stay here for {} days.",
            self.sync.trash_retention_days
        )
    }
}

/// Empty-state copy when Trash has rows but none in the selected band.
fn trash_band_empty_hint(scope: TrashScope<'_>) -> String {
    let when = match scope {
        TrashScope::Band(TrashBand::LastHour) => "in the last hour",
        TrashScope::Band(TrashBand::Today) => "today",
        TrashScope::Band(TrashBand::ThisWeek) => "this week",
        TrashScope::Band(TrashBand::ThisMonth) => "this month",
        TrashScope::Band(TrashBand::Older) => "before this month",
        TrashScope::Band(TrashBand::All) | TrashScope::Batch(_) => "here",
    };
    format!("Nothing trashed {when}.")
}

/// Append the rows nested under `parent`, depth-first. An id in `seen` is not
/// listed again, so repeated ids and parent loops end.
fn push_nested_trash_children<'a>(
    parent: &str,
    children: &HashMap<&str, Vec<&'a Task>>,
    seen: &mut HashSet<&'a str>,
    items: &mut Vec<DisplayItem>,
) {
    let mut pending = children.get(parent).cloned().unwrap_or_default();
    while let Some(child) = pending.pop() {
        if child.id == parent || !seen.insert(&child.id) {
            continue;
        }
        items.push(DisplayItem::Task(Box::new(child.clone())));
        pending.extend(children.get(child.id.as_str()).into_iter().flatten());
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{app_with_tasks, test_area, test_project, test_task};
    use super::TrashScope;
    use crate::app::{App, DisplayItem, SidebarItem, SidebarView, TrashBand};
    use crate::models::{Project, Task};

    const ALL: TrashScope<'static> = TrashScope::Band(TrashBand::All);

    fn trashed_task(id: &str, stamp: Option<&str>, batch: &str, extra: serde_json::Value) -> Task {
        let mut t = test_task(id, extra);
        t.is_trashed = true;
        t.trashed_at = stamp.map(str::to_string);
        t.trashed_batch_id = Some(batch.to_string());
        t
    }

    /// A trash stamp inside the 30-day retention whatever today is: loading
    /// purges rows past it against the wall clock.
    fn days_ago(days: i64) -> String {
        (chrono::Utc::now() - chrono::Duration::days(days)).to_rfc3339()
    }

    fn trash_app(tasks: Vec<Task>, projects: Vec<Project>) -> App {
        let mut app = app_with_tasks(tasks);
        app.replace_projects(projects);
        app.sidebar.view = SidebarView::Trash;
        app.rebuild_sidebar();
        app.select_trash_band(TrashBand::All);
        app
    }

    fn ids(items: &[DisplayItem]) -> Vec<String> {
        items
            .iter()
            .map(|i| match i {
                DisplayItem::Task(t) => t.id.clone(),
                DisplayItem::TrashedProject(p) => p.id.clone(),
                other => format!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn trashed_rows_are_partitioned_out_of_the_live_cache() {
        let app = trash_app(
            vec![
                test_task("live", serde_json::json!({"isInInbox": true})),
                trashed_task(
                    "gone",
                    Some(&days_ago(12)),
                    "b1",
                    serde_json::json!({"isInInbox": true}),
                ),
            ],
            vec![],
        );
        assert_eq!(app.data.tasks.len(), 1);
        assert_eq!(app.data.tasks[0].id, "live");
        assert_eq!(app.data.trashed_tasks.len(), 1);
        assert_eq!(app.data.trashed_tasks[0].id, "gone");
    }

    #[test]
    fn trash_list_is_flat_newest_first_with_unstamped_leading() {
        let mut p = test_project("p1", "Kitchen", None);
        p.is_trashed = true;
        p.trashed_at = Some(days_ago(10));
        let app = trash_app(
            vec![
                trashed_task("old", Some(&days_ago(12)), "a", serde_json::json!({})),
                trashed_task("new", Some(&days_ago(8)), "b", serde_json::json!({})),
                trashed_task("unstamped", None, "c", serde_json::json!({})),
            ],
            vec![p],
        );
        let items = app.grouped_tasks_for_trash(ALL);
        assert_eq!(ids(&items), ["unstamped", "new", "p1", "old"]);
        assert!(
            items
                .iter()
                .all(|i| matches!(i, DisplayItem::Task(_) | DisplayItem::TrashedProject(_))),
            "no headers or spacers in Trash"
        );
    }

    #[test]
    fn sidebar_lists_all_plus_multi_row_batches_labelled_by_root() {
        let mut p = test_project("p1", "Kitchen Refit", None);
        p.is_trashed = true;
        p.trashed_batch_id = Some("proj-batch".to_string());
        let app = trash_app(
            vec![
                trashed_task(
                    "t1",
                    None,
                    "proj-batch",
                    serde_json::json!({"projectId": "p1"}),
                ),
                trashed_task(
                    "parent",
                    None,
                    "task-batch",
                    serde_json::json!({"title": "Parent"}),
                ),
                trashed_task(
                    "child",
                    None,
                    "task-batch",
                    serde_json::json!({"title": "Child", "parentId": "parent"}),
                ),
                trashed_task("solo", None, "solo-batch", serde_json::json!({})),
            ],
            vec![p],
        );
        let labels: Vec<(String, usize)> = app
            .sidebar
            .items
            .iter()
            .filter_map(|i| match i {
                SidebarItem::TrashBatch(_, label, n) => Some((label.clone(), *n)),
                _ => None,
            })
            .collect();
        assert_eq!(app.sidebar.items[5], SidebarItem::TrashBand(TrashBand::All));
        assert_eq!(
            labels.len(),
            2,
            "single-row batches fall under All: {labels:?}"
        );
        assert!(labels.contains(&("Kitchen Refit".to_string(), 2)));
        assert!(labels.contains(&("Parent".to_string(), 2)));

        let batch_items = app.grouped_tasks_for_trash(TrashScope::Batch("task-batch"));
        assert_eq!(ids(&batch_items).len(), 2);
    }

    fn ago(minutes: i64) -> String {
        (chrono::Utc::now() - chrono::Duration::minutes(minutes)).to_rfc3339()
    }

    #[test]
    fn a_batch_nests_under_its_parent_and_a_lone_subtask_stays_top_level() {
        let app = trash_app(
            vec![
                test_task("live-parent", serde_json::json!({"isInInbox": true})),
                trashed_task("parent", Some(&ago(5)), "b", serde_json::json!({})),
                trashed_task(
                    "child",
                    Some(&ago(5)),
                    "b",
                    serde_json::json!({"parentId": "parent"}),
                ),
                trashed_task(
                    "lone",
                    Some(&ago(1)),
                    "c",
                    serde_json::json!({"parentId": "live-parent"}),
                ),
            ],
            vec![],
        );
        let items = app.grouped_tasks_for_trash(ALL);
        assert_eq!(ids(&items), ["lone", "parent", "child"]);
        let row = |id: &str| app.data.trashed_tasks.iter().find(|t| t.id == id).unwrap();
        assert!(app.trash_row_is_nested(row("child")));
        assert!(!app.trash_row_is_nested(row("lone")), "parent is live");
        assert!(!app.trash_row_is_nested(row("parent")));
    }

    #[test]
    fn bands_filter_top_level_rows_and_children_travel_with_their_parent() {
        let app = trash_app(
            vec![
                trashed_task("parent", Some(&ago(10)), "b", serde_json::json!({})),
                // Child's own stamp is older, but it follows its parent.
                trashed_task(
                    "child",
                    Some(&ago(3 * 24 * 60)),
                    "b",
                    serde_json::json!({"parentId": "parent"}),
                ),
                trashed_task("old", Some(&ago(3 * 24 * 60)), "d", serde_json::json!({})),
            ],
            vec![],
        );
        let last_hour = app.grouped_tasks_for_trash(TrashScope::Band(TrashBand::LastHour));
        assert_eq!(ids(&last_hour), ["parent", "child"]);
        // Counts see every row by its own stamp, nested ones included.
        assert_eq!(app.trash_band_count(TrashBand::LastHour), 1);
        assert_eq!(app.trash_band_count(TrashBand::All), 3);
    }

    #[test]
    fn an_empty_band_names_itself() {
        let app = trash_app(
            vec![trashed_task(
                "old",
                Some(&ago(3 * 24 * 60)),
                "d",
                serde_json::json!({}),
            )],
            vec![],
        );
        let items = app.grouped_tasks_for_trash(TrashScope::Band(TrashBand::LastHour));
        assert!(
            matches!(items.as_slice(), [DisplayItem::Hint(t)] if t == "Nothing trashed in the last hour."),
            "{items:?}"
        );
    }

    #[test]
    fn sidebar_orders_bands_all_last_then_batches_under_a_divider() {
        let app = trash_app(
            vec![
                trashed_task("p", None, "b", serde_json::json!({})),
                trashed_task("c", None, "b", serde_json::json!({"parentId": "p"})),
            ],
            vec![],
        );
        let bands: Vec<&SidebarItem> = app.sidebar.items.iter().take(6).collect();
        let expected: Vec<SidebarItem> = TrashBand::SIDEBAR_ORDER
            .into_iter()
            .map(SidebarItem::TrashBand)
            .collect();
        assert_eq!(bands, expected.iter().collect::<Vec<_>>());
        assert_eq!(app.sidebar.items[6], SidebarItem::Divider);
        assert!(matches!(app.sidebar.items[7], SidebarItem::TrashBatch(..)));
    }

    #[test]
    fn row_meta_reports_timing_and_original_context() {
        let stamp = (chrono::Utc::now() - chrono::Duration::days(3)).to_rfc3339();
        let mut app = trash_app(
            vec![
                trashed_task(
                    "t-inbox",
                    Some(&stamp),
                    "a",
                    serde_json::json!({"isInInbox": true}),
                ),
                trashed_task(
                    "t-log",
                    Some(&stamp),
                    "b",
                    serde_json::json!({"isLogged": true}),
                ),
                trashed_task(
                    "t-proj",
                    Some(&stamp),
                    "c",
                    serde_json::json!({"projectId": "p1"}),
                ),
                trashed_task(
                    "t-binned",
                    Some(&stamp),
                    "d",
                    serde_json::json!({"projectId": "p2"}),
                ),
            ],
            vec![test_project("p1", "Kitchen", Some("a1")), {
                let mut p = test_project("p2", "Binned", None);
                p.is_trashed = true;
                p
            }],
        );
        app.data.areas = vec![test_area("a1", "Work")];
        app.sync.trash_retention_days = 30;
        let t = |id: &str| {
            app.data
                .trashed_tasks
                .iter()
                .find(|t| t.id == id)
                .unwrap()
                .clone()
        };

        let m = app.trash_meta_for_task(&t("t-inbox"));
        assert_eq!(m.timing, "Trashed 3d ago · purges in 27d");
        assert_eq!(m.context, Some(("Inbox".to_string(), false)));
        assert_eq!(
            app.trash_meta_for_task(&t("t-log")).context,
            Some(("Logbook".to_string(), false))
        );
        assert_eq!(
            app.trash_meta_for_task(&t("t-proj")).context,
            Some(("Work / Kitchen".to_string(), false))
        );
        assert_eq!(
            app.trash_meta_for_task(&t("t-binned")).context,
            Some(("Binned".to_string(), true)),
            "container itself trashed → de-emphasised"
        );
    }

    #[test]
    fn trash_view_is_not_reorderable_and_names_its_pane() {
        let app = trash_app(
            vec![trashed_task("t", None, "a", serde_json::json!({}))],
            vec![],
        );
        assert!(!app.is_reorderable_view());
        assert_eq!(app.get_current_context_name(), "Trash");
        assert_eq!(app.current_view_key(), "trash");
    }

    #[test]
    fn expired_rows_never_reach_the_trash_view() {
        let app = trash_app(
            vec![trashed_task(
                "stale",
                Some("2020-01-01T00:00:00+00:00"),
                "a",
                serde_json::json!({}),
            )],
            vec![],
        );
        assert!(app.data.trashed_tasks.is_empty());
        let items = app.grouped_tasks_for_trash(ALL);
        assert!(
            matches!(items.as_slice(), [DisplayItem::Hint(text)] if text.contains("30 days")),
            "empty state hint only: {items:?}"
        );
    }

    #[test]
    fn trashed_rows_are_absent_from_counts_search_forecast_and_sidebar() {
        // A LOCAL-today date: `Utc::now()` fell on yesterday's forecast day
        // between local midnight and UTC midnight (BST), failing the test.
        let due = format!("{}T00:00:00Z", chrono::Local::now().format("%Y-%m-%d"));
        let mut app = trash_app(
            vec![
                test_task(
                    "live",
                    serde_json::json!({"isInInbox": true, "dueDate": due, "title": "needle live"}),
                ),
                trashed_task(
                    "gone",
                    None,
                    "b1",
                    serde_json::json!({"isInInbox": true, "dueDate": due, "title": "needle gone"}),
                ),
            ],
            vec![test_project("p-live", "Kitchen", Some("a1")), {
                let mut p = test_project("p-binned", "Binned", Some("a1"));
                p.is_trashed = true;
                p
            }],
        );
        app.data.areas = vec![test_area("a1", "Work")];

        // Sidebar counts see live rows only.
        assert_eq!(app.gtd_box_counts(|t| t.is_in_inbox), (1, 0));

        // Search lists trashed rows only as marked Trashed results, never as
        // live ones.
        app.search.query = "needle".to_string();
        app.update_search_results();
        let hits: Vec<String> = app
            .search
            .results
            .iter()
            .filter_map(|r| match r {
                crate::app::SearchResult::Task(t) => Some(t.id.clone()),
                crate::app::SearchResult::Project(p) => Some(p.id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(hits, ["live"]);
        app.search.query = "binned".to_string();
        app.update_search_results();
        assert!(
            matches!(
                app.search.results.as_slice(),
                [crate::app::SearchResult::TrashedProject(p)] if p.id == "p-binned"
            ),
            "trashed project only as a Trashed result"
        );

        // Forecast strip iterates the live cache.
        app.sidebar.view = SidebarView::Forecast;
        app.rebuild_sidebar();
        let forecast_ids: Vec<String> = app
            .get_forecast_tasks()
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Task(t) => Some(t.id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(forecast_ids, ["live"]);

        // Lists sidebar shows the live project only.
        app.sidebar.view = SidebarView::Lists;
        app.rebuild_sidebar();
        let projects: Vec<&str> = app
            .sidebar
            .items
            .iter()
            .filter_map(|i| match i {
                SidebarItem::Project(id) => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(projects, ["p-live"]);
    }

    #[test]
    fn logged_and_trashed_task_is_trash_not_history() {
        let app = trash_app(
            vec![trashed_task(
                "t",
                None,
                "b",
                serde_json::json!({"isLogged": true, "isCompleted": true, "completedAt": "2026-09-01T00:00:00+00:00"}),
            )],
            vec![],
        );
        assert!(
            app.data.tasks.is_empty(),
            "partitioned out before the logbook sees it"
        );
        assert_eq!(app.grouped_tasks_for_trash(ALL).len(), 1);
        // Belt and braces: the filter refuses it even if it slipped through.
        let t = app.data.trashed_tasks[0].clone();
        assert!(!app.task_passes_filter(&t));
    }
}
