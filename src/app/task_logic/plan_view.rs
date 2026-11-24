//! The plan view (`cli-plans` D4): the active plan's layout from
//! `core::plans::layout` (web `layoutPlanView`) rendered as display rows —
//! arealess members → project groups → one section per area → Due. A member
//! subtask whose parent is not listed hangs under a faded context parent,
//! exactly as in the GTD lists.

use std::collections::HashSet;

use super::super::{App, DisplayItem};
use crate::core::plans::{self, PlanLayout, PlanSection};
use crate::core::rank::compare_by_rank;
use crate::models::{Plan, Task};

/// Header of the plan view's Due group (web "due" partition).
pub(crate) const DUE_HEADER: &str = "Due";

/// Which part of the plan view a display row sits in — decides what a
/// capture there is filed as (D9) and what a drop there assigns (D5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PlanSectionAt {
    /// The arealess member list at the top: rank only / Inbox.
    Arealess,
    /// An area's own member list.
    Area(String),
    /// A project group (member or member-task).
    Project(String),
    /// The Due group: rank only / Inbox.
    Due,
}

/// A plan's `"{glyph} {name}"` label (sidebar row, pane title, picker).
pub(crate) fn plan_label(plan: &Plan) -> String {
    format!("{} {}", plans::glyph_for(plan.glyph.as_deref()), plan.name)
}

impl App {
    /// The plan occupying the Today slot — only while the server has plans.
    pub(crate) fn slot_plan(&self) -> Option<&Plan> {
        if !self.data.plans_enabled {
            return None;
        }
        plans::active_plan(&self.data.plans)
    }

    /// The plan shown by the current sidebar row, if it is a plan view.
    pub(crate) fn current_plan(&self) -> Option<&Plan> {
        match self.get_current_sidebar_item() {
            Some(super::super::SidebarItem::Plan(id)) => {
                self.data.plans.iter().find(|p| p.id == *id)
            }
            _ => None,
        }
    }

    /// `"{glyph} {name}"` for the plan in the current row.
    pub(crate) fn plan_slot_label(&self) -> Option<String> {
        self.current_plan().map(plan_label)
    }

    /// The plan-view section holding display row `idx` (scan up to the
    /// nearest header).
    pub(crate) fn plan_section_at(&self, items: &[DisplayItem], idx: usize) -> PlanSectionAt {
        for item in items[..idx.min(items.len())].iter().rev() {
            match item {
                DisplayItem::DateHeader(_) => return PlanSectionAt::Due,
                DisplayItem::ProjectHeader(name) => {
                    return self
                        .data
                        .projects
                        .iter()
                        .find(|p| p.name == *name)
                        .map_or(PlanSectionAt::Arealess, |p| {
                            PlanSectionAt::Project(p.id.clone())
                        });
                }
                DisplayItem::AreaHeader(name) => {
                    return self
                        .data
                        .areas
                        .iter()
                        .find(|a| a.name.to_uppercase() == *name)
                        .map_or(PlanSectionAt::Arealess, |a| {
                            PlanSectionAt::Area(a.id.clone())
                        });
                }
                _ => {}
            }
        }
        PlanSectionAt::Arealess
    }

    /// Where a task created in the plan view is filed (D9): inside a project
    /// group → that project, inside an area's list → that area, otherwise the
    /// plan itself (Inbox, no container).
    pub(crate) fn plan_create_location(&self) -> Option<super::super::SidebarItem> {
        use super::super::SidebarItem;
        let here = self.get_current_sidebar_item().cloned();
        let Some(idx) = self
            .task_list
            .state
            .selected()
            .filter(|_| self.selected_column == 1)
        else {
            return here;
        };
        match self.plan_section_at(&self.get_grouped_tasks(), idx + 1) {
            PlanSectionAt::Project(id) => Some(SidebarItem::Project(id)),
            PlanSectionAt::Area(id) => Some(SidebarItem::Area(id)),
            PlanSectionAt::Arealess | PlanSectionAt::Due => here,
        }
    }

    /// `plan`'s layout over the live tasks that pass the view filters.
    pub(crate) fn plan_layout(&self, plan: &Plan) -> PlanLayout {
        let tasks: Vec<&Task> = self
            .data
            .tasks
            .iter()
            .filter(|t| self.subtask_passes_filter(t) && self.matches_filter_input(t))
            .collect();
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        plans::layout(plan, &tasks, &self.data.projects, &self.data.areas, &today)
    }

    /// Outstanding + overdue rows of the plan view (the slot row's badges).
    pub(crate) fn plan_counts(&self, plan: &Plan) -> (usize, usize) {
        let layout = self.plan_layout(plan);
        let open = layout
            .row_ids()
            .into_iter()
            .filter_map(|id| self.data.tasks.iter().find(|t| t.id == id))
            .filter(|t| !t.is_completed && !t.is_header())
            .filter(|t| {
                self.focus_area()
                    .is_none_or(|area| self.task_in_focus_area(t, area))
            })
            .collect::<Vec<_>>();
        (open.len(), open.iter().filter(|t| t.is_overdue).count())
    }

    pub(super) fn grouped_tasks_for_plan(&self, plan_id: &str) -> Vec<DisplayItem> {
        let Some(plan) = self.data.plans.iter().find(|p| p.id == plan_id) else {
            return vec![];
        };
        let layout = self.plan_layout(plan);
        let listed: HashSet<&str> = layout.row_ids().into_iter().collect();
        let mut items = Vec::new();
        self.append_plan_section(&mut items, &layout.arealess, &listed);
        for (area_id, section) in &layout.areas {
            let Some(area) = self.data.areas.iter().find(|a| a.id == *area_id) else {
                continue;
            };
            if !items.is_empty() {
                items.push(DisplayItem::Spacer);
            }
            items.push(DisplayItem::AreaHeader(area.name.to_uppercase()));
            self.append_plan_section(&mut items, section, &listed);
        }
        let due = self.plan_rows(&layout.due, &listed);
        if !due.is_empty() {
            if !items.is_empty() {
                items.push(DisplayItem::Spacer);
            }
            items.push(DisplayItem::DateHeader(DUE_HEADER.to_string()));
            self.append_tasks(&mut items, &due.iter().collect::<Vec<_>>());
        }
        items
    }

    /// Members, then member-task project groups, then member project groups
    /// (a member project shows even when it has no open rows, as on the web).
    fn append_plan_section(
        &self,
        items: &mut Vec<DisplayItem>,
        section: &PlanSection,
        listed: &HashSet<&str>,
    ) {
        let members = self.plan_rows(&section.members, listed);
        self.append_tasks(items, &members.iter().collect::<Vec<_>>());
        let mut first = true;
        for group in section.task_projects.iter().chain(&section.projects) {
            let rows = self.plan_rows(&group.task_ids, listed);
            if rows.is_empty() && !group.is_member {
                continue;
            }
            let Some(project) = self.data.projects.iter().find(|p| p.id == group.project_id) else {
                continue;
            };
            if first && !members.is_empty() {
                items.push(DisplayItem::Spacer);
            }
            first = false;
            items.push(DisplayItem::ProjectHeader(project.name.clone()));
            self.append_tasks(items, &rows.iter().collect::<Vec<_>>());
            items.push(DisplayItem::Spacer);
        }
    }

    /// Display rows for layout ids in rank order: a subtask whose parent is
    /// listed is skipped (it renders beneath the parent); one whose parent
    /// is not listed hangs under a faded context parent.
    fn plan_rows(&self, ids: &[String], listed: &HashSet<&str>) -> Vec<Task> {
        let mut out: Vec<Task> = Vec::new();
        for id in ids {
            let Some(task) = self.data.tasks.iter().find(|t| t.id == *id) else {
                continue;
            };
            let Some(pid) = task.parent_id.as_deref() else {
                out.push(task.clone());
                continue;
            };
            if listed.contains(pid) {
                continue;
            }
            if let Some(parent) = out.iter_mut().find(|p| p.id == pid && p.is_context_parent) {
                parent.subtasks.push(task.id.clone());
                continue;
            }
            match self.data.tasks.iter().find(|t| t.id == pid) {
                Some(parent) => {
                    let mut clone = parent.clone();
                    clone.is_context_parent = true;
                    clone.subtasks = vec![task.id.clone()];
                    out.push(clone);
                }
                None => out.push(task.clone()),
            }
        }
        for parent in out.iter_mut().filter(|p| p.is_context_parent) {
            let mut kids: Vec<&Task> = parent
                .subtasks
                .iter()
                .filter_map(|id| self.data.tasks.iter().find(|t| t.id == *id))
                .collect();
            kids.sort_by(|a, b| compare_by_rank(*a, *b));
            parent.subtasks = kids.iter().map(|t| t.id.clone()).collect();
        }
        out.sort_by(compare_by_rank);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use crate::app::{DisplayItem, SidebarItem, SidebarView};
    use crate::models::Plan;

    fn weekend(task_ids: &[&str], project_ids: &[&str]) -> Plan {
        Plan {
            id: "wk".into(),
            name: "Weekend".into(),
            glyph: Some("coffee".into()),
            is_active: true,
            task_ids: task_ids.iter().map(|s| (*s).to_string()).collect(),
            project_ids: project_ids.iter().map(|s| (*s).to_string()).collect(),
            ..Plan::default()
        }
    }

    fn in_plan_view(mut app: crate::app::App, plan: Plan) -> crate::app::App {
        app.set_plans(vec![plan], true);
        app.sidebar.view = SidebarView::Lists;
        app.rebuild_sidebar();
        app.sidebar.index = app
            .sidebar
            .items
            .iter()
            .position(|i| matches!(i, SidebarItem::Plan(_)))
            .expect("plan row in the Today slot");
        app
    }

    #[test]
    fn the_active_plan_takes_the_today_slot_only_while_plans_are_enabled() {
        let mut app = app_with_tasks(vec![]);
        app.sidebar.view = SidebarView::Lists;
        app.set_plans(vec![weekend(&[], &[])], false);
        app.rebuild_sidebar();
        assert_eq!(app.sidebar.items[2], SidebarItem::Today, "gate closed");

        app.set_plans(vec![weekend(&[], &[])], true);
        app.rebuild_sidebar();
        assert_eq!(app.sidebar.items[2], SidebarItem::Plan("wk".into()));
        assert!(!app.sidebar.items.contains(&SidebarItem::Today));

        let mut idle = weekend(&[], &[]);
        idle.is_active = false;
        app.set_plans(vec![idle], true);
        app.rebuild_sidebar();
        assert_eq!(app.sidebar.items[2], SidebarItem::Today, "no active plan");
    }

    #[test]
    fn opening_the_gate_at_startup_puts_the_plan_in_the_slot() {
        let mut app = app_with_tasks(vec![]);
        app.sidebar.view = SidebarView::Lists;
        app.data.plans = vec![weekend(&[], &[])];
        app.rebuild_sidebar();
        assert_eq!(app.sidebar.items[2], SidebarItem::Today);
        app.set_plans_enabled(true);
        assert_eq!(app.sidebar.items[2], SidebarItem::Plan("wk".into()));
    }

    #[test]
    fn the_plan_view_lists_members_grouped_by_area_then_due() {
        let mut app = app_with_tasks(vec![
            test_task(
                "free",
                serde_json::json!({"order": "0|a", "isInInbox": true}),
            ),
            test_task("h1", serde_json::json!({"order": "0|b", "areaId": "home"})),
            test_task(
                "r1",
                serde_json::json!({"order": "0|c", "projectId": "roof"}),
            ),
            test_task(
                "late",
                serde_json::json!({"order": "0|d", "isInInbox": true, "dueDate": "2020-01-01"}),
            ),
            test_task(
                "other",
                serde_json::json!({"order": "0|e", "isInInbox": true}),
            ),
        ]);
        app.data.areas = vec![test_area("home", "Home")];
        app.data.projects = vec![test_project("roof", "Roof", Some("home"))];
        let mut plan = weekend(&["free", "h1"], &["roof"]);
        plan.options = Some(serde_json::json!({"includeDue": true}));
        let app = in_plan_view(app, plan);

        let items = app.get_grouped_tasks();
        assert_eq!(displayed_task_ids(&items), vec!["free", "h1", "r1", "late"]);
        let headers: Vec<String> = items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::AreaHeader(n)
                | DisplayItem::ProjectHeader(n)
                | DisplayItem::DateHeader(n) => Some(n.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(headers, vec!["HOME", "Roof", "Due"]);
        assert_eq!(app.get_current_context_name(), "♨ Weekend");
        assert_eq!(app.plan_counts(app.current_plan().unwrap()), (4, 0));
    }

    #[test]
    fn a_member_subtask_hangs_under_a_faded_parent() {
        let app = app_with_tasks(vec![
            test_task(
                "par",
                serde_json::json!({"order": "0|a", "isInInbox": true}),
            ),
            test_task(
                "kid",
                serde_json::json!({"order": "0|b", "parentId": "par"}),
            ),
            test_task(
                "sib",
                serde_json::json!({"order": "0|c", "parentId": "par"}),
            ),
        ]);
        let app = in_plan_view(app, weekend(&["kid"], &[]));
        assert_eq!(
            displayed_context_flags(&app.get_grouped_tasks()),
            vec![("par".to_string(), true), ("kid".to_string(), false)]
        );
    }

    #[test]
    fn a_member_subtask_of_a_listed_member_shows_once_under_it() {
        let app = app_with_tasks(vec![
            test_task(
                "par",
                serde_json::json!({"order": "0|a", "isInInbox": true}),
            ),
            test_task(
                "kid",
                serde_json::json!({"order": "0|b", "parentId": "par"}),
            ),
        ]);
        let app = in_plan_view(app, weekend(&["par", "kid"], &[]));
        assert_eq!(
            displayed_context_flags(&app.get_grouped_tasks()),
            vec![("par".to_string(), false), ("kid".to_string(), false)]
        );
    }

    #[test]
    fn sections_map_rows_to_what_a_drop_or_capture_there_files_as() {
        use super::PlanSectionAt;
        let mut app = app_with_tasks(vec![
            test_task(
                "free",
                serde_json::json!({"order": "0|a", "isInInbox": true}),
            ),
            test_task("h1", serde_json::json!({"order": "0|b", "areaId": "home"})),
            test_task(
                "r1",
                serde_json::json!({"order": "0|c", "projectId": "roof"}),
            ),
            test_task(
                "late",
                serde_json::json!({"order": "0|d", "isInInbox": true, "dueDate": "2020-01-01"}),
            ),
        ]);
        app.data.areas = vec![test_area("home", "Home")];
        app.data.projects = vec![test_project("roof", "Roof", Some("home"))];
        let mut plan = weekend(&["free", "h1"], &["roof"]);
        plan.options = Some(serde_json::json!({"includeDue": true}));
        let app = in_plan_view(app, plan);
        let items = app.get_grouped_tasks();
        let at = |id: &str| {
            let i = items
                .iter()
                .position(|d| matches!(d, DisplayItem::Task(t) if t.id == id))
                .unwrap();
            app.plan_section_at(&items, i)
        };
        assert_eq!(at("free"), PlanSectionAt::Arealess);
        assert_eq!(at("h1"), PlanSectionAt::Area("home".into()));
        assert_eq!(at("r1"), PlanSectionAt::Project("roof".into()));
        assert_eq!(at("late"), PlanSectionAt::Due);
    }

    #[test]
    fn today_goto_lands_on_the_plan_slot() {
        let mut app = in_plan_view(app_with_tasks(vec![]), weekend(&[], &[]));
        app.sidebar.index = 0;
        app.goto_gtd_view(&SidebarItem::Today);
        assert_eq!(
            app.sidebar.items[app.sidebar.index],
            SidebarItem::Plan("wk".into())
        );
    }
}
