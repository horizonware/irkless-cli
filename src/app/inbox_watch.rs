//! Session-scoped record of tasks that have left the Inbox view.
//!
//! Filing, deferring or completing an Inbox task makes it disappear from the
//! list with no trace, which is jarring and forces a hunt through the rest of
//! the system to confirm where it went. Every time the workspace snapshot is
//! replaced (`App::replace_tasks` — the single funnel for `app.data.tasks`) the
//! visible-in-Inbox set is recomputed and anything that dropped out is
//! recorded with a human-readable reason. The Inbox view renders the record as
//! a faded "Left Inbox" section beneath the live rows.
//!
//! In-memory only: the record dies with the process (by design), but survives
//! view changes until the user clears it.
//!
//! Entries are grouped Completed / Moved / Deleted
//! (`update-cli-inbox-completion-records`). Trashed tasks are observed too, so
//! a deletion is recorded; a purged task (gone from both lists) drops out.
//!
//! Classification lives in `core::inbox_watch`; this module owns the state, the
//! id→name resolution the core layer can't do, and the observation hook.

use std::collections::HashSet;

use chrono::NaiveDate;

use crate::app::{App, SidebarItem, SidebarView};
use crate::core::inbox_watch::{
    DepartureGroup, InboxDepartureReason, departure_reasons, is_visible_in_inbox,
};
use crate::emoji::normalize_emoji_for_display;
use crate::models::Task;

/// Most departures kept. Older entries fall off the end — the list is a recent
/// -activity aid, not an audit log.
const DEPARTURE_CAP: usize = 50;

/// How many reasons are shown for one departure before the rest are dropped.
const REASONS_SHOWN: usize = 2;

/// One task that left the Inbox, as displayed. Title and reason are snapshots
/// refreshed on every observation, so a task filed and then deferred reads
/// correctly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InboxDeparture {
    pub task_id: String,
    pub title: String,
    pub reason: String,
    pub group: DepartureGroup,
}

/// Session record of Inbox departures (requirement: no persistence across
/// restarts, but survives view changes until cleared).
#[derive(Clone, Debug, Default)]
pub(crate) struct InboxWatchUi {
    /// Ids visible in the Inbox at the last observation — the baseline a
    /// departure is measured against.
    pub visible: HashSet<String>,
    /// Departures, most recent first.
    pub departed: Vec<InboxDeparture>,
    /// `S` toggle. Defaults to shown: the whole point is that the user should
    /// notice the task went somewhere without asking.
    pub show: bool,
}

impl InboxWatchUi {
    pub(crate) fn new() -> Self {
        Self {
            visible: HashSet::new(),
            departed: Vec::new(),
            show: true,
        }
    }

    /// The reason text for `task_id`, if it is currently listed as departed.
    pub(crate) fn reason_for(&self, task_id: &str) -> Option<&str> {
        self.departed
            .iter()
            .find(|d| d.task_id == task_id)
            .map(|d| d.reason.as_str())
    }

    /// Forget every departure. The baseline is kept, so tracking simply
    /// continues from now.
    pub(crate) fn clear(&mut self) {
        self.departed.clear();
    }
}

/// Render a deferred-until date condensed (`5 Aug`, `5 Aug 2027`, `2028`).
fn format_defer_date(date: &str, today: NaiveDate) -> String {
    crate::core::date_condense::condensed(date, today)
}

impl App {
    /// Replace the task snapshot and record any Inbox departures it caused.
    /// The only supported way to assign `app.data.tasks` — going around it silently
    /// loses departures.
    pub(crate) fn replace_tasks(&mut self, tasks: Vec<Task>) {
        let (live, trashed) = crate::query::trash::partition_tasks(
            tasks,
            chrono::Utc::now(),
            self.sync.trash_retention_days,
        );
        self.data.tasks = live;
        self.data.trashed_tasks = trashed;
        self.observe_inbox_departures();
    }

    /// Replace the project snapshot, partitioning trashed projects out of the
    /// live list. The only supported way to assign `app.data.projects`.
    pub(crate) fn replace_projects(&mut self, projects: Vec<crate::models::Project>) {
        let (live, trashed) = crate::query::trash::partition_projects(
            projects,
            chrono::Utc::now(),
            self.sync.trash_retention_days,
        );
        self.data.projects = live;
        self.data.trashed_projects = trashed;
    }

    /// Record the current Inbox contents as the baseline without reporting any
    /// departures — used once at construction.
    pub(crate) fn seed_inbox_watch(&mut self) {
        let today = chrono::Local::now().date_naive();
        self.inbox_watch.visible = self
            .data
            .tasks
            .iter()
            .filter(|t| is_visible_in_inbox(t, &self.data.tasks, today))
            .map(|t| t.id.clone())
            .collect();
    }

    /// True when the Inbox list is the current view.
    pub(crate) fn is_inbox_view(&self) -> bool {
        self.sidebar.view == SidebarView::Lists
            && matches!(
                self.sidebar.items.get(self.sidebar.index),
                Some(SidebarItem::Inbox)
            )
    }

    /// Diff the visible-in-Inbox set against the last observation and fold the
    /// difference into `inbox_watch`.
    ///
    /// Called from `replace_tasks` (store/sync refreshes) and once per mutation
    /// batch in the event loop, which is what catches the optimistic in-place
    /// edits some handlers apply straight to `app.data.tasks`.
    ///
    /// The first call starts from an empty baseline, so app start seeds the set
    /// without reporting the whole Inbox as departed.
    pub(crate) fn observe_inbox_departures(&mut self) {
        let today = chrono::Local::now().date_naive();
        let now_visible: HashSet<String> = self
            .data
            .tasks
            .iter()
            .filter(|t| is_visible_in_inbox(t, &self.data.tasks, today))
            .map(|t| t.id.clone())
            .collect();

        // Newly departed first (most recent at the top), then the entries
        // already on the list in their existing order.
        let mut candidates: Vec<String> = self
            .inbox_watch
            .visible
            .iter()
            .filter(|id| !now_visible.contains(*id))
            .cloned()
            .collect();
        candidates.sort(); // HashSet order is not stable; keep output deterministic
        candidates.extend(self.inbox_watch.departed.iter().map(|d| d.task_id.clone()));

        let mut seen = HashSet::new();
        let mut departed = Vec::new();
        for id in candidates {
            if !seen.insert(id.clone()) || now_visible.contains(&id) {
                continue;
            }
            // Trashed tasks are departures too (Deleted group). A task in
            // neither list was purged, or expired from Trash: nothing to show.
            let Some(task) = self
                .data
                .tasks
                .iter()
                .chain(&self.data.trashed_tasks)
                .find(|t| t.id == id)
            else {
                continue;
            };
            let reasons = departure_reasons(task, &self.data.tasks, today);
            if reasons.is_empty() {
                continue;
            }
            departed.push(InboxDeparture {
                task_id: id,
                title: task.title.clone(),
                reason: self.describe_departure(&reasons, today),
                group: DepartureGroup::of(&reasons),
            });
        }
        departed.truncate(DEPARTURE_CAP);

        self.inbox_watch.departed = departed;
        self.inbox_watch.visible = now_visible;
    }

    /// Human-readable "why it left" text — up to `REASONS_SHOWN` reasons, in
    /// the priority order `departure_reasons` produced, joined by a middle dot.
    ///
    /// A swept task reads "Completed & Logged" (IR-22), one reason in place of
    /// the two.
    fn describe_departure(&self, reasons: &[InboxDepartureReason], today: NaiveDate) -> String {
        let (lead, rest) = match reasons {
            [
                InboxDepartureReason::Completed,
                InboxDepartureReason::Logged,
                rest @ ..,
            ] => (Some("Completed & Logged".to_string()), rest),
            _ => (None, reasons),
        };
        lead.into_iter()
            .chain(
                rest.iter()
                    .map(|reason| self.describe_reason(reason, today)),
            )
            .take(REASONS_SHOWN)
            .collect::<Vec<_>>()
            .join(" · ")
    }

    fn describe_reason(&self, reason: &InboxDepartureReason, today: NaiveDate) -> String {
        match reason {
            InboxDepartureReason::Trashed => "moved to Trash".to_string(),
            InboxDepartureReason::Completed => "completed".to_string(),
            InboxDepartureReason::Logged => "logged".to_string(),
            InboxDepartureReason::Nested => "nested as a subtask".to_string(),
            InboxDepartureReason::Today => "moved to Today".to_string(),
            InboxDepartureReason::SomedayMaybe => "moved to Someday/Maybe".to_string(),
            InboxDepartureReason::WaitingFor => "moved to Waiting For".to_string(),
            InboxDepartureReason::Delegated => "delegated".to_string(),
            InboxDepartureReason::Deferred(date) => {
                format!("deferred to {}", format_defer_date(date, today))
            }
            InboxDepartureReason::Project(id) => {
                let name = self
                    .data
                    .projects
                    .iter()
                    .find(|p| &p.id == id)
                    .map(|p| normalize_emoji_for_display(&p.name));
                name.map_or_else(
                    || "filed to a project".to_string(),
                    |name| format!("filed to {name}"),
                )
            }
            InboxDepartureReason::Area(id) => {
                let name = self
                    .data
                    .areas
                    .iter()
                    .find(|a| &a.id == id)
                    .map(|a| normalize_emoji_for_display(&a.name));
                name.map_or_else(
                    || "filed to an area".to_string(),
                    |name| format!("filed to {name}"),
                )
            }
            InboxDepartureReason::Filed => "moved to Anytime".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        App::new(vec![], vec![], vec![], vec![], None)
    }

    fn inbox_task(id: &str) -> Task {
        Task {
            id: id.into(),
            title: format!("Task {id}"),
            is_in_inbox: true,
            ..Task::default()
        }
    }

    /// Seed the baseline with `tasks` all sitting in the Inbox.
    fn app_watching(tasks: Vec<Task>) -> App {
        let mut app = app();
        app.replace_tasks(tasks);
        app
    }

    fn departed_ids(app: &App) -> Vec<&str> {
        app.inbox_watch
            .departed
            .iter()
            .map(|d| d.task_id.as_str())
            .collect()
    }

    #[test]
    fn nesting_inside_the_inbox_records_no_departure() {
        // What `drag_nest` (J/K/L, Enter) leaves behind: parent_id set and the
        // GTD flags cleared. The row is still on screen under its parent.
        let mut app = app_watching(vec![inbox_task("parent"), inbox_task("child")]);
        let mut tasks = app.data.tasks.clone();
        let child = tasks.iter_mut().find(|t| t.id == "child").expect("child");
        child.parent_id = Some("parent".to_string());
        child.is_in_inbox = false;
        app.replace_tasks(tasks);

        assert!(
            app.inbox_watch.departed.is_empty(),
            "a subtask of an Inbox task has not left the Inbox"
        );
        assert!(app.inbox_watch.visible.contains("child"));
    }

    #[test]
    fn nesting_under_a_task_outside_the_inbox_records_a_departure() {
        let mut parent = inbox_task("parent");
        parent.is_in_inbox = false;
        parent.is_anytime = true;
        let mut app = app_watching(vec![parent, inbox_task("child")]);
        let mut tasks = app.data.tasks.clone();
        let child = tasks.iter_mut().find(|t| t.id == "child").expect("child");
        child.parent_id = Some("parent".to_string());
        child.is_in_inbox = false;
        app.replace_tasks(tasks);

        assert_eq!(departed_ids(&app), vec!["child"]);
        assert_eq!(app.inbox_watch.departed[0].reason, "nested as a subtask");
    }

    #[test]
    fn seeding_the_baseline_reports_nothing() {
        let app = app_watching(vec![inbox_task("a"), inbox_task("b")]);
        assert!(app.inbox_watch.departed.is_empty());
        assert_eq!(app.inbox_watch.visible.len(), 2);
    }

    #[test]
    fn filing_to_a_project_records_a_departure_with_the_project_name() {
        let project = serde_json::from_value(
            serde_json::json!({"id": "p1", "name": "Home renovation", "areaId": null}),
        )
        .unwrap();
        let mut app = app();
        app.data.projects = vec![project];
        app.replace_tasks(vec![inbox_task("a")]);

        let mut filed = inbox_task("a");
        filed.is_in_inbox = false;
        filed.project_id = Some("p1".into());
        app.replace_tasks(vec![filed]);

        assert_eq!(departed_ids(&app), vec!["a"]);
        let entry = &app.inbox_watch.departed[0];
        assert_eq!(entry.title, "Task a");
        assert_eq!(entry.reason, "filed to Home renovation");
    }

    #[test]
    fn completing_a_task_records_it() {
        let mut app = app_watching(vec![inbox_task("a")]);
        let mut done = inbox_task("a");
        done.is_completed = true;
        app.replace_tasks(vec![done]);
        assert_eq!(app.inbox_watch.departed[0].reason, "completed");
    }

    #[test]
    fn deferring_records_the_date() {
        let mut app = app_watching(vec![inbox_task("a")]);
        let mut deferred = inbox_task("a");
        deferred.start_date = Some("2099-08-05".into());
        app.replace_tasks(vec![deferred]);
        assert_eq!(app.inbox_watch.departed[0].reason, "deferred to 2099");
    }

    #[test]
    fn a_purged_task_is_not_reported_as_departed() {
        // Gone from both the live and the trashed lists: nothing to show.
        let mut app = app_watching(vec![inbox_task("a"), inbox_task("b")]);
        app.replace_tasks(vec![inbox_task("b")]);
        assert!(app.inbox_watch.departed.is_empty());
    }

    fn trashed(mut task: Task) -> Task {
        task.is_trashed = true;
        task
    }

    #[test]
    fn moving_to_trash_records_a_deleted_departure() {
        let mut app = app_watching(vec![inbox_task("a")]);
        app.replace_tasks(vec![trashed(inbox_task("a"))]);
        let entry = &app.inbox_watch.departed[0];
        assert_eq!(entry.reason, "moved to Trash");
        assert_eq!(entry.group, DepartureGroup::Deleted);
    }

    #[test]
    fn a_moved_entry_moves_to_deleted_when_trashed() {
        let mut app = app_watching(vec![inbox_task("a")]);
        let mut filed = inbox_task("a");
        filed.is_in_inbox = false;
        filed.is_in_today = true;
        app.replace_tasks(vec![filed.clone()]);
        assert_eq!(app.inbox_watch.departed[0].group, DepartureGroup::Moved);

        app.replace_tasks(vec![trashed(filed)]);
        assert_eq!(app.inbox_watch.departed[0].group, DepartureGroup::Deleted);
        assert_eq!(app.inbox_watch.departed[0].reason, "moved to Trash");
    }

    #[test]
    fn purging_or_restoring_drops_a_deleted_entry() {
        let mut app = app_watching(vec![inbox_task("a"), inbox_task("b")]);
        app.replace_tasks(vec![trashed(inbox_task("a")), trashed(inbox_task("b"))]);
        assert_eq!(departed_ids(&app).len(), 2);

        // `a` restored into the Inbox, `b` purged.
        app.replace_tasks(vec![inbox_task("a")]);
        assert!(app.inbox_watch.departed.is_empty());
        assert!(app.inbox_watch.visible.contains("a"));
    }

    #[test]
    fn completing_keeps_the_entry_in_the_completed_group() {
        let mut app = app_watching(vec![inbox_task("a")]);
        let mut done = inbox_task("a");
        done.is_completed = true;
        app.replace_tasks(vec![done]);
        assert_eq!(app.inbox_watch.departed[0].group, DepartureGroup::Completed);
    }

    #[test]
    fn returning_to_the_inbox_drops_the_entry() {
        let mut app = app_watching(vec![inbox_task("a")]);
        let mut filed = inbox_task("a");
        filed.is_in_inbox = false;
        filed.is_in_today = true;
        app.replace_tasks(vec![filed]);
        assert_eq!(departed_ids(&app), vec!["a"]);

        app.replace_tasks(vec![inbox_task("a")]);
        assert!(app.inbox_watch.departed.is_empty());
        assert!(app.inbox_watch.visible.contains("a"));
    }

    #[test]
    fn a_second_change_refreshes_the_reason() {
        let mut app = app_watching(vec![inbox_task("a")]);
        let mut filed = inbox_task("a");
        filed.is_in_inbox = false;
        filed.is_in_today = true;
        app.replace_tasks(vec![filed.clone()]);
        assert_eq!(app.inbox_watch.departed[0].reason, "moved to Today");

        filed.is_in_today = false;
        filed.is_in_someday_maybe = true;
        app.replace_tasks(vec![filed]);
        assert_eq!(departed_ids(&app), vec!["a"]);
        assert_eq!(app.inbox_watch.departed[0].reason, "moved to Someday/Maybe");
    }

    #[test]
    fn a_task_never_seen_in_the_inbox_is_never_reported() {
        let mut app = app_watching(vec![inbox_task("a")]);
        let mut elsewhere = inbox_task("z");
        elsewhere.is_in_inbox = false;
        elsewhere.is_in_someday_maybe = true;
        app.replace_tasks(vec![inbox_task("a"), elsewhere]);
        assert!(app.inbox_watch.departed.is_empty());
    }

    #[test]
    fn newer_departures_sit_above_older_ones() {
        let mut app = app_watching(vec![inbox_task("a"), inbox_task("b")]);
        let mut first = inbox_task("a");
        first.is_completed = true;
        app.replace_tasks(vec![first.clone(), inbox_task("b")]);

        let mut second = inbox_task("b");
        second.is_completed = true;
        app.replace_tasks(vec![first, second]);

        assert_eq!(departed_ids(&app), vec!["b", "a"]);
    }

    #[test]
    fn clear_forgets_departures_but_keeps_tracking() {
        let mut app = app_watching(vec![inbox_task("a"), inbox_task("b")]);
        let mut done = inbox_task("a");
        done.is_completed = true;
        app.replace_tasks(vec![done.clone(), inbox_task("b")]);
        app.inbox_watch.clear();
        assert!(app.inbox_watch.departed.is_empty());

        let mut also_done = inbox_task("b");
        also_done.is_completed = true;
        app.replace_tasks(vec![done, also_done]);
        assert_eq!(departed_ids(&app), vec!["b"]);
    }

    #[test]
    fn multiple_reasons_are_joined() {
        let mut app = app_watching(vec![inbox_task("a")]);
        let mut filed = inbox_task("a");
        filed.is_in_inbox = false;
        filed.start_date = Some("2099-08-05".into());
        filed.project_id = Some("missing".into());
        app.replace_tasks(vec![filed]);
        assert_eq!(
            app.inbox_watch.departed[0].reason,
            "deferred to 2099 · filed to a project"
        );
    }

    #[test]
    fn reason_for_finds_and_misses_correctly() {
        let mut app = app_watching(vec![inbox_task("a")]);
        let mut done = inbox_task("a");
        done.is_completed = true;
        app.replace_tasks(vec![done]);
        assert_eq!(app.inbox_watch.reason_for("a"), Some("completed"));
        assert_eq!(app.inbox_watch.reason_for("b"), None);
    }
}
