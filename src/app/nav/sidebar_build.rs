//! Sidebar row builders, one per sidebar view, and `rebuild_sidebar`, which
//! swaps the rows in when the view or its data changes. Split out of
//! `app/mod.rs` (over its size budget).

use chrono::{DateTime, Utc};
use std::collections::HashSet;

use crate::app::{App, DisplayItem, LogbookDateFilter, ReviewCategory, SidebarItem, SidebarView};
use crate::core::month;
use crate::models::{Area, Collection, Project, Tag, Task};

impl App {
    pub(in crate::app) fn build_lists_sidebar(
        areas: &[Area],
        projects: &[Project],
        collapse_projects: bool,
        collapsed_areas: &HashSet<String>,
        slot_plan: Option<&str>,
        focus_area: Option<&str>,
    ) -> Vec<SidebarItem> {
        // The active plan occupies Today's position (`cli-plans` Today Slot).
        let slot = slot_plan.map_or(SidebarItem::Today, |id| SidebarItem::Plan(id.to_string()));
        let mut sidebar_items = vec![
            SidebarItem::Inbox,
            SidebarItem::Divider,
            slot,
            SidebarItem::Scheduled,
            SidebarItem::Anytime,
            SidebarItem::SomedayMaybe,
            SidebarItem::WaitingFor,
            SidebarItem::Delegated,
            SidebarItem::Divider,
        ];

        // Sort areas by order
        let mut sorted_areas: Vec<&Area> = areas.iter().collect();
        sorted_areas.sort_by(crate::core::rank::compare_by_rank);

        // Area focus: only the focus area, as a heading with its projects
        // at root (fold state ignored); other areas and unassigned
        // projects are hidden. An unknown id falls through to the full list.
        if let Some(area) = focus_area.and_then(|id| sorted_areas.iter().find(|a| a.id == id)) {
            sidebar_items.push(SidebarItem::Area(area.id.clone()));
            if !collapse_projects {
                let mut focused: Vec<&Project> = projects
                    .iter()
                    .filter(|p| {
                        p.area_id.as_ref() == Some(&area.id)
                            && crate::core::project_state::is_listed(p)
                    })
                    .collect();
                focused.sort_by(crate::core::rank::compare_by_rank);
                sidebar_items.extend(focused.iter().map(|p| SidebarItem::Project(p.id.clone())));
            }
            return sidebar_items;
        }

        // Orphaned (area-less) projects — above areas
        if !collapse_projects {
            let mut orphaned_projects: Vec<&Project> = projects
                .iter()
                .filter(|p| p.area_id.is_none() && crate::core::project_state::is_listed(p))
                .collect();
            orphaned_projects.sort_by(crate::core::rank::compare_by_rank);
            for project in orphaned_projects {
                sidebar_items.push(SidebarItem::Project(project.id.clone()));
            }
        }

        for area in &sorted_areas {
            sidebar_items.push(SidebarItem::Area(area.id.clone()));
            if !collapse_projects && !collapsed_areas.contains(&area.id) {
                // Sort projects within this area by order
                let mut area_projects: Vec<&Project> = projects
                    .iter()
                    .filter(|p| {
                        p.area_id.as_ref() == Some(&area.id)
                            && crate::core::project_state::is_listed(p)
                    })
                    .collect();
                area_projects.sort_by(crate::core::rank::compare_by_rank);
                for project in area_projects {
                    sidebar_items.push(SidebarItem::Project(project.id.clone()));
                }
            }
        }

        sidebar_items
    }

    pub(in crate::app) fn build_logbook_sidebar(
        tasks: &[Task],
        projects: &[Project],
        _active_filter: &LogbookDateFilter,
    ) -> Vec<SidebarItem> {
        use chrono::{Datelike, Local, NaiveDate, NaiveDateTime};

        let now = Local::now().naive_local();
        let today = now.date();

        // Monday-based week start
        let days_since_monday = today.weekday().num_days_from_monday();
        let week_start = today - chrono::Duration::days(i64::from(days_since_monday));

        let month_start = month::month_start(today);
        let last_month_start = month::prev_month_start(today);
        let year_start = month::year_start(today);
        let last_year_start = month::year_start(year_start - chrono::Days::new(1));

        let parse_completed = |completed_at: Option<&String>| -> Option<NaiveDate> {
            completed_at.and_then(|s| {
                NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f%z")
                    .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%z"))
                    .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.fZ"))
                    .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%SZ"))
                    .map(|dt| dt.date())
                    .ok()
                    .or_else(|| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
            })
        };

        // Count logged tasks and logged projects per filter — one badge, as the
        // Trash bands fold both.
        let logged: Vec<(NaiveDate,)> = tasks
            .iter()
            .filter(|t| t.is_logged && t.completed_at.is_some())
            .filter_map(|t| parse_completed(t.completed_at.as_ref()).map(|d| (d,)))
            .chain(
                projects
                    .iter()
                    .filter(|p| crate::core::project_state::is_in_logbook(p))
                    .filter_map(|p| parse_completed(p.completed_at.as_ref()).map(|d| (d,))),
            )
            .collect();

        let count = |filter: &LogbookDateFilter| -> usize {
            logged
                .iter()
                .filter(|(d,)| match filter {
                    LogbookDateFilter::ThisWeek => *d >= week_start,
                    LogbookDateFilter::ThisMonth => {
                        d.year() == today.year() && d.month() == today.month()
                    }
                    LogbookDateFilter::LastMonth => *d >= last_month_start && *d < month_start,
                    LogbookDateFilter::YearSoFar => *d >= year_start,
                    LogbookDateFilter::LastYear => *d >= last_year_start && *d < year_start,
                    LogbookDateFilter::Older => *d < last_year_start,
                    LogbookDateFilter::All => true,
                })
                .count()
        };

        let filters: Vec<(LogbookDateFilter, &str)> = vec![
            (LogbookDateFilter::ThisWeek, "This Week"),
            (LogbookDateFilter::ThisMonth, "This Month"),
            (LogbookDateFilter::LastMonth, "Last Month"),
            (LogbookDateFilter::YearSoFar, "Year So Far"),
            (LogbookDateFilter::LastYear, "Last Year"),
            (LogbookDateFilter::Older, "Older"),
            (LogbookDateFilter::All, "All Logged"),
        ];

        filters
            .into_iter()
            .map(|(f, label)| {
                let c = count(&f);
                SidebarItem::LogbookFilter(f, label.to_string(), c)
            })
            .collect()
    }

    /// Collections in web-UI order: `sort_order` ascending, name as tiebreak.
    pub(in crate::app) fn build_collections_sidebar(
        collections: &[Collection],
    ) -> Vec<SidebarItem> {
        let mut sorted: Vec<&Collection> = collections.iter().collect();
        sorted.sort_by(|a, b| {
            a.sort_order
                .cmp(&b.sort_order)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        sorted
            .into_iter()
            .map(|c| SidebarItem::Collection(c.id.clone()))
            .collect()
    }

    pub(in crate::app) fn build_tags_sidebar(tags: &[Tag]) -> Vec<SidebarItem> {
        // Build hierarchical tag list: roots first, then children indented
        let mut result = Vec::new();
        let mut sorted_tags: Vec<&Tag> = tags.iter().collect();
        sorted_tags.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));

        fn add_children(parent_id: &str, tags: &[&Tag], result: &mut Vec<SidebarItem>) {
            let children: Vec<&&Tag> = tags
                .iter()
                .filter(|t| t.parent_id.as_deref() == Some(parent_id))
                .collect();
            for child in children {
                result.push(SidebarItem::Tag(child.id.clone()));
                add_children(&child.id, tags, result);
            }
        }

        let roots: Vec<&&Tag> = sorted_tags
            .iter()
            .filter(|t| t.parent_id.is_none())
            .collect();
        for root in roots {
            result.push(SidebarItem::Tag(root.id.clone()));
            add_children(&root.id, &sorted_tags, &mut result);
        }

        result
    }

    pub(crate) fn rebuild_sidebar(&mut self) {
        self.drop_stale_focus();
        let prev_sidebar_index = self.sidebar.index;
        let prev_task_index = self.task_list.state.selected();

        self.sidebar.items = match self.sidebar.view {
            SidebarView::Lists => Self::build_lists_sidebar(
                &self.data.areas,
                &self.data.projects,
                self.reorder.area_active,
                &self.sidebar.collapsed_areas,
                self.slot_plan().map(|p| p.id.as_str()),
                self.focus_area(),
            ),
            SidebarView::Tags => Self::build_tags_sidebar(&self.data.tags),
            SidebarView::Collections => Self::build_collections_sidebar(&self.data.collections),
            SidebarView::Review => {
                Self::build_review_sidebar(&self.data.projects, self.focus_area())
            }
            SidebarView::Logbook => Self::build_logbook_sidebar(
                &self.data.tasks,
                &self.data.projects,
                &self.filters.logbook,
            ),
            SidebarView::Forecast => {
                Self::build_forecast_sidebar(&self.data.tasks, &self.forecast.interval)
            }
            SidebarView::Trash => self.build_trash_sidebar(),
        };

        // Restore sidebar index, clamped to valid range
        if prev_sidebar_index < self.sidebar.items.len() {
            self.sidebar.index = prev_sidebar_index;
        } else if !self.sidebar.items.is_empty() {
            self.sidebar.index = self.sidebar.items.len() - 1;
        } else {
            self.sidebar.index = 0;
        }
        // Skip header items if we landed on one
        while self.sidebar.index < self.sidebar.items.len()
            && self
                .sidebar
                .items
                .get(self.sidebar.index)
                .is_some_and(SidebarItem::is_non_selectable)
        {
            self.sidebar.index += 1;
        }

        // Restore task selection — clamp to current task list length
        let items = self.get_grouped_tasks();
        let task_count = items.len();
        if let Some(prev) = prev_task_index {
            if prev < task_count {
                self.task_list.state.select(Some(prev));
            } else if task_count > 0 {
                self.task_list.state.select(Some(task_count - 1));
            } else {
                self.task_list.state.select(Some(0));
            }
        } else {
            self.task_list.state.select(Some(0));
        }
        // A Forecast repeat never holds the cursor (`cli-forecast-ghosts`):
        // they trail their groups, so step back to the nearest real row.
        if let Some(at) = self.task_list.state.selected()
            && matches!(items.get(at), Some(DisplayItem::Ghost(_)))
        {
            let grouped = self.status_grouping_active();
            let back = (0..at).rev().find(|&i| items[i].is_selectable(grouped));
            self.task_list.state.select(Some(back.unwrap_or(0)));
        }
        self.update_info_items();
    }

    pub(in crate::app) fn build_review_sidebar(
        projects: &[Project],
        focus_area: Option<&str>,
    ) -> Vec<SidebarItem> {
        let mut never_reviewed: Vec<&Project> = Vec::new();
        let mut overdue: Vec<&Project> = Vec::new();
        let mut due_soon: Vec<&Project> = Vec::new();
        let mut this_week: Vec<&Project> = Vec::new();
        let mut upcoming: Vec<&Project> = Vec::new();

        let now = Utc::now();

        // Logged projects are finished: never up for review (web
        // `reviewSorting`).
        for project in projects
            .iter()
            .filter(|p| crate::core::project_state::is_listed(p))
            .filter(|p| focus_area.is_none_or(|a| crate::core::focus::project_in_focus(p, a)))
        {
            if project.last_reviewed_at.is_none() && project.review_interval.unwrap_or(0) > 0 {
                never_reviewed.push(project);
            } else if project.is_overdue_for_review {
                overdue.push(project);
            } else if project.is_due_soon_for_review {
                due_soon.push(project);
            } else if let Some(ref next_date_str) = project.next_review_date {
                if let Ok(next_date) = DateTime::parse_from_rfc3339(next_date_str) {
                    let days_until = (next_date.with_timezone(&Utc) - now).num_days();
                    if days_until <= 10 {
                        this_week.push(project);
                    } else {
                        upcoming.push(project);
                    }
                } else {
                    upcoming.push(project);
                }
            } else if project.review_interval.unwrap_or(0) > 0 {
                upcoming.push(project);
            }
            // Projects with no reviewInterval are excluded
        }

        // Sort each group
        never_reviewed.sort_by(|a, b| a.name.cmp(&b.name));
        let sort_by_review_date = |a: &&Project, b: &&Project| -> std::cmp::Ordering {
            let date_a = a.next_review_date.as_deref().unwrap_or("");
            let date_b = b.next_review_date.as_deref().unwrap_or("");
            date_a.cmp(date_b)
        };
        overdue.sort_by(sort_by_review_date);
        due_soon.sort_by(sort_by_review_date);
        this_week.sort_by(sort_by_review_date);
        upcoming.sort_by(sort_by_review_date);

        let mut items = Vec::new();

        let add_group =
            |items: &mut Vec<SidebarItem>, category: ReviewCategory, projects: &[&Project]| {
                if projects.is_empty() {
                    return;
                }
                if !items.is_empty() {
                    items.push(SidebarItem::Spacer);
                }
                items.push(SidebarItem::ReviewHeader(category));
                for p in projects {
                    items.push(SidebarItem::ReviewProject(p.id.clone()));
                }
            };

        add_group(&mut items, ReviewCategory::NeverReviewed, &never_reviewed);
        add_group(&mut items, ReviewCategory::Overdue, &overdue);
        add_group(&mut items, ReviewCategory::DueSoon, &due_soon);
        add_group(&mut items, ReviewCategory::ThisWeek, &this_week);
        add_group(&mut items, ReviewCategory::Upcoming, &upcoming);

        if items.is_empty() {
            // All up to date — placeholder
            items.push(SidebarItem::Spacer);
        }

        items
    }
}
