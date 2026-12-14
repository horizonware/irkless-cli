//! Entity-grouped views: Inbox, the GTD boxes (Today / Anytime /
//! Someday-Maybe / Waiting For / Delegated, grouped by area/project),
//! single Area and Project views, the Tag view, and the review-mode
//! project list. Each collects tasks by a view predicate, runs the
//! subtask-context pass for matching subtasks whose parent is outside the
//! view, and emits rows via the shared `rows` helpers.

use super::super::{App, DisplayItem, SidebarItem, TaskFilter};
use super::subtask_membership::Membership;
use crate::app::display::glyphs::GLYPH_ARRIVED;
use crate::core::gtd;
use crate::core::inbox_watch::DepartureGroup;
use crate::models::{Area, Project, Task};

/// Completed, unlogged and still an Inbox row: it stays in the Inbox (shown
/// completed, filter permitting) until the sweep logs it.
fn awaiting_sweep(task: &Task) -> bool {
    task.is_completed && !task.is_logged && crate::core::inbox_watch::matches_inbox_list(task)
}

impl App {
    pub(super) fn grouped_tasks_for_inbox(&self) -> Vec<DisplayItem> {
        // The web matcher, so a completed row survives the pull that clears
        // its derived `isInInbox` (`cli-inbox-departures`).
        let in_inbox = |t: &Task| {
            crate::core::inbox_watch::matches_inbox_list(t)
                && !t.is_in_someday_maybe
                && !t.is_in_today
        };
        let mut tasks: Vec<&Task> = self
            .data
            .tasks
            .iter()
            .filter(|t| in_inbox(t) && self.task_passes_filter(t) && self.matches_filter_input(t))
            .collect();
        let context_parents = self.context_parents_for_view(&tasks, Membership::GtdList, in_inbox);
        tasks.extend(context_parents.iter());
        Self::sort_tasks_by_order(&mut tasks);
        let mut items = Vec::new();
        self.append_tasks(&mut items, &tasks);
        self.append_inbox_departures(&mut items);
        items
    }

    /// Faded "Left Inbox" section: tasks that were visible in the Inbox this
    /// session and no longer are, each carrying why (see `app::inbox_watch`),
    /// grouped Completed / Moved / Deleted under count subheadings. Mirrors the
    /// logged-tasks section in project views — `S` hides/shows it, `X` clears
    /// it. A completed task that is still an Inbox row has not left yet: it is
    /// listed here only once swept (IR-22).
    fn append_inbox_departures(&self, items: &mut Vec<DisplayItem>) {
        if self.inbox_watch.departed.is_empty() {
            return;
        }
        // Under a relaxed status filter a moved task (a deferred one, say) can
        // still be in the live list above — never list it twice.
        let already_shown: std::collections::HashSet<String> = items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Task(t) => Some(t.id.clone()),
                _ => None,
            })
            .collect();
        let mut groups: Vec<(DepartureGroup, Vec<Task>)> = DepartureGroup::ALL
            .iter()
            .map(|group| (*group, Vec::new()))
            .collect();
        for entry in &self.inbox_watch.departed {
            let source = if entry.group == DepartureGroup::Deleted {
                &self.data.trashed_tasks
            } else {
                &self.data.tasks
            };
            let Some(task) = source.iter().find(|t| t.id == entry.task_id) else {
                continue;
            };
            let hidden = match entry.group {
                // Still in the Inbox until the sweep logs it; kept meanwhile,
                // and undoing the sweep hides it again (IR-22).
                DepartureGroup::Completed => awaiting_sweep(task),
                DepartureGroup::Moved => task.is_logged || already_shown.contains(&task.id),
                DepartureGroup::Deleted => task.is_logged,
            };
            if hidden {
                continue;
            }
            let mut row = task.clone();
            row.is_inbox_departure = true;
            if let Some((_, rows)) = groups.iter_mut().find(|(g, _)| *g == entry.group) {
                rows.push(row);
            }
        }
        let total: usize = groups.iter().map(|(_, rows)| rows.len()).sum();
        if total == 0 {
            return;
        }

        items.push(DisplayItem::Spacer);
        if self.inbox_watch.show {
            items.push(DisplayItem::DateHeader(format!("Left Inbox ({total})")));
            for (group, rows) in groups {
                if rows.is_empty() {
                    continue;
                }
                items.push(DisplayItem::Hint(format!(
                    "{} ({})",
                    group.label(),
                    rows.len()
                )));
                items.extend(rows.into_iter().map(|t| DisplayItem::Task(Box::new(t))));
            }
        } else {
            items.push(DisplayItem::Hint(format!(
                "{total} task{} left the Inbox (S to view, X to clear)",
                if total == 1 { "" } else { "s" }
            )));
        }
    }

    pub(super) fn grouped_tasks_for_gtd_view(&self, item: &SidebarItem) -> Vec<DisplayItem> {
        let mut view_tasks: Vec<&Task> = self
            .data
            .tasks
            .iter()
            .filter(|t| self.task_matches_gtd_view(t, item))
            .filter(|t| self.task_passes_filter(t) && self.matches_filter_input(t))
            .collect();
        let context_parents =
            self.context_parents_for_view(&view_tasks, Membership::GtdList, |t| {
                self.task_matches_gtd_view(t, item)
            });
        view_tasks.extend(context_parents.iter());
        let mut items = match item {
            SidebarItem::SomedayMaybe => self.someday_projects_group(),
            SidebarItem::Today => self.take_arrived_section(&mut view_tasks),
            _ => Vec::new(),
        };
        let tasks = self.group_tasks_by_area_project(&view_tasks);
        if !items.is_empty() && !tasks.is_empty() {
            items.push(DisplayItem::Spacer);
        }
        items.extend(tasks);
        items
    }

    /// Today's Arrived section (`update-today-arrivals` D5), first: the
    /// arrived top-level rows without the Today status, in rank order, moved
    /// out of `view_tasks` (an arrived task that is also due soon is listed
    /// here only). The header carries the sunrise marker and the open count
    /// within the focus scope. Empty → no section.
    fn take_arrived_section(&self, view_tasks: &mut Vec<&Task>) -> Vec<DisplayItem> {
        let today = chrono::Local::now().date_naive();
        let since = self.sync.arrivals_since;
        let (arrived, rest): (Vec<&Task>, Vec<&Task>) = view_tasks
            .iter()
            .copied()
            .partition(|t| !t.is_context_parent && gtd::in_arrived_section(t, today, since));
        // The focus scope drops out-of-area rows later; judge emptiness and
        // the count on the rows it keeps, so no "Arrived (0)" header survives.
        let scope = self.focus_scope();
        let mut arrived: Vec<&Task> = arrived
            .into_iter()
            .filter(|t| scope.is_none_or(|a| self.task_in_focus_area(t, a)))
            .collect();
        *view_tasks = rest;
        if arrived.is_empty() {
            return Vec::new();
        }
        let open = arrived.iter().filter(|t| !t.is_completed).count();
        Self::sort_tasks_by_order(&mut arrived);
        let mut items = vec![DisplayItem::DateHeader(format!(
            "{GLYPH_ARRIVED} Arrived ({open})"
        ))];
        self.append_tasks(&mut items, &arrived);
        items
    }

    /// The Someday view's Projects group: open Someday projects in rank order,
    /// above the tasks. Hidden by the Available filter (Someday is not
    /// available) and narrowed by the type-to-filter text.
    fn someday_projects_group(&self) -> Vec<DisplayItem> {
        if self.filters.status == TaskFilter::Available {
            return Vec::new();
        }
        let needle = self.filters.input.to_lowercase();
        let mut projects: Vec<&Project> = self
            .data
            .projects
            .iter()
            .filter(|p| {
                crate::core::project_state::is_in_someday_list(p)
                    && p.name.to_lowercase().contains(&needle)
            })
            .collect();
        projects.sort_by(|a, b| crate::core::rank::compare_by_rank(*a, *b));
        if projects.is_empty() {
            return Vec::new();
        }
        let mut items = vec![DisplayItem::DateHeader("Projects".to_string())];
        items.extend(
            projects
                .into_iter()
                .map(|p| DisplayItem::SomedayProject(Box::new(p.clone()))),
        );
        items
    }

    fn task_matches_gtd_view(&self, task: &Task, item: &SidebarItem) -> bool {
        match item {
            // A completed row stays until swept (IR-33); `task_passes_filter`
            // drops it once logged.
            SidebarItem::Today => gtd::matches_today_list(
                task,
                chrono::Local::now().date_naive(),
                self.sync.arrivals_since,
            ),
            SidebarItem::Anytime => {
                task.is_anytime
                    && !task.is_completed
                    && !task.is_in_someday_maybe
                    && !task.is_waiting_for
                    && !task.is_delegated
            }
            SidebarItem::SomedayMaybe => task.is_in_someday_maybe,
            SidebarItem::WaitingFor => task.is_waiting_for,
            SidebarItem::Delegated => task.is_delegated,
            _ => false,
        }
    }

    fn group_tasks_by_area_project(&self, view_tasks: &[&Task]) -> Vec<DisplayItem> {
        let mut items = Vec::new();

        let mut root_tasks: Vec<&Task> = view_tasks
            .iter()
            .copied()
            .filter(|t| t.area_id.is_none() && t.project_id.is_none())
            .collect();
        Self::sort_tasks_by_order(&mut root_tasks);
        let has_root_tasks = !root_tasks.is_empty();
        self.append_tasks(&mut items, &root_tasks);

        let orphaned_projects: Vec<&Project> = self
            .data
            .projects
            .iter()
            .filter(|p| p.area_id.is_none())
            .collect();
        let mut first_project = true;
        for project in orphaned_projects {
            let mut project_tasks: Vec<&Task> = view_tasks
                .iter()
                .copied()
                .filter(|t| t.project_id.as_ref() == Some(&project.id))
                .collect();
            Self::sort_tasks_by_order(&mut project_tasks);
            if !project_tasks.is_empty() {
                if first_project && has_root_tasks {
                    items.push(DisplayItem::Spacer);
                }
                first_project = false;
                self.append_titled_task_group(
                    &mut items,
                    DisplayItem::ProjectHeader(project.name.clone()),
                    &project_tasks,
                    false,
                    true,
                );
            }
        }

        for area in &self.data.areas {
            let area_items = self.group_tasks_for_area_section(view_tasks, area);
            if !area_items.is_empty() {
                if !items.is_empty() {
                    items.push(DisplayItem::Spacer);
                }
                items.push(DisplayItem::AreaHeader(area.name.clone().to_uppercase()));
                items.extend(area_items);
            }
        }

        items
    }

    fn group_tasks_for_area_section(&self, view_tasks: &[&Task], area: &Area) -> Vec<DisplayItem> {
        let mut area_items = Vec::new();
        let mut area_root_tasks: Vec<&Task> = view_tasks
            .iter()
            .copied()
            .filter(|t| t.area_id.as_ref() == Some(&area.id) && t.project_id.is_none())
            .collect();
        Self::sort_tasks_by_order(&mut area_root_tasks);
        let area_has_root_tasks = !area_root_tasks.is_empty();
        self.append_tasks(&mut area_items, &area_root_tasks);

        let area_projects: Vec<&Project> = self
            .data
            .projects
            .iter()
            .filter(|p| p.area_id.as_ref() == Some(&area.id))
            .collect();
        let mut first_area_project = true;
        for project in area_projects {
            let mut project_tasks: Vec<&Task> = view_tasks
                .iter()
                .copied()
                .filter(|t| t.project_id.as_ref() == Some(&project.id))
                .collect();
            Self::sort_tasks_by_order(&mut project_tasks);
            if !project_tasks.is_empty() {
                if first_area_project && area_has_root_tasks {
                    area_items.push(DisplayItem::Spacer);
                }
                first_area_project = false;
                self.append_titled_task_group(
                    &mut area_items,
                    DisplayItem::ProjectHeader(project.name.clone()),
                    &project_tasks,
                    false,
                    true,
                );
            }
        }

        area_items
    }

    pub(super) fn grouped_tasks_for_area(&self, area_id: &str) -> Vec<DisplayItem> {
        let area_projects: Vec<&Project> = self
            .data
            .projects
            .iter()
            .filter(|p| p.area_id.as_deref() == Some(area_id))
            .collect();
        let area_project_ids: Vec<&String> = area_projects.iter().map(|p| &p.id).collect();
        // Someday tasks are listed at their rank slot, as on the web; the
        // Available filter hides them (`cli-gtd-status-grouping`).
        let in_area = |t: &Task| {
            let direct_match = t.area_id.as_deref() == Some(area_id);
            let inferred_match = t
                .project_id
                .as_ref()
                .is_some_and(|pid| area_project_ids.contains(&pid));
            direct_match || inferred_match
        };
        let mut area_tasks: Vec<&Task> = self
            .data
            .tasks
            .iter()
            .filter(|t| {
                in_area(t)
                    && !self.in_logged_project(t)
                    && (t.is_header() || self.task_passes_filter(t))
                    && self.matches_filter_input(t)
            })
            .collect();
        let context_parents =
            self.context_parents_for_view(&area_tasks, Membership::Container, in_area);
        area_tasks.extend(context_parents.iter());

        let mut items = Vec::new();
        // Context parents whose own project lies outside this area would fall
        // through the per-project loop below — show them as root rows.
        let mut root_tasks: Vec<&Task> = area_tasks
            .iter()
            .copied()
            .filter(|t| match &t.project_id {
                None => true,
                Some(pid) => t.is_context_parent && !area_project_ids.contains(&pid),
            })
            .collect();
        Self::sort_tasks_by_order(&mut root_tasks);
        let has_root_tasks = !root_tasks.is_empty();
        self.append_tasks(&mut items, &root_tasks);

        let mut first_project = true;
        for project in area_projects {
            let mut project_tasks: Vec<&Task> = area_tasks
                .iter()
                .copied()
                .filter(|t| t.project_id.as_ref() == Some(&project.id))
                .collect();
            Self::sort_tasks_by_order(&mut project_tasks);
            if !project_tasks.is_empty() {
                if first_project && has_root_tasks {
                    items.push(DisplayItem::Spacer);
                }
                first_project = false;
                items.push(DisplayItem::ProjectHeader(project.name.clone()));
                self.append_tasks_with_header_gaps(&mut items, &project_tasks);
                items.push(DisplayItem::Spacer);
            }
        }

        items
    }

    pub(super) fn grouped_tasks_for_project(&self, project_id: &str) -> Vec<DisplayItem> {
        let in_project = |t: &Task| t.project_id.as_deref() == Some(project_id) && !t.is_logged;
        let mut project_tasks: Vec<&Task> = self
            .data
            .tasks
            .iter()
            .filter(|t| {
                in_project(t)
                    && (t.is_header() || self.task_passes_filter(t))
                    && self.matches_filter_input(t)
            })
            .collect();
        let context_parents =
            self.context_parents_for_view(&project_tasks, Membership::Container, in_project);
        project_tasks.extend(context_parents.iter());
        Self::sort_tasks_by_order(&mut project_tasks);

        let mut live = Vec::new();
        self.append_tasks_with_header_gaps(&mut live, &project_tasks);
        // Status grouping re-arranges the live rows; logged history stays last.
        let mut items = self.maybe_group_by_status(live);

        let logged_count = self
            .data
            .tasks
            .iter()
            .filter(|t| t.is_logged && t.project_id.as_deref() == Some(project_id))
            .count();
        if logged_count == 0 {
            return items;
        }

        items.push(DisplayItem::Spacer);
        if self.filters.show_logged_in_project {
            let mut logged: Vec<&Task> = self
                .data
                .tasks
                .iter()
                .filter(|t| t.is_logged && t.project_id.as_deref() == Some(project_id))
                .collect();
            logged.sort_by(|a, b| {
                b.completed_at
                    .as_deref()
                    .unwrap_or("")
                    .cmp(a.completed_at.as_deref().unwrap_or(""))
            });
            items.push(DisplayItem::DateHeader(format!(
                "Logged ({})",
                logged.len()
            )));
            Self::push_tasks_flat(&mut items, &logged);
        } else {
            items.push(DisplayItem::Hint(format!(
                "Project has {} logged task{} (S to view)",
                logged_count,
                if logged_count == 1 { "" } else { "s" }
            )));
        }

        items
    }

    pub(super) fn grouped_tasks_for_tag(&self, tag_id: &str) -> Vec<DisplayItem> {
        let mut matching_ids = vec![tag_id.to_string()];
        matching_ids.extend(self.get_descendant_tag_ids(tag_id));
        let has_tag = |t: &Task| t.tags.iter().any(|tag| matching_ids.contains(&tag.id));

        let mut view_tasks: Vec<&Task> = self
            .data
            .tasks
            .iter()
            .filter(|t| has_tag(t) && self.task_passes_filter(t) && self.matches_filter_input(t))
            .collect();
        let context_parents =
            self.context_parents_for_view(&view_tasks, Membership::Attribute, has_tag);
        view_tasks.extend(context_parents.iter());
        Self::sort_tasks_by_order(&mut view_tasks);
        self.group_tasks_by_area_project(&view_tasks)
    }

    pub(super) fn tasks_for_review_project(&self, project_id: &str) -> Vec<DisplayItem> {
        let mut tasks: Vec<&Task> = self
            .data
            .tasks
            .iter()
            .filter(|t| {
                t.project_id.as_deref() == Some(project_id)
                    && self.task_passes_filter(t)
                    && self.matches_filter_input(t)
            })
            .collect();
        Self::sort_tasks_by_order(&mut tasks);
        let mut items = Vec::new();
        self.append_tasks(&mut items, &tasks);
        items
    }
}

#[cfg(test)]
mod tests;
