//! Search result construction and navigation.

use crate::app::{App, DisplayItem, SearchResult, SidebarItem, SidebarView};
use crate::core::gtd;
use crate::models::Task;

/// Most results the search overlay lists, across every category: views,
/// then tasks, projects, areas, tags, then trashed rows.
const SEARCH_CAP: usize = 15;

impl App {
    pub(crate) fn update_search_results(&mut self) {
        self.search.results.clear();
        self.search.selected = 0;

        if self.search.query.is_empty() {
            return;
        }

        let query = self.search.query.to_lowercase();
        let views: Vec<(SidebarItem, &str)> = vec![
            (SidebarItem::Inbox, "inbox"),
            (SidebarItem::Today, "today"),
            (SidebarItem::Scheduled, "upcoming"),
            (SidebarItem::Anytime, "anytime"),
            (SidebarItem::SomedayMaybe, "someday maybe someday/maybe"),
            (SidebarItem::WaitingFor, "waiting waiting for"),
            (SidebarItem::Delegated, "delegated"),
        ];

        for (item, keywords) in views {
            if keywords.split_whitespace().any(|kw| kw.contains(&query))
                || keywords.contains(&query)
            {
                self.search.results.push(SearchResult::View(item));
            }
        }

        let data = &self.data;
        // A recurring template (and its checklist rows) is the series' hidden
        // source row; only its instances are found (web parity).
        let live = (data.tasks.iter())
            .filter(|t| !t.is_template && t.title.to_lowercase().contains(&query))
            .map(|t| SearchResult::Task(Box::new(t.clone())))
            .chain(
                (data.projects.iter())
                    .filter(|p| {
                        crate::core::project_state::is_listed(p)
                            && p.name.to_lowercase().contains(&query)
                    })
                    .map(|p| SearchResult::Project(Box::new(p.clone()))),
            )
            .chain(
                (data.areas.iter())
                    .filter(|a| a.name.to_lowercase().contains(&query))
                    .map(|a| SearchResult::Area(Box::new(a.clone()))),
            )
            .chain(
                (data.tags.iter())
                    .filter(|t| t.name.to_lowercase().contains(&query))
                    .map(|t| SearchResult::Tag(Box::new(t.clone()))),
            );
        let room = SEARCH_CAP.saturating_sub(self.search.results.len());
        self.search.results.extend(live.take(room));

        // Trashed rows (spec *Trashed Items In Global Search*): after every
        // live result, so none ever outranks one. Age-concealed rows are not
        // in `trashed_*` at all, so they are never found.
        let trashed = self
            .data
            .trashed_tasks
            .iter()
            .filter(|t| t.title.to_lowercase().contains(&query))
            .map(|t| SearchResult::TrashedTask(Box::new(t.clone())))
            .chain(
                self.data
                    .trashed_projects
                    .iter()
                    .filter(|p| p.name.to_lowercase().contains(&query))
                    .map(|p| SearchResult::TrashedProject(Box::new(p.clone()))),
            );
        let room = SEARCH_CAP.saturating_sub(self.search.results.len());
        self.search.results.extend(trashed.take(room));
    }

    pub(crate) fn navigate_to_search_result(&mut self, result: SearchResult) {
        match result {
            SearchResult::View(sidebar_item) => {
                self.ensure_lists_view();
                self.goto_gtd_view(&sidebar_item);
            }
            SearchResult::Task(task) => self.focus_task_result(&task),
            SearchResult::Project(project) => {
                self.ensure_lists_view();
                if let Some(idx) =
                    self.sidebar.items.iter().position(
                        |item| matches!(item, SidebarItem::Project(id) if *id == project.id),
                    )
                {
                    self.sidebar.index = idx;
                    self.selected_column = 1;
                    self.task_list.state.select(Some(0));
                    self.update_info_items();
                }
            }
            SearchResult::Area(area) => {
                self.ensure_lists_view();
                if let Some(idx) = self
                    .sidebar
                    .items
                    .iter()
                    .position(|item| matches!(item, SidebarItem::Area(id) if *id == area.id))
                {
                    self.sidebar.index = idx;
                    self.selected_column = 1;
                    self.task_list.state.select(Some(0));
                    self.update_info_items();
                }
            }
            SearchResult::Tag(tag) => {
                if self.sidebar.view != SidebarView::Tags {
                    self.sidebar.view = SidebarView::Tags;
                    self.rebuild_sidebar();
                }
                if let Some(idx) = self
                    .sidebar
                    .items
                    .iter()
                    .position(|item| matches!(item, SidebarItem::Tag(id) if *id == tag.id))
                {
                    self.sidebar.index = idx;
                    self.selected_column = 1;
                    self.task_list.state.select(Some(0));
                    self.update_info_items();
                }
            }
            SearchResult::TrashedTask(task) => {
                self.focus_trash_row(
                    |item| matches!(item, DisplayItem::Task(t) if t.id == task.id),
                );
            }
            SearchResult::TrashedProject(project) => self.focus_trash_row(
                |item| matches!(item, DisplayItem::TrashedProject(p) if p.id == project.id),
            ),
        }
    }

    /// Open the list a task result lives in with its row focused. A subtask
    /// result unfolds its parent so the row itself is visible (IR-36).
    fn focus_task_result(&mut self, task: &Task) {
        self.ensure_lists_view();
        let route = self.search_route(task);
        if let Some(project_id) = &route.project_id {
            if let Some(idx) = self
                .sidebar
                .items
                .iter()
                .position(|item| matches!(item, SidebarItem::Project(id) if id == project_id))
            {
                self.sidebar.index = idx;
            }
        } else if let Some(area_id) = &route.area_id {
            if let Some(idx) = self
                .sidebar
                .items
                .iter()
                .position(|item| matches!(item, SidebarItem::Area(id) if id == area_id))
            {
                self.sidebar.index = idx;
            }
        } else if route.is_in_today {
            self.goto_gtd_view(&SidebarItem::Today);
        } else if route.is_in_inbox {
            self.goto_gtd_view(&SidebarItem::Inbox);
        } else {
            self.goto_gtd_view(&SidebarItem::Today);
        }

        // IR-36: a folded parent keeps the subtask row out of the list.
        if let Some(parent_id) = &task.parent_id {
            self.task_list.collapsed_subtask_parents.remove(parent_id);
        }
        self.selected_column = 1;
        let items = self.get_grouped_tasks();
        for (i, item) in items.iter().enumerate() {
            if let DisplayItem::Task(t) = item
                && t.id == task.id
            {
                self.task_list.state.select(Some(i));
                break;
            }
        }
        self.update_info_items();
    }

    /// The task whose placement picks the list a task result opens in. A
    /// subtask is listed under its parent: in the parent's project/area
    /// view, and in the parent's GTD list unless it has a placement of its
    /// own (`gtd::has_own_placement`) — IR-36.
    fn search_route(&self, task: &Task) -> Task {
        let parent = (task.parent_id.as_deref())
            .and_then(|pid| self.data.tasks.iter().find(|p| p.id == pid));
        match parent {
            None => task.clone(),
            Some(parent) if !gtd::has_own_placement(task) => parent.clone(),
            Some(parent) => Task {
                project_id: parent.project_id.clone(),
                area_id: parent.area_id.clone(),
                ..task.clone()
            },
        }
    }

    /// Open Trash (recording Back), band All, with the matching row focused.
    fn focus_trash_row(&mut self, is_row: impl Fn(&DisplayItem) -> bool) {
        self.enter_trash_view();
        self.selected_column = 1;
        if let Some(i) = self.get_grouped_tasks().iter().position(is_row) {
            self.task_list.state.select(Some(i));
        }
        self.update_info_items();
    }

    fn ensure_lists_view(&mut self) {
        if self.sidebar.view != SidebarView::Lists {
            self.sidebar.view = SidebarView::Lists;
            self.rebuild_sidebar();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Area, Project, Tag, Task};

    fn area(id: &str, name: &str) -> Area {
        Area {
            id: id.to_string(),
            name: name.to_string(),
            ..Area::default()
        }
    }

    fn project(id: &str, name: &str, area_id: Option<&str>) -> Project {
        Project {
            id: id.to_string(),
            name: name.to_string(),
            area_id: area_id.map(str::to_string),
            ..Project::default()
        }
    }

    fn task(id: &str, title: &str, project_id: Option<&str>) -> Task {
        Task {
            id: id.to_string(),
            title: title.to_string(),
            project_id: project_id.map(str::to_string),
            ..Task::default()
        }
    }

    fn tag(id: &str, name: &str) -> Tag {
        Tag {
            id: id.to_string(),
            name: name.to_string(),
            ..Tag::default()
        }
    }

    fn app_with_search_data() -> App {
        App::new(
            vec![area("a1", "Work")],
            vec![project("p1", "Roadmap", Some("a1"))],
            vec![task("t1", "Call Alex", Some("p1"))],
            vec![tag("tag1", "Errands")],
            None,
        )
    }

    #[test]
    fn update_search_results_finds_views_and_entities() {
        let mut app = app_with_search_data();

        app.search.query = "road".to_string();
        app.update_search_results();
        assert!(matches!(
            app.search.results.first(),
            Some(SearchResult::Project(project)) if project.id == "p1"
        ));

        app.search.query = "err".to_string();
        app.update_search_results();
        assert!(matches!(
            app.search.results.first(),
            Some(SearchResult::Tag(tag)) if tag.id == "tag1"
        ));

        app.search.query = "today".to_string();
        app.update_search_results();
        assert!(matches!(
            app.search.results.first(),
            Some(SearchResult::View(SidebarItem::Today))
        ));
    }

    #[test]
    fn navigate_to_search_result_selects_task_project_sidebar() {
        let mut app = app_with_search_data();
        let task = app.data.tasks[0].clone();

        app.navigate_to_search_result(SearchResult::Task(Box::new(task)));

        assert!(matches!(app.sidebar.view, SidebarView::Lists));
        assert!(matches!(
            app.sidebar.items.get(app.sidebar.index),
            Some(SidebarItem::Project(id)) if id == "p1"
        ));
        assert_eq!(app.selected_column, 1);
        assert_eq!(app.task_list.state.selected(), Some(0));
    }

    fn trashed(id: &str, title: &str, stamp: Option<&str>) -> Task {
        Task {
            is_trashed: true,
            trashed_at: stamp.map(str::to_string),
            trashed_batch_id: Some(format!("b-{id}")),
            ..task(id, title, None)
        }
    }

    fn app_with_trash() -> App {
        let binned = Project {
            is_trashed: true,
            trashed_batch_id: Some("b-p".to_string()),
            ..project("p-bin", "Fence binned", None)
        };
        App::new(
            vec![],
            vec![project("p1", "Fence live", None), binned],
            vec![
                trashed("t-bin", "Fence paint", None),
                task("t1", "Fence posts", Some("p1")),
                trashed("t-old", "Fence ancient", Some("2020-01-01T00:00:00+00:00")),
            ],
            vec![],
            None,
        )
    }

    fn result_ids(app: &App) -> Vec<String> {
        app.search
            .results
            .iter()
            .map(|r| match r {
                SearchResult::Task(t) => t.id.clone(),
                SearchResult::Project(p) => p.id.clone(),
                SearchResult::TrashedTask(t) => format!("trashed:{}", t.id),
                SearchResult::TrashedProject(p) => format!("trashed:{}", p.id),
                _ => "other".to_string(),
            })
            .collect()
    }

    #[test]
    fn trashed_rows_rank_below_every_live_result_and_expired_ones_are_not_found() {
        let mut app = app_with_trash();
        app.search.query = "fence".to_string();
        app.update_search_results();
        assert_eq!(
            result_ids(&app),
            ["t1", "p1", "trashed:t-bin", "trashed:p-bin"],
            "the 2020 row is past retention: concealed, not found"
        );
    }

    #[test]
    fn enter_on_a_trashed_result_opens_trash_on_that_row() {
        let mut app = app_with_trash();
        let row = app
            .data
            .trashed_tasks
            .iter()
            .find(|t| t.id == "t-bin")
            .cloned()
            .unwrap();

        app.navigate_to_search_result(SearchResult::TrashedTask(Box::new(row)));

        assert_eq!(app.sidebar.view, SidebarView::Trash);
        assert_eq!(
            app.sidebar.items[app.sidebar.index],
            SidebarItem::TrashBand(crate::app::TrashBand::All)
        );
        assert!(app.sidebar.before_trash.is_some(), "Back recorded");
        assert_eq!(app.selected_column, 1);
        let focused = app.task_list.state.selected().unwrap();
        assert!(matches!(
            app.get_grouped_tasks().get(focused),
            Some(DisplayItem::Task(t)) if t.id == "t-bin"
        ));
    }

    #[test]
    fn navigate_to_search_result_switches_to_tags_for_tag_target() {
        let mut app = app_with_search_data();
        let tag = app.data.tags[0].clone();

        app.navigate_to_search_result(SearchResult::Tag(Box::new(tag)));

        assert!(matches!(app.sidebar.view, SidebarView::Tags));
        assert!(matches!(
            app.sidebar.items.get(app.sidebar.index),
            Some(SidebarItem::Tag(id)) if id == "tag1"
        ));
        assert_eq!(app.selected_column, 1);
    }

    #[test]
    fn the_cap_holds_across_categories() {
        let tasks = (0..SEARCH_CAP + 3)
            .map(|i| Task {
                id: format!("t{i}"),
                title: format!("needle {i}"),
                ..Default::default()
            })
            .collect();
        let areas = vec![area("a1", "needle area")];
        let mut app = App::new(areas, vec![], tasks, vec![], None);
        app.search.query = "needle".to_string();
        app.update_search_results();

        assert_eq!(app.search.results.len(), SEARCH_CAP);
        assert!(
            (app.search.results.iter()).all(|r| matches!(r, SearchResult::Task(_))),
            "a later category must not slip in past the cap"
        );
    }

    fn subtask(id: &str, title: &str, parent: &str) -> Task {
        Task {
            parent_id: Some(parent.to_string()),
            ..task(id, title, None)
        }
    }

    fn selected_task_id(app: &App) -> Option<String> {
        let i = app.task_list.state.selected()?;
        match app.get_grouped_tasks().get(i)? {
            DisplayItem::Task(t) => Some(t.id.clone()),
            _ => None,
        }
    }

    /// IR-36: a subtask result under a folded parent unfolds the parent and
    /// lands on the subtask row itself.
    #[test]
    fn jump_to_subtask_result_expands_its_parent_and_selects_it() {
        let mut app = App::new(
            vec![],
            vec![project("p1", "Roadmap", None)],
            vec![
                task("t0", "Earlier task", Some("p1")),
                task("t1", "Parent", Some("p1")),
                subtask("s1", "Hidden child", "t1"),
            ],
            vec![],
            None,
        );
        app.task_list.collapsed_subtask_parents.insert("t1".into());
        let target = app.data.tasks.iter().find(|t| t.id == "s1").cloned();

        app.navigate_to_search_result(SearchResult::Task(Box::new(target.unwrap())));

        assert!(matches!(
            app.sidebar.items.get(app.sidebar.index),
            Some(SidebarItem::Project(id)) if id == "p1"
        ));
        assert!(!app.task_list.collapsed_subtask_parents.contains("t1"));
        assert_eq!(selected_task_id(&app).as_deref(), Some("s1"));
    }

    /// IR-36: a subtask with no placement of its own sits in its parent's
    /// list, so the jump follows the parent there (here Inbox, not Today).
    #[test]
    fn jump_to_inheriting_subtask_follows_its_parents_list() {
        let parent = Task {
            is_in_inbox: true,
            ..task("t1", "Inbox parent", None)
        };
        let mut app = App::new(
            vec![],
            vec![],
            vec![parent, subtask("s1", "Inbox child", "t1")],
            vec![],
            None,
        );
        app.task_list.collapsed_subtask_parents.insert("t1".into());
        let target = app.data.tasks.iter().find(|t| t.id == "s1").cloned();

        app.navigate_to_search_result(SearchResult::Task(Box::new(target.unwrap())));

        assert!(matches!(
            app.sidebar.items.get(app.sidebar.index),
            Some(SidebarItem::Inbox)
        ));
        assert_eq!(selected_task_id(&app).as_deref(), Some("s1"));
    }

    #[test]
    fn search_lists_recurring_instances_not_their_template() {
        let template = Task {
            is_template: true,
            is_anytime: true,
            ..task("tpl", "Water plants", None)
        };
        let checklist = Task {
            is_template: true,
            parent_id: Some("tpl".to_string()),
            ..task("tpl-c", "Water plants: ferns", None)
        };
        let instance = Task {
            template_id: Some("tpl".to_string()),
            is_anytime: true,
            ..task("i1", "Water plants", None)
        };
        let mut app = App::new(
            vec![],
            vec![],
            vec![template, checklist, instance],
            vec![],
            None,
        );

        app.search.query = "water".to_string();
        app.update_search_results();

        let found: Vec<&str> = (app.search.results.iter())
            .filter_map(|r| match r {
                SearchResult::Task(t) => Some(t.id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(found, ["i1"], "the series' hidden rows are never found");
    }
}
