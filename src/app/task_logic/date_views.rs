//! Date-bucketed views: the Scheduled list (due-date buckets from Today
//! out to "Later") and the Logbook (completed history under the exclusive
//! calendar-period headings of `core::calendar_periods`, with the 90-day
//! sync-window notice), plus the due/completed date parsers
//! they and other views share. Each due bucket is laid out on its own: a
//! matched subtask sits under its matched parent, or under a greyed parent
//! emitted once per bucket (`subtask_membership`).

use chrono::{DateTime, Datelike, TimeZone};

use super::super::{App, DisplayItem, LogbookDateFilter};
use super::subtask_membership::Membership;
use crate::core::calendar_periods::{
    DEFAULT_WEEK_START, LogbookBucket, LogbookRanges, completion_day, logbook_bucket,
};
use crate::core::subtasks::{is_subtask, subtasks_of};
use crate::models::{Project, Task};

/// A logged subtask completed by its parent's "complete all" cascade: its
/// `completed_at` is the logged parent's, byte for byte (`cli-subtasks`
/// *Logbook Rows And Parent Manifest*). It has no row of its own, only a
/// manifest entry, so neither the list nor the sidebar counts it.
pub(in crate::app) fn is_cascaded_into_logged_parent(tasks: &[Task], task: &Task) -> bool {
    task.parent_id.as_deref().is_some_and(|pid| {
        tasks.iter().any(|parent| {
            parent.id == pid
                && parent.is_logged
                && task.completed_at.is_some()
                && parent.completed_at == task.completed_at
        })
    })
}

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

    /// The Logbook date ranges seen from `today`: one rule for the list, the
    /// sidebar counts and the manifest marks (`core::calendar_periods`).
    pub(in crate::app) fn logbook_ranges(today: chrono::NaiveDate) -> LogbookRanges {
        LogbookRanges::new(today, DEFAULT_WEEK_START)
    }

    /// The read-only manifest under an open logged parent: each completed
    /// subtask with its own completion date, marked when that date falls
    /// outside the active filter. Hint rows, so nothing can be done to them.
    fn logbook_manifest<Tz: TimeZone>(
        &self,
        parent: &Task,
        filter: &LogbookDateFilter,
        ranges: &LogbookRanges,
        tz: &Tz,
    ) -> Vec<DisplayItem> {
        let today = ranges.starts.today;
        subtasks_of(&self.data.tasks, &parent.id)
            .into_iter()
            .filter(|t| t.is_completed && !t.is_trashed)
            .map(|t| {
                let date = t
                    .completed_at
                    .as_deref()
                    .and_then(|s| completion_day(s, tz));
                let when = date.map_or_else(String::new, |d| {
                    format!(" · {}", crate::core::date_condense::condensed_day(d, today))
                });
                let outside = date.is_some_and(|d| !ranges.matches(filter, d));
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
        self.grouped_tasks_for_logbook_at(filter, &chrono::Local::now())
    }

    /// The Logbook list seen at `now`, in `now`'s zone: rows in the active
    /// date filter, under exclusive headings (Today, Yesterday, This Week,
    /// Earlier in <month>, Last Month, Older), newest first within each.
    pub(in crate::app) fn grouped_tasks_for_logbook_at<Tz: TimeZone>(
        &self,
        filter: &LogbookDateFilter,
        now: &DateTime<Tz>,
    ) -> Vec<DisplayItem> {
        use chrono::NaiveDate;

        let today = now.date_naive();
        let tz = now.timezone();
        let ranges = Self::logbook_ranges(today);
        let in_range = |completed_at: Option<&String>| -> Option<NaiveDate> {
            let date = completed_at.and_then(|s| completion_day(s, &tz))?;
            ranges.matches(filter, date).then_some(date)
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
                    && !is_cascaded_into_logged_parent(&self.data.tasks, t)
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
        // One heading per non-empty bucket, in list order. Grouped by bucket,
        // not by runs of the sorted list, so a day after today (clock skew,
        // bucketed This Week) can never open a second "This Week".
        let mut buckets: Vec<(LogbookBucket, Vec<LogbookRow<'_>>)> = LogbookBucket::ORDER
            .into_iter()
            .map(|b| (b, Vec::new()))
            .collect();
        for (row, date, _) in rows {
            let bucket = logbook_bucket(date, today, DEFAULT_WEEK_START);
            if let Some((_, members)) = buckets.iter_mut().find(|(b, _)| *b == bucket) {
                members.push(row);
            }
        }
        let mut first = true;
        for (bucket, members) in buckets.into_iter().filter(|(_, m)| !m.is_empty()) {
            if !std::mem::take(&mut first) {
                items.push(DisplayItem::Spacer);
            }
            items.push(DisplayItem::DateHeader(bucket.heading(today)));
            for row in members {
                self.push_logbook_row(&mut items, row, filter, &ranges, &tz);
            }
        }

        items
    }

    fn push_logbook_row<Tz: TimeZone>(
        &self,
        items: &mut Vec<DisplayItem>,
        row: LogbookRow<'_>,
        filter: &LogbookDateFilter,
        ranges: &LogbookRanges,
        tz: &Tz,
    ) {
        match row {
            LogbookRow::Task(task) => {
                items.push(DisplayItem::Task(Box::new(task.clone())));
                if self.task_list.open_logbook_manifests.contains(&task.id) {
                    items.extend(self.logbook_manifest(task, filter, ranges, tz));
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

    /// True when a logbook date filter's range reaches further back than the
    /// server sync window ([`Self::LOGBOOK_SYNC_WINDOW_DAYS`]) — history
    /// beyond that never arrives locally, so the view shows a notice.
    pub(crate) fn logbook_filter_exceeds_sync_window(
        filter: &LogbookDateFilter,
        today: chrono::NaiveDate,
    ) -> bool {
        match filter {
            // At most ~62 days back (the 1st of last month, or the week's
            // first day when that is earlier): always in window.
            LogbookDateFilter::ThisWeek
            | LogbookDateFilter::ThisMonth
            | LogbookDateFilter::LastMonth => false,
            // Year so far starts on 1 January (or the week's first day when
            // the week began last year) and leaves the window once >90 days old.
            LogbookDateFilter::YearSoFar => Self::logbook_ranges(today)
                .earliest(filter)
                .is_none_or(|start| {
                    today - start > chrono::Duration::days(Self::LOGBOOK_SYNC_WINDOW_DAYS)
                }),
            LogbookDateFilter::LastYear | LogbookDateFilter::Older | LogbookDateFilter::All => true,
        }
    }

    /// Depth of completed-task history the backend sync keeps available.
    pub(crate) const LOGBOOK_SYNC_WINDOW_DAYS: i64 = 90;

    /// A completion stamp's local calendar day (`core::calendar_periods::
    /// completion_day` in the machine's zone).
    pub(in crate::app) fn parse_completed_date(value: &str) -> Option<chrono::NaiveDate> {
        completion_day(value, &chrono::Local)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use crate::app::{App, DisplayItem, LogbookDateFilter};

    /// Noon UTC on `day`: a pinned clock whose zone is the stamps' own.
    fn noon(day: chrono::NaiveDate) -> chrono::DateTime<chrono::Utc> {
        day.and_hms_opt(12, 0, 0).unwrap().and_utc()
    }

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
        let completed = chrono::Utc::now().to_rfc3339();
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
        let completed = chrono::Utc::now().to_rfc3339();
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
        // Seen from Sat 21 March: the parent was yesterday, the early
        // subtask earlier in the month.
        let today = chrono::NaiveDate::from_ymd_opt(2026, 3, 21).unwrap();
        let items = app.grouped_tasks_for_logbook_at(&LogbookDateFilter::All, &noon(today));
        assert_eq!(
            headers_and_ids(&items),
            ["# Yesterday", "p", "# Earlier in March", "early"]
        );
    }

    /// Spec `cli-calendar-periods` "Headings when the week began last month"
    /// and "The month remainder heading".
    #[test]
    fn logbook_headings_are_exclusive_calendar_buckets() {
        let done = |id: &str, at: &str| {
            test_task(
                id,
                serde_json::json!({"title": id, "isCompleted": true, "isLogged": true, "completedAt": at}),
            )
        };
        let app = app_with_tasks(vec![
            done("today", "2026-10-02T08:00:00+00:00"),
            done("mon", "2026-09-28T10:00:00+00:00"),
            done("sep10", "2026-09-10T10:00:00+00:00"),
            done("aug", "2026-08-15T10:00:00+00:00"),
            done("thu", "2026-10-01T10:00:00+00:00"),
        ]);
        let friday = chrono::NaiveDate::from_ymd_opt(2026, 10, 2).unwrap();
        let items = app.grouped_tasks_for_logbook_at(&LogbookDateFilter::All, &noon(friday));
        assert_eq!(
            headers_and_ids(&items),
            [
                "# Today",
                "today",
                "# Yesterday",
                "thu",
                "# This Week",
                "mon",
                "# Last Month",
                "sep10",
                "# Older",
                "aug"
            ]
        );
        let tuesday = chrono::NaiveDate::from_ymd_opt(2026, 10, 20).unwrap();
        let items = app.grouped_tasks_for_logbook_at(&LogbookDateFilter::ThisMonth, &noon(tuesday));
        assert_eq!(
            headers_and_ids(&items),
            ["# Earlier in October", "today", "thu"]
        );
    }

    /// A completion dated after today (clock skew) joins This Week; it never
    /// opens a second "This Week" heading.
    #[test]
    fn logbook_a_future_completion_shares_the_this_week_heading() {
        let app = app_with_tasks(vec![
            test_task(
                "ahead",
                serde_json::json!({"isCompleted": true, "isLogged": true, "completedAt": "2026-10-03T10:00:00+00:00"}),
            ),
            test_task(
                "mon",
                serde_json::json!({"isCompleted": true, "isLogged": true, "completedAt": "2026-09-28T10:00:00+00:00"}),
            ),
        ]);
        let friday = chrono::NaiveDate::from_ymd_opt(2026, 10, 2).unwrap();
        let items = app.grouped_tasks_for_logbook_at(&LogbookDateFilter::All, &noon(friday));
        assert_eq!(headers_and_ids(&items), ["# This Week", "ahead", "mon"]);
    }

    /// The list and the sidebar badge share one rule: every filter's badge
    /// equals the rows it lists, a week that began last month included.
    #[test]
    fn logbook_sidebar_counts_match_the_list() {
        use crate::app::SidebarItem;
        let done = |id: &str, at: &str| {
            test_task(
                id,
                serde_json::json!({"title": id, "isCompleted": true, "isLogged": true, "completedAt": at}),
            )
        };
        let app = app_with_tasks(vec![
            done("mon", "2026-09-28T10:00:00+00:00"),
            done("sun", "2026-09-27T10:00:00+00:00"),
            done("first", "2026-10-01T00:00:00+00:00"),
            done("dec", "2025-12-31T23:59:59+00:00"),
            done("old", "2024-06-01T10:00:00+00:00"),
            // "Complete all" on parent `p`: its two subtasks carry the
            // parent's exact stamp and have no rows (nor counts) of their own.
            done("p", "2026-09-28T12:00:00+00:00"),
            test_task(
                "p-a",
                serde_json::json!({"parentId": "p", "isCompleted": true, "isLogged": true,
                    "completedAt": "2026-09-28T12:00:00+00:00"}),
            ),
            test_task(
                "p-b",
                serde_json::json!({"parentId": "p", "isCompleted": true, "isLogged": true,
                    "completedAt": "2026-09-28T12:00:00+00:00"}),
            ),
        ]);
        let friday = chrono::NaiveDate::from_ymd_opt(2026, 10, 2).unwrap();
        let sidebar =
            App::build_logbook_sidebar_at(&app.data.tasks, &app.data.projects, &noon(friday));
        let mut counts = Vec::new();
        for item in sidebar {
            let SidebarItem::LogbookFilter(filter, _, badge) = item else {
                continue;
            };
            let listed =
                displayed_task_ids(&app.grouped_tasks_for_logbook_at(&filter, &noon(friday))).len();
            assert_eq!(badge, listed, "{filter:?}");
            counts.push(badge);
        }
        // This Week, This Month, Last Month, Year So Far, Last Year, Older, All.
        assert_eq!(counts, [3, 3, 3, 4, 1, 1, 6]);
    }

    /// `completedAt` is read as the local day of its instant, as on the web:
    /// in Los Angeles a task done at 18:00 on 1 Oct, stored as 01:00Z on
    /// 2 Oct, is listed under Today with that day, and counted under it.
    #[test]
    fn logbook_completion_day_is_the_local_day_of_the_stamp() {
        use chrono::TimeZone;
        let la = chrono::FixedOffset::west_opt(7 * 3600).unwrap();
        let now = la.with_ymd_and_hms(2026, 10, 1, 20, 0, 0).unwrap();
        let app = app_with_tasks(vec![test_task(
            "evening",
            serde_json::json!({"isCompleted": true, "isLogged": true, "completedAt": "2026-10-02T01:00:00Z"}),
        )]);
        let items = app.grouped_tasks_for_logbook_at(&LogbookDateFilter::All, &now);
        assert_eq!(headers_and_ids(&items), ["# Today", "evening"]);
        // Counts use the local day too: 18:00 on Sun 27 Sep in LA is stored as
        // 01:00Z on Mon 28 Sep, so seen from Fri 2 Oct it is before the week.
        let sunday = app_with_tasks(vec![test_task(
            "sunday",
            serde_json::json!({"isCompleted": true, "isLogged": true, "completedAt": "2026-09-28T01:00:00Z"}),
        )]);
        let friday = la.with_ymd_and_hms(2026, 10, 2, 12, 0, 0).unwrap();
        let sidebar =
            App::build_logbook_sidebar_at(&sunday.data.tasks, &sunday.data.projects, &friday);
        let badge = |f: LogbookDateFilter| {
            sidebar.iter().find_map(|i| match i {
                crate::app::SidebarItem::LogbookFilter(g, _, n) if *g == f => Some(*n),
                _ => None,
            })
        };
        assert_eq!(badge(LogbookDateFilter::ThisWeek), Some(0));
        assert_eq!(badge(LogbookDateFilter::LastMonth), Some(1));
        let items = sunday.grouped_tasks_for_logbook_at(&LogbookDateFilter::All, &friday);
        assert_eq!(headers_and_ids(&items), ["# Last Month", "sunday"]);
        // Seen from 2 Oct in UTC the same stamp is today there too.
        let utc = noon(chrono::NaiveDate::from_ymd_opt(2026, 10, 2).unwrap());
        let items = app.grouped_tasks_for_logbook_at(&LogbookDateFilter::All, &utc);
        assert_eq!(headers_and_ids(&items), ["# Today", "evening"]);
        // A bare date is that day; nonsense is no day.
        let d = chrono::NaiveDate::from_ymd_opt(2026, 9, 30);
        assert_eq!(App::parse_completed_date("2026-09-30"), d);
        assert_eq!(App::parse_completed_date("not a date"), None);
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
            &App::logbook_ranges(today),
            &chrono::Utc,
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
