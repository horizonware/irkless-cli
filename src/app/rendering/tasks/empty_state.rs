//! Empty-state copy for a task list with no rows: a short title and a dim
//! subtitle, centred. The wording is the web's en_GB `emptyStates.*` copy, the
//! same strings the server seeds (`DefaultEmptyStateMessages`). Web picks one
//! of two variants at random; the CLI keeps one fixed variant per view, and
//! never one whose subtitle only makes sense with a mouse (drag, hover, drop).
//! Trash and Collections bring their own copy as list rows.

use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::{Modifier, Style},
    text::Line,
    widgets::{Paragraph, Wrap},
};

use crate::app::{App, SidebarItem, SidebarView};
use crate::core::view_prefs::{LogbookDateFilter, TaskFilter};

/// A title and an optional subtitle.
pub(crate) type EmptyCopy = (&'static str, Option<&'static str>);

impl App {
    /// The copy for the current view when its list is empty, or `None` when
    /// the view has none or a filter may be what emptied it: a search, the
    /// flag / overdue toggles, a status filter other than All, or an area
    /// focus scope. The copy says the view itself is empty, so it never shows
    /// over a filtered-out list.
    pub(crate) fn empty_state_copy(&self) -> Option<EmptyCopy> {
        if !self.filters.input.is_empty()
            || self.filters.flagged
            || self.filters.overdue
            || self.filters.status != TaskFilter::All
            || self.focus_scope().is_some()
        {
            return None;
        }
        let item = self.get_current_sidebar_item();
        match self.sidebar.view {
            SidebarView::Lists => item.and_then(|i| self.list_empty_copy(i)),
            SidebarView::Logbook => match item {
                Some(SidebarItem::LogbookFilter(LogbookDateFilter::All, ..)) => Some((
                    "No completed tasks yet.",
                    Some("Completed tasks are moved to the Logbook for reference."),
                )),
                _ => None,
            },
            SidebarView::Tags => match item {
                Some(SidebarItem::Tag(_)) => Some((
                    "No tasks with this tag.",
                    Some("Assign this tag to tasks so they appear here."),
                )),
                _ => None,
            },
            SidebarView::Forecast => Some((
                "Your schedule is clear.",
                Some("Set dates on tasks to see them in the forecast view."),
            )),
            SidebarView::Review | SidebarView::Collections | SidebarView::Trash => None,
        }
    }

    fn list_empty_copy(&self, item: &SidebarItem) -> Option<EmptyCopy> {
        Some(match item {
            SidebarItem::Inbox => (
                "Inbox zero!",
                Some("All captured items have been processed."),
            ),
            SidebarItem::Today => (
                "Your day is clear.",
                Some("Add tasks to Today to plan your focus."),
            ),
            SidebarItem::Scheduled => (
                "Nothing scheduled.",
                Some("Set a start or due date on tasks to see them here."),
            ),
            SidebarItem::Anytime => (
                "No tasks available.",
                Some("Tasks without a specific schedule will appear here."),
            ),
            SidebarItem::SomedayMaybe => (
                "Nothing on the horizon.",
                Some("Use Someday for ideas and tasks you might get to later."),
            ),
            SidebarItem::WaitingFor => (
                "Not waiting on anything.",
                Some("Mark tasks as Waiting For when they depend on someone else."),
            ),
            SidebarItem::Delegated => (
                "Nothing delegated.",
                Some("Tasks assigned to others will appear here."),
            ),
            SidebarItem::Plan(_) => ("This plan is empty.", None),
            // Web: a project whose tasks are all done says so instead.
            SidebarItem::Project(id) if self.project_has_completed_tasks(id) => (
                "All tasks completed",
                Some("This project has no remaining tasks"),
            ),
            SidebarItem::Project(_) => (
                "This project has no tasks yet.",
                Some("Add tasks to start building out this project."),
            ),
            SidebarItem::Area(_) => (
                "No tasks in this area.",
                Some("Tasks and projects assigned to this area will appear here."),
            ),
            _ => return None,
        })
    }

    fn project_has_completed_tasks(&self, project_id: &str) -> bool {
        self.data.tasks.iter().any(|t| {
            t.project_id.as_deref() == Some(project_id)
                && t.is_completed
                && !t.is_trashed
                && !t.is_template
        })
    }

    /// Draw `copy` centred in `area`, a third of the way down.
    pub(super) fn render_empty_state(&self, f: &mut Frame, area: Rect, copy: EmptyCopy) {
        let (title, subtitle) = copy;
        let mut lines = vec![Line::styled(
            title,
            Style::default().fg(self.current_theme.text_secondary),
        )];
        if let Some(sub) = subtitle {
            lines.push(Line::styled(
                sub,
                Style::default()
                    .fg(self.current_theme.text_tertiary)
                    .add_modifier(Modifier::DIM),
            ));
        }
        let top = area.height / 3;
        let rect = Rect {
            y: area.y + top,
            height: area.height - top,
            ..area
        };
        f.render_widget(
            Paragraph::new(lines)
                .alignment(Alignment::Center)
                .wrap(Wrap { trim: true }),
            rect,
        );
    }
}

#[cfg(test)]
mod tests {
    use crate::app::{App, SidebarItem, SidebarView};

    fn app_on(item: SidebarItem) -> App {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.sidebar.view = SidebarView::Lists;
        app.sidebar.items = vec![item];
        app.sidebar.index = 0;
        app
    }

    #[test]
    fn each_gtd_list_has_copy() {
        for item in [
            SidebarItem::Inbox,
            SidebarItem::Today,
            SidebarItem::Scheduled,
            SidebarItem::Anytime,
            SidebarItem::SomedayMaybe,
            SidebarItem::WaitingFor,
            SidebarItem::Delegated,
            SidebarItem::Project("p".into()),
            SidebarItem::Area("a".into()),
        ] {
            let app = app_on(item.clone());
            let (_, sub) = app.empty_state_copy().unwrap_or_else(|| panic!("{item:?}"));
            assert!(sub.is_some(), "{item:?} has a subtitle");
        }
    }

    #[test]
    fn a_search_or_toggle_filter_suppresses_the_copy() {
        let mut app = app_on(SidebarItem::Inbox);
        app.filters.input = "milk".into();
        assert!(app.empty_state_copy().is_none());
        app.filters.input.clear();
        app.filters.flagged = true;
        assert!(app.empty_state_copy().is_none());
    }

    #[test]
    fn a_status_filter_other_than_all_suppresses_the_copy() {
        use crate::core::view_prefs::TaskFilter;
        for filter in [
            TaskFilter::Available,
            TaskFilter::Remaining,
            TaskFilter::OtherPeople,
            TaskFilter::Completed,
        ] {
            let mut app = app_on(SidebarItem::Inbox);
            app.filters.status = filter.clone();
            assert!(app.empty_state_copy().is_none(), "{filter:?}");
        }
    }

    /// An Inbox with an open task, viewed under Completed, is an empty list
    /// but not an empty Inbox: the pane must not claim "Inbox zero!".
    #[test]
    fn a_filtered_out_inbox_does_not_claim_inbox_zero() {
        use crate::core::view_prefs::TaskFilter;
        use ratatui::{Terminal, backend::TestBackend};
        let mut app = App::new(
            vec![],
            vec![],
            vec![
                serde_json::from_value(serde_json::json!({
                    "id": "t", "title": "open", "isInInbox": true,
                }))
                .expect("valid task json"),
            ],
            vec![],
            None,
        );
        app.sidebar.view = SidebarView::Lists;
        app.sidebar.items = vec![SidebarItem::Inbox];
        app.sidebar.index = 0;
        app.filters.status = TaskFilter::Completed;
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).expect("test terminal");
        terminal.draw(|f| app.ui(f)).expect("draw");
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        assert!(!screen.contains("Inbox zero"), "{screen}");
    }

    #[test]
    fn a_project_with_only_completed_tasks_says_so() {
        let mut app = app_on(SidebarItem::Project("p".into()));
        app.data.tasks.push(
            serde_json::from_value(serde_json::json!({
                "id": "t", "title": "done", "projectId": "p", "isCompleted": true,
            }))
            .expect("valid task json"),
        );
        assert_eq!(
            app.empty_state_copy().map(|c| c.0),
            Some("All tasks completed")
        );
    }

    #[test]
    fn copy_never_points_at_a_mouse_gesture() {
        for item in [
            SidebarItem::Today,
            SidebarItem::Plan("x".into()),
            SidebarItem::Inbox,
        ] {
            let (title, sub) = app_on(item).empty_state_copy().expect("copy");
            let text = format!("{title} {}", sub.unwrap_or_default()).to_lowercase();
            for word in ["drag", "drop", "hover", "click"] {
                assert!(!text.contains(word), "{text}");
            }
        }
    }
}
