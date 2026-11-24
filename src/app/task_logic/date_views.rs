//! Date-bucketed views: the Scheduled list (due-date buckets from Today
//! out to "Later") and the Logbook (completed history grouped by day, with
//! the 90-day sync-window notice), plus the due/completed date parsers
//! they and other views share. Each due bucket is laid out on its own: a
//! matched subtask sits under its matched parent, or under a greyed parent
//! emitted once per bucket (`subtask_membership`).

use chrono::Datelike;

use super::super::{App, DisplayItem, LogbookDateFilter};
use super::subtask_membership::Membership;
use crate::core::subtasks::{is_subtask, subtasks_of};
use crate::models::{Project, Task};

/// One Logbook row before layout: a logged task or a logged project.
enum LogbookRow<'a> {
    Task(&'a Task),
    Project(&'a Project),
}

impl App {
    pub(super) fn parse_due_date(task: &Task) -> Option<chrono::NaiveDate> {
        task.due_date.as_ref().and_then(|d| {
            chrono::NaiveDate::parse_from_str(d.split('T').next().unwrap_or(d), "%Y-%m-%d").ok()
        })
    }

    pub(super) fn grouped_tasks_for_scheduled(&self) -> Vec<DisplayItem> {
        let today = chrono::Local::now().date_naive();
        let mut due_tasks: Vec<&Task> = self
            .data
            .tasks
            .iter()
            .filter(|t| {
                // A subtask joins the due agenda only with its own placement
                // (`cli-subtasks`), framed per bucket by a greyed parent.
                let admitted = self.task_passes_filter(t)
                    || (self.subtask_admissible(t, Membership::GtdList)
                        && is_subtask(t)
                        && self.subtask_passes_filter(t));
                t.due_date.is_some() && admitted && self.matches_filter_input(t)
            })
            .collect();
        due_tasks.sort_by(|a, b| Self::parse_due_date(a).cmp(&Self::parse_due_date(b)));

        let mut items = Vec::new();
        let mut grouped_ids = std::collections::HashSet::new();
        let end_of_month =
            today.with_day(1).unwrap_or(today) + chrono::Months::new(1) - chrono::Duration::days(1);
        let next_month_start = end_of_month + chrono::Duration::days(1);
        let end_of_next_month = next_month_start.with_day(1).unwrap_or(next_month_start)
            + chrono::Months::new(1)
            - chrono::Duration::days(1);

        for i in 0..7i64 {
            let date = today + chrono::Duration::days(i);
            let label = match i {
                0 => "Today".to_string(),
                1 => "Tomorrow".to_string(),
                _ => date.format("%A, %b %-d").to_string(),
            };
            self.append_due_bucket(&mut items, &mut grouped_ids, &due_tasks, label, |d| {
                d == date
            });
        }

        let day7 = today + chrono::Duration::days(7);
        let day14 = today + chrono::Duration::days(14);
        self.append_due_bucket(
            &mut items,
            &mut grouped_ids,
            &due_tasks,
            "Next Week".to_string(),
            |d| d >= day7 && d < day14,
        );

        if day14 <= end_of_month {
            self.append_due_bucket(
                &mut items,
                &mut grouped_ids,
                &due_tasks,
                "Rest of Month".to_string(),
                |d| d >= day14 && d <= end_of_month,
            );
        }

        self.append_due_bucket(
            &mut items,
            &mut grouped_ids,
            &due_tasks,
            next_month_start.format("%B").to_string(),
            |d| d > end_of_month && d <= end_of_next_month,
        );
        self.append_due_bucket(
            &mut items,
            &mut grouped_ids,
            &due_tasks,
            "Later".to_string(),
            |d| d > end_of_next_month,
        );

        let overdue_tasks: Vec<&Task> = due_tasks
            .iter()
            .copied()
            .filter(|t| {
                !grouped_ids.contains(&t.id) && Self::parse_due_date(t).is_some_and(|d| d < today)
            })
            .collect();
        if overdue_tasks.is_empty() {
            items
        } else {
            let mut overdue_items = vec![DisplayItem::DateHeader("Overdue".to_string())];
            self.layout_group_with_context_parents(&mut overdue_items, &overdue_tasks);
            overdue_items.push(DisplayItem::Spacer);
            overdue_items.extend(items);
            overdue_items
        }
    }

    fn append_due_bucket<F>(
        &self,
        items: &mut Vec<DisplayItem>,
        grouped_ids: &mut std::collections::HashSet<String>,
        due_tasks: &[&Task],
        label: String,
        belongs: F,
    ) where
        F: Fn(chrono::NaiveDate) -> bool,
    {
        let bucket: Vec<&Task> = due_tasks
            .iter()
            .copied()
            .filter(|t| {
                !grouped_ids.contains(&t.id) && Self::parse_due_date(t).is_some_and(&belongs)
            })
            .collect();
        if bucket.is_empty() {
            return;
        }
        if !items.is_empty() {
            items.push(DisplayItem::Spacer);
        }
        items.push(DisplayItem::DateHeader(label));
        for task in &bucket {
            grouped_ids.insert(task.id.clone());
        }
        self.layout_group_with_context_parents(items, &bucket);
    }

    /// Does a completion `date` fall inside the Logbook date `filter`?
    fn logbook_date_matches(
        filter: &LogbookDateFilter,
        date: chrono::NaiveDate,
        today: chrono::NaiveDate,
    ) -> bool {
        use chrono::NaiveDate;

        let days_since_monday = today.weekday().num_days_from_monday();
        let week_start = today - chrono::Duration::days(i64::from(days_since_monday));
        let first_of = |year: i32, month: u32| NaiveDate::from_ymd_opt(year, month, 1);
        let month_start = first_of(today.year(), today.month());
        let last_month_start = if today.month() == 1 {
            first_of(today.year() - 1, 12)
        } else {
            first_of(today.year(), today.month() - 1)
        };
        let year_start = first_of(today.year(), 1);
        let last_year_start = first_of(today.year() - 1, 1);
        let (Some(month_start), Some(last_month_start), Some(year_start), Some(last_year_start)) =
            (month_start, last_month_start, year_start, last_year_start)
        else {
            return true;
        };
        match filter {
            LogbookDateFilter::ThisWeek => date >= week_start,
            LogbookDateFilter::ThisMonth => {
                date.year() == today.year() && date.month() == today.month()
            }
            LogbookDateFilter::LastMonth => date >= last_month_start && date < month_start,
            LogbookDateFilter::YearSoFar => date >= year_start,
            LogbookDateFilter::LastYear => date >= last_year_start && date < year_start,
            LogbookDateFilter::Older => date < last_year_start,
            LogbookDateFilter::All => true,
        }
    }

    /// A logged subtask completed by its parent's "complete all" cascade —
    /// its `completed_at` is the logged parent's, byte for byte (`cli-subtasks`
    /// *Logbook Rows And Parent Manifest*). It has no row of its own, only a
    /// manifest entry.
    fn is_cascaded_into_logged_parent(&self, task: &Task) -> bool {
        task.parent_id.as_deref().is_some_and(|pid| {
            self.data.tasks.iter().any(|parent| {
                parent.id == pid
                    && parent.is_logged
                    && task.completed_at.is_some()
                    && parent.completed_at == task.completed_at
            })
        })
    }

    /// The read-only manifest under an open logged parent: each completed
    /// subtask with its own completion date, marked when that date falls
    /// outside the active filter. Hint rows, so nothing can be done to them.
    fn logbook_manifest(
        &self,
        parent: &Task,
        filter: &LogbookDateFilter,
        today: chrono::NaiveDate,
    ) -> Vec<DisplayItem> {
        subtasks_of(&self.data.tasks, &parent.id)
            .into_iter()
            .filter(|t| t.is_completed && !t.is_trashed)
            .map(|t| {
                let date = t
                    .completed_at
                    .as_deref()
                    .and_then(Self::parse_completed_date);
                let when = date.map_or_else(String::new, |d| {
                    format!(" · {}", crate::core::date_condense::condensed_day(d, today))
                });
                let outside = date.is_some_and(|d| !Self::logbook_date_matches(filter, d, today));
                DisplayItem::Hint(format!(
                    "    \u{21B3} \u{2713} {}{when}{}",
                    t.title,
                    if outside { " (outside range)" } else { "" }
                ))
            })
            .collect()
    }

    /// The tasks of an open logged project, read-only (web: the project row
    /// expands to list them). Rank order; a subtask sits under its parent.
    fn logged_project_manifest(&self, project: &Project) -> Vec<DisplayItem> {
        let mut tasks = Self::logged_project_tasks(&self.data.tasks, &project.id);
        Self::sort_tasks_by_order(&mut tasks);
        let mut items = Vec::new();
        for t in tasks.iter().filter(|t| !is_subtask(t)) {
            items.push(Self::logged_project_manifest_row(t, 0));
            for child in tasks
                .iter()
                .filter(|c| c.parent_id.as_deref() == Some(&t.id))
            {
                items.push(Self::logged_project_manifest_row(child, 1));
            }
        }
        items
    }

    /// Every task a logged project carries into the Logbook with it: its
    /// rows, minus headers (visual dividers) and trashed rows.
    pub(crate) fn logged_project_tasks<'a>(tasks: &'a [Task], project_id: &str) -> Vec<&'a Task> {
        tasks
            .iter()
            .filter(|t| {
                t.project_id.as_deref() == Some(project_id) && !t.is_header() && !t.is_trashed
            })
            .collect()
    }

    fn logged_project_manifest_row(task: &Task, depth: usize) -> DisplayItem {
        let mark = if task.is_completed {
            '\u{2713}'
        } else {
            '\u{25CB}'
        };
        let when = task
            .completed_at
            .as_deref()
            .and_then(Self::parse_completed_date)
            .map_or_else(String::new, |d| {
                let today = crate::core::date_condense::local_today();
                format!(" · {}", crate::core::date_condense::condensed_day(d, today))
            });
        DisplayItem::Hint(format!(
            "    {}\u{21B3} {mark} {}{when}",
            "  ".repeat(depth),
            task.title
        ))
    }

    pub(super) fn grouped_tasks_for_logbook(&self, filter: &LogbookDateFilter) -> Vec<DisplayItem> {
        use chrono::{Local, NaiveDate};

        let today = Local::now().naive_local().date();
        let in_range = |completed_at: Option<&String>| -> Option<NaiveDate> {
            let date = completed_at.and_then(|s| Self::parse_completed_date(s))?;
            Self::logbook_date_matches(filter, date, today).then_some(date)
        };
        // Tasks and logged projects share one date-ordered row list, newest
        // first, so a finished project sits amongst the tasks it finished
        // alongside (web `groupLogbookRows`).
        let mut rows: Vec<(LogbookRow<'_>, NaiveDate, &str)> = self
            .data
            .tasks
            .iter()
            .filter(|t| {
                t.is_logged
                    && self.matches_filter_input(t)
                    && !self.is_cascaded_into_logged_parent(t)
            })
            .filter_map(|t| {
                let date = in_range(t.completed_at.as_ref())?;
                Some((LogbookRow::Task(t), date, t.completed_at.as_deref()?))
            })
            .collect();
        let needle = self.filters.input.to_lowercase();
        rows.extend(
            self.data
                .projects
                .iter()
                .filter(|p| {
                    crate::core::project_state::is_in_logbook(p)
                        && p.name.to_lowercase().contains(&needle)
                })
                .filter_map(|p| {
                    let date = in_range(p.completed_at.as_ref())?;
                    Some((LogbookRow::Project(p), date, p.completed_at.as_deref()?))
                }),
        );
        rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(a.2)));

        let mut items = Vec::new();
        // Sync only carries ~90 days of history — flag filters whose range
        // reaches further back so missing entries aren't read as data loss.
        if Self::logbook_filter_exceeds_sync_window(filter, today) {
            items.push(DisplayItem::Hint(
                "Showing the last 90 days — older history isn't synced to this device".to_string(),
            ));
        }
        let mut current_date: Option<NaiveDate> = None;
        for (row, date, _) in rows {
            if current_date != Some(date) {
                if current_date.is_some() {
                    items.push(DisplayItem::Spacer);
                }
                let label = if date == today {
                    "Today".to_string()
                } else if date == today - chrono::Duration::days(1) {
                    "Yesterday".to_string()
                } else {
                    date.format("%A, %b %-d %Y").to_string()
                };
                items.push(DisplayItem::DateHeader(label));
                current_date = Some(date);
            }
            match row {
                LogbookRow::Task(task) => {
                    items.push(DisplayItem::Task(Box::new(task.clone())));
                    if self.task_list.open_logbook_manifests.contains(&task.id) {
                        items.extend(self.logbook_manifest(task, filter, today));
                    }
                }
                LogbookRow::Project(project) => {
                    items.push(DisplayItem::LoggedProject(Box::new(project.clone())));
                    if self.task_list.open_logbook_manifests.contains(&project.id) {
                        items.extend(self.logged_project_manifest(project));
                    }
                }
            }
        }

        items
    }

    /// True when a logbook date filter's range reaches further back than the
    /// server sync window ([`Self::LOGBOOK_SYNC_WINDOW_DAYS`]) — history
    /// beyond that never arrives locally, so the view shows a notice.
    pub(crate) fn logbook_filter_exceeds_sync_window(
        filter: &LogbookDateFilter,
        today: chrono::NaiveDate,
    ) -> bool {
        use chrono::Datelike;
        match filter {
            // At most ~62 days back (1st of last month) — always in window.
            LogbookDateFilter::ThisWeek
            | LogbookDateFilter::ThisMonth
            | LogbookDateFilter::LastMonth => false,
            // Jan 1 falls out of the window once the year is >90 days old.
            LogbookDateFilter::YearSoFar => chrono::NaiveDate::from_ymd_opt(today.year(), 1, 1)
                .is_none_or(|jan1| {
                    today - jan1 > chrono::Duration::days(Self::LOGBOOK_SYNC_WINDOW_DAYS)
                }),
            LogbookDateFilter::LastYear | LogbookDateFilter::Older | LogbookDateFilter::All => true,
        }
    }

    /// Depth of completed-task history the backend sync keeps available.
    pub(crate) const LOGBOOK_SYNC_WINDOW_DAYS: i64 = 90;

    fn parse_completed_date(value: &str) -> Option<chrono::NaiveDate> {
        use chrono::{NaiveDate, NaiveDateTime};

        NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f%z")
            .or_else(|_| NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%z"))
            .or_else(|_| NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.fZ"))
            .or_else(|_| NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%SZ"))
            .map(|dt| dt.date())
            .ok()
            .or_else(|| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use crate::app::{App, DisplayItem, LogbookDateFilter};

    // ── logbook sync-window notice ───────────────────────────────────────

    #[test]
    fn logbook_window_notice_only_for_filters_reaching_past_90_days() {
        use LogbookDateFilter as F;
        let today = chrono::NaiveDate::from_ymd_opt(2026, 7, 6).unwrap();
        assert!(!App::logbook_filter_exceeds_sync_window(
            &F::ThisWeek,
            today
        ));
        assert!(!App::logbook_filter_exceeds_sync_window(
            &F::ThisMonth,
            today
        ));
        assert!(!App::logbook_filter_exceeds_sync_window(
            &F::LastMonth,
            today
        ));
        // July 6 is >90 days after Jan 1 — year-so-far reaches past the window.
        assert!(App::logbook_filter_exceeds_sync_window(
            &F::YearSoFar,
            today
        ));
        // Early in the year the whole year fits inside the window.
        let early = chrono::NaiveDate::from_ymd_opt(2026, 2, 1).unwrap();
        assert!(!App::logbook_filter_exceeds_sync_window(
            &F::YearSoFar,
            early
        ));
        assert!(App::logbook_filter_exceeds_sync_window(&F::LastYear, today));
        assert!(App::logbook_filter_exceeds_sync_window(&F::Older, today));
        assert!(App::logbook_filter_exceeds_sync_window(&F::All, today));
    }

    #[test]
    fn logbook_all_filter_shows_sync_window_hint() {
        let completed = chrono::Local::now()
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        let app = app_with_tasks(vec![test_task(
            "done",
            serde_json::json!({"isLogged": true, "completedAt": completed}),
        )]);
        let items = app.grouped_tasks_for_logbook(&LogbookDateFilter::All);
        assert!(matches!(items.first(), Some(DisplayItem::Hint(text)) if text.contains("90 days")));
        assert_eq!(displayed_task_ids(&items), vec!["done"]);
    }

    #[test]
    fn logbook_this_week_has_no_sync_window_hint() {
        let completed = chrono::Local::now()
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        let app = app_with_tasks(vec![test_task(
            "done",
            serde_json::json!({"isLogged": true, "completedAt": completed}),
        )]);
        let items = app.grouped_tasks_for_logbook(&LogbookDateFilter::ThisWeek);
        assert!(!items.iter().any(|i| matches!(i, DisplayItem::Hint(_))));
        assert_eq!(displayed_task_ids(&items), vec!["done"]);
    }

    /// Logged parent `p` (20 March) with an earlier-completed subtask `early`
    /// (1 March) and a cascaded one `swept` (the parent's exact time).
    fn logged_family() -> App {
        let parent_time = "2026-03-20T09:30:00+00:00";
        app_with_tasks(vec![
            test_task(
                "p",
                serde_json::json!({"title": "Paint fence", "isCompleted": true, "isLogged": true, "completedAt": parent_time}),
            ),
            test_task(
                "early",
                serde_json::json!({"title": "Buy paint", "parentId": "p", "isCompleted": true, "isLogged": true,
                    "completedAt": "2026-03-01T10:00:00+00:00", "loggedParentTitle": "Paint fence"}),
            ),
            test_task(
                "swept",
                serde_json::json!({"title": "Second coat", "parentId": "p", "isCompleted": true, "isLogged": true,
                    "completedAt": parent_time, "loggedParentTitle": "Paint fence"}),
            ),
        ])
    }

    fn headers_and_ids(items: &[DisplayItem]) -> Vec<String> {
        items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::DateHeader(h) => Some(format!("# {h}")),
                DisplayItem::Task(t) => Some(t.id.clone()),
                DisplayItem::Hint(h) if h.contains('\u{21B3}') => Some(format!("~ {}", h.trim())),
                _ => None,
            })
            .collect()
    }

    /// Spec "Subtask completed earlier keeps its own row" + "Cascaded
    /// subtasks have no rows of their own".
    #[test]
    fn logbook_rows_one_per_genuine_completion_at_its_own_date() {
        let app = logged_family();
        let items = app.grouped_tasks_for_logbook(&LogbookDateFilter::All);
        assert_eq!(
            headers_and_ids(&items),
            [
                "# Friday, Mar 20 2026",
                "p",
                "# Sunday, Mar 1 2026",
                "early"
            ]
        );
    }

    /// Spec "Manifest is read-only": Enter opens a list of hint rows under
    /// the parent, each with its own date; outside-range entries marked.
    #[test]
    fn an_open_manifest_lists_every_completed_subtask_read_only() {
        let mut app = logged_family();
        app.task_list.open_logbook_manifests.insert("p".to_string());
        let items = app.grouped_tasks_for_logbook(&LogbookDateFilter::All);
        let rows = headers_and_ids(&items);
        assert_eq!(rows[1], "p");
        // Condensed against the real today (the fixture dates are 2026).
        let on = |m, d| {
            crate::core::date_condense::condensed_day(
                chrono::NaiveDate::from_ymd_opt(2026, m, d).unwrap(),
                crate::core::date_condense::local_today(),
            )
        };
        assert_eq!(
            rows[2],
            format!("~ \u{21B3} \u{2713} Buy paint · {}", on(3, 1))
        );
        assert_eq!(
            rows[3],
            format!("~ \u{21B3} \u{2713} Second coat · {}", on(3, 20))
        );

        // Filtered to March 20's week only (by date, not the live clock):
        let today = chrono::NaiveDate::from_ymd_opt(2026, 3, 21).unwrap();
        let manifest = app.logbook_manifest(
            app.data.tasks.iter().find(|t| t.id == "p").unwrap(),
            &LogbookDateFilter::ThisWeek,
            today,
        );
        let texts: Vec<String> = manifest
            .iter()
            .map(|i| match i {
                DisplayItem::Hint(h) => h.clone(),
                _ => panic!("manifest rows are read-only hint rows"),
            })
            .collect();
        assert!(texts[0].ends_with("(outside range)"), "{}", texts[0]);
        assert!(!texts[1].ends_with("(outside range)"), "{}", texts[1]);
    }

    #[test]
    fn logbook_search_filters_by_title() {
        let completed = "2026-07-01T10:00:00Z";
        let mut app = app_with_tasks(vec![
            test_task(
                "milk",
                serde_json::json!({"title": "Buy milk", "isLogged": true, "completedAt": completed}),
            ),
            test_task(
                "bike",
                serde_json::json!({"title": "Fix bike", "isLogged": true, "completedAt": completed}),
            ),
        ]);
        app.filters.input = "milk".to_string();
        let items = app.grouped_tasks_for_logbook(&LogbookDateFilter::All);
        assert_eq!(displayed_task_ids(&items), vec!["milk"]);
    }
}
