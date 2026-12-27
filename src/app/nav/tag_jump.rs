//! `g t`: jump from the focused task's tag to that tag's Tags view (Parity
//! `tag-focus`; web opens it on a Cmd/Ctrl-click of the tag pill). One tag
//! jumps straight there; several open a small picker of the task's tags
//! (`InputMode::TagJump`, drawn by `overlays::tag_jump`). Display and
//! navigation only: nothing is written. The jump changes the view like any
//! other goto key, so the view-history hook records it and `[` comes back.

use super::super::{App, InputMode, SidebarItem, SidebarView};
use crate::models::Tag;

/// Deepest parent chain the picker label follows (guards a cyclic chain).
const MAX_TAG_DEPTH: usize = 8;

/// One row of the picker: the tag to open and its `Parent › Child` label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TagJumpEntry {
    pub id: String,
    pub label: String,
}

/// The tag picker of `g t` on a task with several tags.
#[derive(Debug, Clone, Default)]
pub(crate) struct TagJumpState {
    pub entries: Vec<TagJumpEntry>,
    pub selected: usize,
}

/// `tag`'s name behind its ancestors' names, so two children called the same
/// under different parents stay apart.
fn tag_label(tag: &Tag, tags: &[Tag]) -> String {
    let mut names = vec![tag.name.as_str()];
    let mut parent = tag.parent_id.as_deref();
    while let Some(id) = parent {
        if names.len() > MAX_TAG_DEPTH {
            break;
        }
        let Some(p) = tags.iter().find(|t| t.id == id) else {
            break;
        };
        names.push(p.name.as_str());
        parent = p.parent_id.as_deref();
    }
    names.reverse();
    names.join(" › ")
}

impl App {
    /// `g t` on the focused task: jump to its only tag, open the picker for
    /// several, or say why nothing happened.
    pub(crate) fn start_tag_jump(&mut self) {
        // Inert in the read-mostly Trash view, like `g p`.
        if self.is_trash_view() {
            return;
        }
        // The sidebar's cursor isn't on a task, whatever the task list holds.
        let id = if self.selected_column == 0 {
            None
        } else {
            self.focused_task_id()
        };
        let Some(id) = id else {
            self.undo.feedback = Some("No task selected".to_string());
            return;
        };
        let entries = self.tag_jump_entries(&id);
        match entries.as_slice() {
            [] => self.undo.feedback = Some("This task has no tags".to_string()),
            [only] => {
                let id = only.id.clone();
                self.open_tag_view(&id);
            }
            _ => {
                self.modals.tag_jump = Some(TagJumpState {
                    entries,
                    selected: 0,
                });
                self.input_mode = InputMode::TagJump;
            }
        }
    }

    /// The task's tags that still exist, in the task's own order, labelled
    /// with their parent chain.
    fn tag_jump_entries(&self, task_id: &str) -> Vec<TagJumpEntry> {
        let Some(task) = self.data.tasks.iter().find(|t| t.id == task_id) else {
            return Vec::new();
        };
        task.tags
            .iter()
            .filter_map(|on_task| self.data.tags.iter().find(|t| t.id == on_task.id))
            .map(|tag| TagJumpEntry {
                id: tag.id.clone(),
                label: tag_label(tag, &self.data.tags),
            })
            .collect()
    }

    /// Show `tag_id` in the Tags view with the task pane focused. `false`
    /// (and the view left alone) when the tag no longer exists, or has no
    /// sidebar row (a child whose parent is missing locally, or a parent
    /// cycle). Shared with search's tag results.
    pub(crate) fn open_tag_view(&mut self, tag_id: &str) -> bool {
        if !self.data.tags.iter().any(|t| t.id == tag_id) {
            self.undo.feedback = Some("That tag no longer exists".to_string());
            return false;
        }
        let is_row = |item: &SidebarItem| matches!(item, SidebarItem::Tag(id) if id == tag_id);
        // Check the row exists before switching, so a miss changes nothing.
        if !Self::build_tags_sidebar(&self.data.tags).iter().any(is_row) {
            self.undo.feedback = Some("That tag isn't in the sidebar".to_string());
            return false;
        }
        if self.sidebar.view != SidebarView::Tags {
            self.sidebar.view = SidebarView::Tags;
            self.rebuild_sidebar();
        }
        let Some(idx) = self.sidebar.items.iter().position(is_row) else {
            return false;
        };
        self.sidebar.index = idx;
        self.selected_column = 1;
        self.task_list.state.select(Some(0));
        self.update_info_items();
        true
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, DisplayItem, InputMode, SidebarItem, SidebarView};
    use crate::models::{Project, Tag, Task};

    fn tag(id: &str, name: &str, parent: Option<&str>) -> Tag {
        Tag {
            id: id.to_string(),
            name: name.to_string(),
            parent_id: parent.map(str::to_string),
            ..Tag::default()
        }
    }

    fn task(id: &str, project: Option<&str>, tags: &[&Tag]) -> Task {
        Task {
            id: id.to_string(),
            title: id.to_string(),
            is_in_inbox: project.is_none(),
            is_anytime: project.is_some(),
            project_id: project.map(str::to_string),
            tags: tags.iter().map(|t| (*t).clone()).collect(),
            ..Task::default()
        }
    }

    /// Inbox holds `none` (untagged), `one` (child tag `work › deep`) and
    /// `many` (`home`, `work`); project `p1` holds a task, so its view has a
    /// non-task row.
    fn app() -> App {
        let home = tag("home", "home", None);
        let work = tag("work", "work", None);
        let deep = tag("deep", "deep", Some("work"));
        let project = Project {
            id: "p1".to_string(),
            name: "Project".to_string(),
            ..Project::default()
        };
        let tasks = vec![
            task("none", None, &[]),
            task("one", None, &[&deep]),
            task("many", None, &[&home, &work]),
            task("in-p", Some("p1"), &[&home]),
        ];
        let mut app = App::new(vec![], vec![project], tasks, vec![home, work, deep], None);
        app.goto_gtd_view(&SidebarItem::Inbox);
        app
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// One event through the loop's hooks, as `event_loop` runs it.
    fn press(app: &mut App, code: KeyCode) {
        let before = app.view_key();
        let event = key(code);
        app.handle_key(event);
        app.note_view_after_key(&before, &event);
    }

    fn g_t(app: &mut App) {
        press(app, KeyCode::Char('g'));
        press(app, KeyCode::Char('t'));
    }

    fn focus_task(app: &mut App, id: &str) {
        app.selected_column = 1;
        let row = (app.get_grouped_tasks().iter())
            .position(|i| matches!(i, DisplayItem::Task(t) if t.id == id))
            .expect("task row");
        app.task_list.state.select(Some(row));
    }

    fn sidebar_tag(app: &App) -> Option<String> {
        match app.sidebar.items.get(app.sidebar.index) {
            Some(SidebarItem::Tag(id)) if app.sidebar.view == SidebarView::Tags => Some(id.clone()),
            _ => None,
        }
    }

    #[test]
    fn one_tag_jumps_straight_to_the_exact_child_tag() {
        let mut app = app();
        focus_task(&mut app, "one");
        g_t(&mut app);
        assert_eq!(
            sidebar_tag(&app).as_deref(),
            Some("deep"),
            "child, not parent"
        );
        assert_eq!(app.selected_column, 1);
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(!app.chord.g, "chord consumed");
    }

    #[test]
    fn several_tags_open_the_picker_and_enter_jumps() {
        let mut app = app();
        focus_task(&mut app, "many");
        g_t(&mut app);
        assert!(matches!(app.input_mode, InputMode::TagJump));
        let labels: Vec<_> = (app.modals.tag_jump.as_ref().expect("picker").entries)
            .iter()
            .map(|e| e.label.clone())
            .collect();
        assert_eq!(labels, ["home", "work"]);
        assert_eq!(app.sidebar.view, SidebarView::Lists, "nothing moved yet");

        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(sidebar_tag(&app).as_deref(), Some("work"));
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(app.modals.tag_jump.is_none());
    }

    #[test]
    fn esc_closes_the_picker_and_stays_put() {
        let mut app = app();
        focus_task(&mut app, "many");
        let before = app.view_key();
        g_t(&mut app);
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(app.modals.tag_jump.is_none());
        assert_eq!(app.view_key(), before);
        assert_eq!(app.focused_task_id().as_deref(), Some("many"));
    }

    #[test]
    fn picker_cursor_stays_in_bounds() {
        let mut app = app();
        focus_task(&mut app, "many");
        g_t(&mut app);
        for _ in 0..5 {
            press(&mut app, KeyCode::Down);
        }
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Up);
        assert_eq!(app.modals.tag_jump.as_ref().map(|p| p.selected), Some(0));
    }

    #[test]
    fn no_tags_says_so_and_does_nothing() {
        let mut app = app();
        focus_task(&mut app, "none");
        let before = app.view_key();
        g_t(&mut app);
        assert_eq!(app.view_key(), before);
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert_eq!(app.undo.feedback.as_deref(), Some("This task has no tags"));
    }

    #[test]
    fn a_non_task_row_or_the_sidebar_jumps_nowhere() {
        let mut app = app();
        app.selected_column = 0;
        let before = app.view_key();
        g_t(&mut app);
        assert_eq!(app.view_key(), before, "sidebar focus");
        assert_eq!(app.undo.feedback.as_deref(), Some("No task selected"));

        // Anytime groups `in-p` under its project's header row.
        app.goto_gtd_view(&SidebarItem::Anytime);
        app.selected_column = 1;
        let header = (app.get_grouped_tasks().iter())
            .position(|i| matches!(i, DisplayItem::ProjectHeader(_)))
            .expect("project header row");
        app.task_list.state.select(Some(header));
        let before = app.view_key();
        g_t(&mut app);
        assert_eq!(app.view_key(), before, "project header row");
        assert_eq!(app.undo.feedback.as_deref(), Some("No task selected"));
    }

    #[test]
    fn back_returns_to_the_view_the_jump_left() {
        let mut app = app();
        focus_task(&mut app, "one");
        let start = app.view_key();
        // The loop records the settled starting view first.
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(app.sidebar.history.current(), Some(&start));
        focus_task(&mut app, "one");
        g_t(&mut app);
        assert_eq!(sidebar_tag(&app).as_deref(), Some("deep"));

        press(&mut app, KeyCode::Char('['));
        assert_eq!(app.view_key(), start, "Back undoes the jump");
        press(&mut app, KeyCode::Char(']'));
        assert_eq!(
            sidebar_tag(&app).as_deref(),
            Some("deep"),
            "Forward redoes it"
        );
    }

    #[test]
    fn picker_jump_is_one_history_step() {
        let mut app = app();
        focus_task(&mut app, "many");
        let start = app.view_key();
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Char('k'));
        focus_task(&mut app, "many");
        g_t(&mut app);
        press(&mut app, KeyCode::Enter);
        assert_eq!(sidebar_tag(&app).as_deref(), Some("home"));
        press(&mut app, KeyCode::Char('['));
        assert_eq!(app.view_key(), start);
    }

    #[test]
    fn bare_t_and_a_broken_chord_still_go_to_today() {
        let mut app = app();
        focus_task(&mut app, "one");
        press(&mut app, KeyCode::Char('t'));
        assert_eq!(
            app.sidebar.items.get(app.sidebar.index),
            Some(&SidebarItem::Today)
        );

        let mut app = self::app();
        focus_task(&mut app, "one");
        press(&mut app, KeyCode::Char('g'));
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Char('t'));
        assert_eq!(
            app.sidebar.items.get(app.sidebar.index),
            Some(&SidebarItem::Today)
        );
    }

    #[test]
    fn a_deleted_tag_on_the_task_is_left_out() {
        let mut app = app();
        // `many` keeps `work` on the task while the tag itself is gone.
        app.data.tags.retain(|t| t.id != "work");
        focus_task(&mut app, "many");
        g_t(&mut app);
        assert_eq!(sidebar_tag(&app).as_deref(), Some("home"), "only tag left");
    }

    #[test]
    fn an_orphan_child_tag_leaves_the_view_alone() {
        let mut app = app();
        // `deep`'s parent is missing locally: the Tags sidebar has no row.
        app.data.tags.retain(|t| t.id != "work");
        focus_task(&mut app, "one");
        let before = app.view_key();
        g_t(&mut app);
        assert_eq!(app.view_key(), before);
        assert_eq!(app.sidebar.view, SidebarView::Lists);
        assert_eq!(
            app.undo.feedback.as_deref(),
            Some("That tag isn't in the sidebar")
        );
    }

    #[test]
    fn m_then_g_then_t_tag_jumps_with_the_mark_chord_dropped() {
        let mut app = app();
        focus_task(&mut app, "one");
        press(&mut app, KeyCode::Char('m'));
        assert!(app.chord.m);
        press(&mut app, KeyCode::Char('g'));
        assert!(!app.chord.m, "arming g cancels m");
        assert_eq!(app.chord.armed_prefix(), Some('g'), "which-key shows g");
        press(&mut app, KeyCode::Char('t'));
        assert_eq!(sidebar_tag(&app).as_deref(), Some("deep"));
        assert!(!app.has_pending_mutations(), "nothing marked");
    }

    #[test]
    fn a_global_key_after_g_disarms_it() {
        let mut app = app();
        focus_task(&mut app, "one");
        press(&mut app, KeyCode::Char('g'));
        app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert!(!app.chord.g, "Ctrl-z consumed globally disarms g");
        press(&mut app, KeyCode::Char('t'));
        assert_eq!(
            app.sidebar.items.get(app.sidebar.index),
            Some(&SidebarItem::Today)
        );
    }

    #[test]
    fn a_mouse_click_after_g_disarms_it() {
        use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let mut app = app();
        focus_task(&mut app, "one");
        // Laid-out panes (a click hit-tests them); the click lands outside.
        app.rects.sidebar = ratatui::layout::Rect::new(0, 0, 20, 20);
        app.rects.tasks = ratatui::layout::Rect::new(20, 0, 40, 20);
        press(&mut app, KeyCode::Char('g'));
        let at = |kind| MouseEvent {
            kind,
            column: 100,
            row: 100,
            modifiers: KeyModifiers::NONE,
        };
        app.handle_mouse_event(at(MouseEventKind::Moved));
        assert!(app.chord.g, "a bare move keeps the chord");
        app.handle_mouse_event(at(MouseEventKind::Down(MouseButton::Left)));
        assert!(!app.chord.g, "a click disarms it");
    }

    #[test]
    fn search_tag_results_share_the_jump() {
        let mut app = app();
        assert!(app.open_tag_view("deep"));
        assert_eq!(sidebar_tag(&app).as_deref(), Some("deep"));
        assert!(!app.open_tag_view("gone"));
        assert_eq!(sidebar_tag(&app).as_deref(), Some("deep"), "unchanged");
    }

    /// Trash is read-mostly: `g t` is inert there, like `g p`, rather than
    /// saying a tagged trashed task "has no tags".
    #[test]
    fn g_t_is_inert_in_trash() {
        let home = tag("home", "home", None);
        let mut gone = task("gone", None, &[&home]);
        gone.is_trashed = true;
        gone.trashed_batch_id = Some("batch-gone".to_string());
        let mut app = App::new(vec![], vec![], vec![gone], vec![home], None);
        press(&mut app, KeyCode::Char('7'));
        app.selected_column = 1;
        app.task_list.state.select(Some(0));
        assert!(app.is_trash_view());
        assert_eq!(app.focused_task_id().as_deref(), Some("gone"));

        press(&mut app, KeyCode::Char('g'));
        press(&mut app, KeyCode::Char('t'));

        assert_eq!(app.undo.feedback, None);
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(app.is_trash_view(), "no jump out of Trash");
        assert!(!app.chord.g, "chord consumed");
    }
}
