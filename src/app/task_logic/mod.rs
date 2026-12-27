//! Task logic: filtering, grouping, `LexoRank` ordering
//!
//! Glue module for the per-concern submodules (filters, rows,
//! `grouped_views`, `date_views`, forecast, collections, ordering). Keeps the
//! `get_grouped_tasks` dispatcher, the tag/sidebar/context queries and
//! count badges, `update_tag_filter`, and the shared `test_support`
//! fixtures.

mod collections;
mod date_views;
mod filters;
mod forecast;
mod grouped_views;
mod ordering;
pub(crate) mod plan_view;
mod rows;
mod status_grouping;
mod subtask_membership;
mod trash_view;

pub(in crate::app) use date_views::is_cascaded_into_logged_parent;
pub(crate) use ordering::{has_rank, indices_beyond};
pub(crate) use trash_view::TrashRowMeta;

use super::{App, DisplayItem, SidebarItem, TrashBand};
use crate::core::subtasks::is_subtask;
use crate::models::Task;

impl App {
    /// Get all descendant tag IDs for a given tag (recursive)
    pub(crate) fn get_descendant_tag_ids(&self, tag_id: &str) -> Vec<String> {
        let mut descendants = Vec::new();
        for tag in &self.data.tags {
            if tag.parent_id.as_deref() == Some(tag_id) {
                descendants.push(tag.id.clone());
                descendants.extend(self.get_descendant_tag_ids(&tag.id));
            }
        }
        descendants
    }

    /// Get the depth of a tag in the hierarchy (0 = root)
    pub(crate) fn get_tag_depth(&self, tag_id: &str) -> usize {
        if let Some(tag) = self.data.tags.iter().find(|t| t.id == tag_id) {
            if let Some(ref parent_id) = tag.parent_id {
                1 + self.get_tag_depth(parent_id)
            } else {
                0
            }
        } else {
            0
        }
    }

    pub(crate) fn get_current_sidebar_item(&self) -> Option<&SidebarItem> {
        self.sidebar.items.get(self.sidebar.index)
    }

    /// The sidebar row as a *creation target* — where "add a task here" files
    /// the new task. Review mode lists its projects as `ReviewProject` rows,
    /// which no downstream consumer (form label, `status_for_create_location`,
    /// `task_from_form`) understands; normalising to `Project` here keeps that
    /// knowledge in one place instead of adding a `ReviewProject` arm to every
    /// match.
    pub(crate) fn get_current_create_location(&self) -> Option<SidebarItem> {
        match self.get_current_sidebar_item() {
            Some(SidebarItem::ReviewProject(id)) => Some(SidebarItem::Project(id.clone())),
            Some(SidebarItem::Plan(_)) => self.plan_create_location(),
            other => other.cloned(),
        }
    }

    /// Get the display name for the currently selected sidebar item (for
    /// the Tasks pane title). GTD-box variants use the canonical
    /// "{glyph} {label}" form from `super::glyphs`. Area/Project/Tag rows
    /// return an empty string because those contexts are shown inline in
    /// the task list body rather than in the pane title.
    pub(crate) fn get_current_context_name(&self) -> String {
        let Some(item) = self.sidebar.items.get(self.sidebar.index) else {
            return String::new();
        };
        if let Some(label) = item
            .gtd_box()
            .map(super::display::glyphs::gtd_box_label_with_glyph)
        {
            return label;
        }
        match item {
            SidebarItem::LogbookFilter(_, label, _) => format!("Logbook — {label}"),
            SidebarItem::TrashBand(TrashBand::All) | SidebarItem::TrashBack => "Trash".to_string(),
            SidebarItem::TrashBand(band) => format!("Trash — {}", band.label()),
            SidebarItem::TrashBatch(_, label, _) => format!("Trash — {label}"),
            SidebarItem::Plan(_) => self.plan_slot_label().unwrap_or_default(),
            // Collections have no inline context rows — name the pane after
            // the selected collection.
            SidebarItem::Collection(id) => self
                .collection_name(id)
                .map(ToString::to_string)
                .unwrap_or_default(),
            // Area / Project / ReviewProject / Tag / Divider / etc. — title
            // stays empty; the task list body shows the context.
            _ => String::new(),
        }
    }

    /// Calculate completion percentage for a project based on its tasks
    pub(crate) fn get_project_completion(&self, project_id: &str) -> f32 {
        let project_tasks: Vec<&Task> = self
            .data
            .tasks
            .iter()
            .filter(|t| t.project_id.as_ref() == Some(&project_id.to_string()))
            .collect();

        if project_tasks.is_empty() {
            return 0.0;
        }

        let completed = project_tasks.iter().filter(|t| t.is_completed).count();
        completed as f32 / project_tasks.len() as f32
    }

    /// Count of outstanding (non-completed, non-logged, non-header) tasks
    /// whose flags match the given GTD sidebar predicate, plus how many of
    /// those are overdue. Used to render count badges in the Lists sidebar.
    /// A subtask counts only with its own placement (`cli-subtasks` *Subtask
    /// GTD Counts*) — once, in the list its own flag selects; an inheriting
    /// subtask never counts (its progress is the parent's `n/m`), and a
    /// greyed context parent is never a row of its own.
    pub(crate) fn gtd_box_counts(&self, matches: impl Fn(&Task) -> bool) -> (usize, usize) {
        self.count_outstanding(matches, true, true)
    }

    /// `gtd_box_counts` for Today: the Today view's matcher (status, defer
    /// arrival, due soon), open rows only — a completed row awaiting the
    /// sweep is listed but not counted (web count rule).
    pub(crate) fn today_counts(&self) -> (usize, usize) {
        let today = chrono::Local::now().date_naive();
        self.gtd_box_counts(|t| crate::core::gtd::matches_today_list(t, today))
    }

    /// `gtd_box_counts` for the Inbox, which area focus never narrows. Same
    /// matcher as the Inbox view; open rows only (`cli-inbox-departures`).
    pub(crate) fn inbox_counts(&self) -> (usize, usize) {
        self.count_outstanding(
            |t| {
                crate::core::inbox_watch::matches_inbox_list(t)
                    && !t.is_in_someday_maybe
                    && !t.is_in_today
            },
            true,
            false,
        )
    }

    /// Count of outstanding top-level tasks for a specific project + how many
    /// are overdue.
    pub(crate) fn project_counts(&self, project_id: &str) -> (usize, usize) {
        self.count_outstanding(
            |t| t.project_id.as_deref() == Some(project_id),
            false,
            false,
        )
    }

    fn count_outstanding(
        &self,
        matches: impl Fn(&Task) -> bool,
        placed_subtasks: bool,
        focus_scoped: bool,
    ) -> (usize, usize) {
        let mut total = 0usize;
        let mut overdue = 0usize;
        let focus = if focus_scoped {
            self.focus_area()
        } else {
            None
        };
        for t in &self.data.tasks {
            if focus.is_some_and(|area| !self.task_in_focus_area(t, area)) {
                continue;
            }
            // A recurring template (and its checklist rows) is the series'
            // hidden source row; only its instances are listed (IR-16).
            if t.is_completed
                || t.is_logged
                || t.is_template
                || t.is_header()
                || self.in_logged_project(t)
            {
                continue;
            }
            if is_subtask(t)
                && !(placed_subtasks
                    && self.subtask_admissible(t, subtask_membership::Membership::GtdList))
            {
                continue;
            }
            if !matches(t) {
                continue;
            }
            total += 1;
            if t.is_overdue {
                overdue += 1;
            }
        }
        (total, overdue)
    }

    /// Sidebar badge counts for a tag: outstanding tasks carrying the tag
    /// itself, plus (when the tag has descendant tags) the rollup total —
    /// the outstanding tasks the tag view will actually list. Unlike
    /// `gtd_box_counts`, tagged subtasks count: the tag view surfaces them
    /// (under a faded context parent), so the badge must match. The rollup
    /// also counts untagged subtasks a directly-matched parent brings into
    /// the view, and counts a task once however many matching tags it
    /// carries (e.g. tagged with both parent and child).
    ///
    /// Like the GTD counts, the badges follow the focus area (IR-25): under
    /// focus only tasks in the area, its projects and their subtasks count.
    pub(crate) fn tag_task_counts(&self, tag_id: &str) -> (usize, Option<usize>) {
        let focus = self.focus_area();
        let outstanding = |t: &Task| {
            !t.is_completed
                && !t.is_logged
                && !t.is_template
                && !t.is_header()
                && focus.is_none_or(|area| self.task_in_focus_area(t, area))
        };
        let count_for = |ids: &[String]| {
            let matched: Vec<&Task> = self
                .data
                .tasks
                .iter()
                .filter(|t| outstanding(t) && t.tags.iter().any(|tag| ids.contains(&tag.id)))
                .collect();
            let matched_parent_ids: std::collections::HashSet<&str> =
                matched.iter().map(|t| t.id.as_str()).collect();
            let brought = self
                .data
                .tasks
                .iter()
                .filter(|t| {
                    outstanding(t)
                        && t.tags.iter().all(|tag| !ids.contains(&tag.id))
                        && t.parent_id
                            .as_deref()
                            .is_some_and(|p| matched_parent_ids.contains(p))
                })
                .count();
            matched.len() + brought
        };
        // Own-tag badge stays direct membership only (no brought-along
        // children) — "tasks carrying this tag", matching what it read
        // before descendant rollup existed.
        let mut ids = vec![tag_id.to_string()];
        let self_count = self
            .data
            .tasks
            .iter()
            .filter(|t| outstanding(t) && t.tags.iter().any(|tag| ids.contains(&tag.id)))
            .count();
        let descendants = self.get_descendant_tag_ids(tag_id);
        if descendants.is_empty() {
            return (self_count, None);
        }
        ids.extend(descendants);
        (self_count, Some(count_for(&ids)))
    }

    /// The rows of the centre pane, narrowed to the focus area when the
    /// current view is a scoped one (`cli-area-focus`).
    pub(crate) fn get_grouped_tasks(&self) -> Vec<DisplayItem> {
        self.apply_focus_scope(self.grouped_tasks_unscoped())
    }

    fn grouped_tasks_unscoped(&self) -> Vec<DisplayItem> {
        let Some(current_item) = self.get_current_sidebar_item() else {
            return vec![];
        };

        match current_item {
            SidebarItem::Divider | SidebarItem::ReviewHeader(_) | SidebarItem::Spacer => vec![],
            SidebarItem::Scheduled => self.grouped_tasks_for_scheduled(),
            SidebarItem::Inbox => self.grouped_tasks_for_inbox(),
            SidebarItem::Today
            | SidebarItem::Anytime
            | SidebarItem::SomedayMaybe
            | SidebarItem::WaitingFor
            | SidebarItem::Delegated => self.grouped_tasks_for_gtd_view(current_item),
            SidebarItem::Plan(plan_id) => self.grouped_tasks_for_plan(plan_id),
            SidebarItem::Area(area_id) => {
                self.maybe_group_by_status(self.grouped_tasks_for_area(area_id))
            }
            SidebarItem::Project(project_id) => self.grouped_tasks_for_project(project_id),
            SidebarItem::Tag(tag_id) => {
                self.maybe_group_by_status(self.grouped_tasks_for_tag(tag_id))
            }
            SidebarItem::Collection(collection_id) => {
                self.maybe_group_by_status(self.grouped_tasks_for_collection(collection_id))
            }
            SidebarItem::ReviewProject(project_id) => {
                self.maybe_group_by_status(self.tasks_for_review_project(project_id))
            }
            SidebarItem::ForecastPast
            | SidebarItem::ForecastInterval(_, _)
            | SidebarItem::ForecastExtend
            | SidebarItem::ForecastFuture
            | SidebarItem::ForecastCalendar => self.get_forecast_tasks(),
            SidebarItem::LogbookFilter(filter, _label, _count) => {
                self.grouped_tasks_for_logbook(filter)
            }
            SidebarItem::TrashBand(band) => {
                self.grouped_tasks_for_trash(trash_view::TrashScope::Band(*band))
            }
            SidebarItem::TrashBack => {
                self.grouped_tasks_for_trash(trash_view::TrashScope::Band(TrashBand::All))
            }
            SidebarItem::TrashBatch(batch_id, _, _) => {
                self.grouped_tasks_for_trash(trash_view::TrashScope::Batch(batch_id))
            }
        }
    }

    /// Update filtered tags based on input
    pub(crate) fn update_tag_filter(&mut self) {
        if let Some(ref mut form) = self.modals.task_form {
            let query = form.tag_input.to_lowercase();
            if query.is_empty() {
                form.filtered_tags.clone_from(&self.data.tags);
            } else {
                form.filtered_tags = self
                    .data
                    .tags
                    .iter()
                    .filter(|t| t.name.to_lowercase().contains(&query))
                    .cloned()
                    .collect();
            }
            form.tag_select_index = 0;
        }
    }
}

/// Shared fixtures for the per-submodule test mods — mirrors "tests live
/// next to the code under test" without duplicating helpers per file.
#[cfg(test)]
pub(super) mod test_support {
    use crate::app::{App, DisplayItem, SidebarItem};

    pub(super) fn test_task(id: &str, extra: serde_json::Value) -> crate::models::Task {
        let mut v = serde_json::json!({"id": id, "title": id});
        if let Some(obj) = extra.as_object() {
            for (k, val) in obj {
                v[k] = val.clone();
            }
        }
        serde_json::from_value(v).unwrap()
    }

    pub(super) fn app_with_tasks(tasks: Vec<crate::models::Task>) -> App {
        App::new(vec![], vec![], tasks, vec![], None)
    }

    pub(super) fn test_area(id: &str, name: &str) -> crate::models::Area {
        serde_json::from_value(serde_json::json!({"id": id, "name": name})).unwrap()
    }

    pub(super) fn test_project(
        id: &str,
        name: &str,
        area_id: Option<&str>,
    ) -> crate::models::Project {
        serde_json::from_value(serde_json::json!({"id": id, "name": name, "areaId": area_id}))
            .unwrap()
    }

    pub(super) fn displayed_task_ids(items: &[DisplayItem]) -> Vec<String> {
        items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Task(task) => Some(task.id.clone()),
                _ => None,
            })
            .collect()
    }

    pub(super) fn displayed_context_flags(items: &[DisplayItem]) -> Vec<(String, bool)> {
        items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Task(t) => Some((t.id.clone(), t.is_context_parent)),
                _ => None,
            })
            .collect()
    }

    pub(super) fn app_in_tag_view(tasks: Vec<crate::models::Task>) -> App {
        let mut app = app_with_tasks(tasks);
        app.sidebar.items = vec![SidebarItem::Tag("tg".to_string())];
        app.sidebar.index = 0;
        app
    }

    pub(super) fn tg() -> serde_json::Value {
        serde_json::json!([{"id": "tg", "name": "errand"}])
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use crate::app::drag::{move_area_sidebar_block, move_project_sidebar_item};

    // ── base36 encoding/decoding ────────────────────────────────────────
    // ── create location ─────────────────────────────────────────────────

    #[test]
    fn review_mode_creates_into_the_project_under_review() {
        let mut app = app_with_tasks(vec![]);
        app.sidebar.items = vec![SidebarItem::ReviewProject("proj-1".to_string())];
        app.sidebar.index = 0;
        assert_eq!(
            app.get_current_create_location(),
            Some(SidebarItem::Project("proj-1".to_string()))
        );
        assert_eq!(
            crate::app::status_for_create_location(app.get_current_create_location().as_ref()),
            crate::core::gtd::GtdStatus::Anytime
        );
    }

    #[test]
    fn other_sidebar_rows_are_their_own_create_location() {
        let mut app = app_with_tasks(vec![]);
        app.sidebar.items = vec![SidebarItem::Inbox, SidebarItem::Project("p".to_string())];
        app.sidebar.index = 1;
        assert_eq!(
            app.get_current_create_location(),
            Some(SidebarItem::Project("p".to_string()))
        );
        app.sidebar.index = 0;
        assert_eq!(app.get_current_create_location(), Some(SidebarItem::Inbox));
    }

    // ── gtd_box_counts / project_counts ──────────────────────────────────

    #[test]
    fn gtd_box_counts_filters_by_predicate() {
        let app = app_with_tasks(vec![
            test_task("a", serde_json::json!({"isInToday": true})),
            test_task("b", serde_json::json!({"isInToday": true})),
            test_task("c", serde_json::json!({"isAnytime": true})),
        ]);
        let (total, overdue) = app.gtd_box_counts(|t| t.is_in_today);
        assert_eq!(total, 2);
        assert_eq!(overdue, 0);
    }

    #[test]
    fn counts_never_include_a_recurring_template() {
        // IR-16: the template is the series' hidden source row (it keeps
        // ordinary list flags and tags); only its instances are listed, so
        // only they may count.
        let tagged = serde_json::json!([{"id": "tg", "name": "tg"}]);
        let app = app_with_tasks(vec![
            test_task(
                "template",
                serde_json::json!({"isInToday": true, "isTemplate": true, "isRecurring": true, "tags": tagged}),
            ),
            test_task(
                "step",
                serde_json::json!({"isInToday": true, "isTemplate": true, "parentId": "template", "tags": tagged}),
            ),
            test_task(
                "instance",
                serde_json::json!({"isInToday": true, "templateId": "template", "tags": tagged}),
            ),
        ]);
        assert_eq!(app.gtd_box_counts(|t| t.is_in_today).0, 1);
        assert_eq!(app.today_counts().0, 1);
        assert_eq!(app.tag_task_counts("tg"), (1, None));
    }

    #[test]
    fn gtd_box_counts_excludes_completed_logged_and_headers() {
        let app = app_with_tasks(vec![
            test_task("a", serde_json::json!({"isInInbox": true})),
            test_task(
                "done",
                serde_json::json!({"isInInbox": true, "isCompleted": true}),
            ),
            test_task(
                "logged",
                serde_json::json!({"isInInbox": true, "isLogged": true}),
            ),
            test_task(
                "hdr",
                serde_json::json!({"isInInbox": true, "type": "header"}),
            ),
        ]);
        let (total, _) = app.gtd_box_counts(|t| t.is_in_inbox);
        assert_eq!(
            total, 1,
            "only the single uncompleted non-header task should count"
        );
    }

    #[test]
    fn a_placed_subtask_counts_in_its_own_list_only() {
        // Spec *Subtask counted in its own list*.
        let app = app_with_tasks(vec![
            test_task(
                "parent",
                serde_json::json!({"isAnytime": true, "projectId": "p1"}),
            ),
            test_task(
                "today-kid",
                serde_json::json!({"parentId": "parent", "isInToday": true, "projectId": "p1"}),
            ),
            test_task(
                "plain-kid",
                serde_json::json!({"parentId": "parent", "projectId": "p1"}),
            ),
        ]);
        assert_eq!(app.gtd_box_counts(|t| t.is_in_today), (1, 0));
        assert_eq!(app.gtd_box_counts(|t| t.is_anytime), (1, 0), "parent only");
        assert_eq!(app.project_counts("p1"), (1, 0), "project counts roots");
    }

    #[test]
    fn a_subtask_of_a_logged_parent_is_not_counted() {
        let app = app_with_tasks(vec![
            test_task(
                "parent",
                serde_json::json!({"isLogged": true, "isCompleted": true}),
            ),
            test_task(
                "kid",
                serde_json::json!({"parentId": "parent", "isInToday": true}),
            ),
        ]);
        assert_eq!(app.gtd_box_counts(|t| t.is_in_today), (0, 0));
    }

    #[test]
    fn gtd_box_counts_reports_overdue_subset() {
        let app = app_with_tasks(vec![
            test_task(
                "a",
                serde_json::json!({"isInToday": true, "isOverdue": true}),
            ),
            test_task(
                "b",
                serde_json::json!({"isInToday": true, "isOverdue": false}),
            ),
            test_task(
                "c",
                serde_json::json!({"isInToday": true, "isOverdue": true}),
            ),
        ]);
        let (total, overdue) = app.gtd_box_counts(|t| t.is_in_today);
        assert_eq!(total, 3);
        assert_eq!(overdue, 2);
    }

    #[test]
    fn gtd_box_counts_overdue_excludes_completed() {
        // Overdue + completed should NOT contribute to either total or overdue.
        let app = app_with_tasks(vec![
            test_task(
                "a",
                serde_json::json!({"isInToday": true, "isOverdue": true, "isCompleted": true}),
            ),
            test_task(
                "b",
                serde_json::json!({"isInToday": true, "isOverdue": true}),
            ),
        ]);
        let (total, overdue) = app.gtd_box_counts(|t| t.is_in_today);
        assert_eq!(total, 1);
        assert_eq!(overdue, 1);
    }

    #[test]
    fn project_counts_restricts_to_project_id() {
        let app = app_with_tasks(vec![
            test_task("a", serde_json::json!({"projectId": "p1"})),
            test_task(
                "b",
                serde_json::json!({"projectId": "p1", "isOverdue": true}),
            ),
            test_task("c", serde_json::json!({"projectId": "p2"})),
            test_task("orphan", serde_json::json!({})),
        ]);
        let (total, overdue) = app.project_counts("p1");
        assert_eq!(total, 2);
        assert_eq!(overdue, 1);
    }

    #[test]
    fn tag_task_counts_counts_outstanding_tagged_tasks_only() {
        let app = app_with_tasks(vec![
            test_task("a", serde_json::json!({"tags": tg()})),
            test_task("b", serde_json::json!({"tags": tg()})),
            test_task(
                "done",
                serde_json::json!({"tags": tg(), "isCompleted": true}),
            ),
            test_task("untagged", serde_json::json!({})),
        ]);
        assert_eq!(app.tag_task_counts("tg"), (2, None));
        assert_eq!(
            app.tag_task_counts("other"),
            (0, None),
            "unknown tag counts zero"
        );
    }

    #[test]
    fn tag_task_counts_includes_tagged_subtasks() {
        // The tag view lists matched subtasks (under a faded context parent),
        // so they count — unlike the subtask-excluding GTD badges.
        let app = app_with_tasks(vec![
            test_task("root", serde_json::json!({"tags": tg()})),
            test_task(
                "sub",
                serde_json::json!({"tags": tg(), "parentId": "other-parent"}),
            ),
        ]);
        assert_eq!(app.tag_task_counts("tg"), (2, None));
    }

    #[test]
    fn tag_task_counts_reports_self_and_descendant_rollup() {
        let tags: Vec<crate::models::Tag> = serde_json::from_value(serde_json::json!([
            {"id": "parent", "name": "p"},
            {"id": "child", "name": "c", "parentId": "parent"},
            {"id": "grandchild", "name": "g", "parentId": "child"},
        ]))
        .unwrap();
        let tasks = vec![
            test_task(
                "a",
                serde_json::json!({"tags": [{"id": "parent", "name": "p"}]}),
            ),
            test_task(
                "b",
                serde_json::json!({"tags": [{"id": "child", "name": "c"}]}),
            ),
            test_task(
                "c",
                serde_json::json!({"tags": [{"id": "grandchild", "name": "g"}]}),
            ),
        ];
        let app = App::new(vec![], vec![], tasks, tags, None);
        assert_eq!(
            app.tag_task_counts("parent"),
            (1, Some(3)),
            "self count vs full rollup"
        );
        assert_eq!(app.tag_task_counts("child"), (1, Some(2)));
        assert_eq!(
            app.tag_task_counts("grandchild"),
            (1, None),
            "leaf tag has no rollup badge"
        );
    }

    #[test]
    fn tag_rollup_counts_children_brought_by_matched_parent() {
        // A directly-matched parent brings all its subtasks into the tag
        // view, so untagged subtasks count toward the rollup; a subtask
        // tagged with a descendant tag must not double-count.
        let tags: Vec<crate::models::Tag> = serde_json::from_value(serde_json::json!([
            {"id": "home", "name": "Home"},
            {"id": "car", "name": "Car", "parentId": "home"},
        ]))
        .unwrap();
        let tasks = vec![
            test_task(
                "par",
                serde_json::json!({"tags": [{"id": "home", "name": "Home"}]}),
            ),
            test_task("sub-untagged", serde_json::json!({"parentId": "par"})),
            test_task(
                "sub-tagged",
                serde_json::json!({"parentId": "par", "tags": [{"id": "car", "name": "Car"}]}),
            ),
            test_task(
                "sub-done",
                serde_json::json!({"parentId": "par", "isCompleted": true}),
            ),
            test_task("stranger-sub", serde_json::json!({"parentId": "elsewhere"})),
        ];
        let app = App::new(vec![], vec![], tasks, tags, None);
        assert_eq!(
            app.tag_task_counts("home"),
            (1, Some(3)),
            "par + both outstanding subtasks; completed and unrelated subtasks excluded"
        );
    }

    #[test]
    fn tag_rollup_counts_parent_and_child_tagged_task_once() {
        let tags: Vec<crate::models::Tag> = serde_json::from_value(serde_json::json!([
            {"id": "home", "name": "Home"},
            {"id": "chores", "name": "Chores", "parentId": "home"},
        ]))
        .unwrap();
        let tasks = vec![test_task(
            "both",
            serde_json::json!({"tags": [
                {"id": "home", "name": "Home"},
                {"id": "chores", "name": "Chores"},
            ]}),
        )];
        let app = App::new(vec![], vec![], tasks, tags, None);
        assert_eq!(app.tag_task_counts("home"), (1, Some(1)));
    }

    #[test]
    fn sidebar_project_drag_updates_optimistic_area_name() {
        let old_area = test_area("old", "Old");
        let new_area = test_area("new", "New");
        let project: crate::models::Project = serde_json::from_value(serde_json::json!({
            "id": "p1",
            "name": "Project",
            "areaId": "old",
            "areaName": "Old"
        }))
        .unwrap();
        let mut app = super::super::App::new(
            vec![old_area, new_area],
            vec![project],
            vec![],
            vec![],
            None,
        );
        app.sidebar.items = vec![
            SidebarItem::Area("old".into()),
            SidebarItem::Area("new".into()),
            SidebarItem::Project("p1".into()),
        ];
        app.sidebar.index = 2;
        app.reorder.drag = Some(super::super::DragState {
            snapshot: vec![],
            sidebar_snapshot: app.sidebar.items.clone(),
            original_index: 0,
            current_index: 2,
            is_sidebar: true,
            original_sidebar_index: 0,
            dragged_task_id: String::new(),
            pending_parent: None,
            group_drop: None,
            before_group_drop: None,
        });

        app.commit_sidebar_drag();

        let project = app.data.projects.iter().find(|p| p.id == "p1").unwrap();
        assert_eq!(project.area_id.as_deref(), Some("new"));
        assert_eq!(project.area_name.as_deref(), Some("New"));
    }

    #[test]
    fn project_sidebar_move_down_past_area_header_enters_area() {
        let items = vec![
            SidebarItem::Area("a1".into()),
            SidebarItem::Project("p1".into()),
            SidebarItem::Area("a2".into()),
            SidebarItem::Project("p2".into()),
        ];

        let (moved, index) = move_project_sidebar_item(&items, 1, 1).unwrap();

        assert_eq!(
            moved,
            vec![
                SidebarItem::Area("a1".into()),
                SidebarItem::Area("a2".into()),
                SidebarItem::Project("p1".into()),
                SidebarItem::Project("p2".into()),
            ]
        );
        assert_eq!(index, 2);
    }

    #[test]
    fn area_sidebar_move_down_moves_area_with_project_block() {
        let items = vec![
            SidebarItem::Area("a1".into()),
            SidebarItem::Project("p1".into()),
            SidebarItem::Area("a2".into()),
            SidebarItem::Project("p2".into()),
            SidebarItem::Project("p3".into()),
        ];

        let (moved, index) = move_area_sidebar_block(&items, 0, 1).unwrap();

        assert_eq!(
            moved,
            vec![
                SidebarItem::Area("a2".into()),
                SidebarItem::Project("p2".into()),
                SidebarItem::Project("p3".into()),
                SidebarItem::Area("a1".into()),
                SidebarItem::Project("p1".into()),
            ]
        );
        assert_eq!(index, 3);
    }

    #[test]
    fn empty_tasks_return_zero_counts() {
        let app = app_with_tasks(vec![]);
        assert_eq!(app.gtd_box_counts(|_| true), (0, 0));
        assert_eq!(app.project_counts("p1"), (0, 0));
    }
}
