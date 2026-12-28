//! Normal-mode key handling (`InputMode::Normal`). This module owns the
//! dispatcher; each key group lives in its own submodule and reports whether
//! it consumed the key.

mod create;
mod edit;
mod filters;
mod navigation;
mod nesting;
mod tasks;
mod views;

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::{App, SidebarView};

impl App {
    pub(super) fn handle_normal_key(&mut self, key: KeyEvent) {
        // Any key that isn't the armed prefix's second key disarms it (`g`,
        // `m`, `z` and `C` alike; the lists come from the keymap table).
        // Otherwise a key some handler claims without consulting the chord
        // (`t` = Today after `z`) leaves the prefix armed to swallow a later
        // one (`r` read as `z r`).
        self.chord.disarm_unless_second_key(key.code);

        match key.code {
            KeyCode::Char('q') => {
                self.loop_flags.should_quit = true;
                return;
            }
            KeyCode::Esc if self.project_info_focus().is_some() => {
                // Out of a project's info pane, back to the sidebar.
                self.selected_column = 0;
                self.attach.project_focus = None;
                return;
            }
            KeyCode::Esc => {
                // In the Trash sidebar Esc is Back (when a view was recorded).
                if !(self.selected_column == 0 && self.go_back_from_trash()) {
                    self.cancel_normal_mode_state();
                }
                return;
            }
            _ => {}
        }

        // Groups are tried in order; the first to claim the key wins. Key sets
        // are disjoint apart from `3`, where the modifier guards separate the
        // sidebar-view switch from the macOS Opt-3 tag picker.
        //
        // The Trash view is read-mostly: only its own actions (restore,
        // permanent delete, empty), view switches and navigation apply. The
        // live-task groups (complete / flag / move / tag / mark / filter /
        // create / edit / reorder) are inert there, and on a Left Inbox
        // Deleted row.
        let handled = if self.is_trash_view() {
            self.handle_trash_key(key)
                || self.handle_view_key(key)
                || self.handle_move_key(key)
                || self.handle_pane_key(key)
        } else if self.focused_deleted_departure().is_some() {
            // A Left Inbox Deleted row is a trashed task: only `u` (restore)
            // acts on it; the section's own `S` / `X` and filters still apply.
            self.handle_deleted_departure_key(key)
                || self.handle_view_key(key)
                || self.handle_move_key(key)
                || self.handle_pane_key(key)
                || self.handle_filter_key(key)
        } else {
            self.handle_view_key(key)
                || self.handle_move_key(key)
                || self.handle_pane_key(key)
                || self.handle_filter_key(key)
                || self.handle_plan_key(key)
                || self.handle_create_key(key)
                || self.handle_edit_key(key)
                || self.handle_task_key(key)
        };

        if !handled {
            // Unclaimed keys clear any pending chord (the old catch-all arm).
            if self.chord.c {
                self.chord.c = false;
            } else {
                self.chord.m = false;
                self.chord.z = false;
                self.reorder.sidebar_dimming = false;
            }
        }
    }

    /// Trash-only keys: `Backspace` = permanent delete (confirmed), `u` =
    /// restore row / batch, `X` = Empty Trash (confirmed), `Enter` on the
    /// Back row = previous view. Everything a live row would do (`Space`,
    /// `f`, `M`, `#`, `m…`, `J`/`K`, filters) is a deliberate no-op here, so
    /// those keys are neither claimed nor passed on.
    fn handle_trash_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Backspace => self.delete_focused_item(),
            KeyCode::Char('u') if key.modifiers.is_empty() => self.restore_focused_trash_item(),
            KeyCode::Char('X') => self.confirm_empty_trash(),
            KeyCode::Enter
                if self.selected_column == 0
                    && self.sidebar.items.get(self.sidebar.index)
                        == Some(&crate::app::SidebarItem::TrashBack) =>
            {
                self.go_back_from_trash();
            }
            _ => return false,
        }
        true
    }

    /// Deleted-row keys (`cli-inbox-departures`): `u` restores; every other
    /// live-task key is inert, `Enter` included (the row doesn't open).
    fn handle_deleted_departure_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('u') if key.modifiers.is_empty() => {
                self.restore_deleted_departure();
                true
            }
            _ => false,
        }
    }

    /// `Esc`: drop the forecast date selection and clear every pending chord.
    fn cancel_normal_mode_state(&mut self) {
        // In Forecast view, Esc clears date selection
        if self.sidebar.view == SidebarView::Forecast && self.forecast.selected_date.is_some() {
            self.forecast.selected_date = None;
            self.task_list.state.select(Some(0));
        }
        self.chord.m = false;
        self.chord.z = false;
        self.chord.g = false;
        self.reorder.sidebar_dimming = false;
        self.marks.clear();
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, DisplayItem, InputMode, PendingMutation, SidebarItem, TaskFilter};
    use crate::models::Task;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn app_with_task() -> App {
        let mut app = App::new(
            vec![],
            vec![],
            vec![Task {
                id: "t1".to_string(),
                title: "task".to_string(),
                is_in_inbox: true,
                ..Task::default()
            }],
            vec![],
            None,
        );
        app.task_list.state.select(Some(0));
        // Most task-pane shortcuts gate on the active column.
        app.selected_column = 1;
        app
    }

    /// Inbox view with one recorded departure.
    fn app_in_inbox_with_departure() -> App {
        let mut app = app_with_task();
        app.handle_normal_key(key(KeyCode::Char('i')));
        app.seed_inbox_watch();
        app.replace_tasks(vec![Task {
            id: "t1".to_string(),
            title: "task".to_string(),
            is_in_someday_maybe: true,
            ..Task::default()
        }]);
        assert_eq!(app.inbox_watch.departed.len(), 1, "test setup");
        app
    }

    /// Inbox view with `t1` moved to Trash and the cursor on its Deleted row.
    fn app_on_a_deleted_departure() -> App {
        let mut app = app_with_task();
        app.handle_normal_key(key(KeyCode::Char('i')));
        app.seed_inbox_watch();
        app.replace_tasks(vec![Task {
            id: "t1".to_string(),
            title: "task".to_string(),
            is_in_inbox: true,
            is_trashed: true,
            ..Task::default()
        }]);
        let row = app
            .get_grouped_tasks()
            .iter()
            .position(|i| matches!(i, DisplayItem::Task(t) if t.is_inbox_departure))
            .expect("Deleted row listed");
        app.task_list.state.select(Some(row));
        app.selected_column = 1;
        assert_eq!(app.focused_deleted_departure().as_deref(), Some("t1"));
        app
    }

    #[test]
    fn a_deleted_departure_is_inert_but_u_restores_it() {
        let mut app = app_on_a_deleted_departure();
        for code in [
            KeyCode::Char(' '),
            KeyCode::Char('f'),
            KeyCode::Enter,
            KeyCode::Backspace,
            KeyCode::Char('M'),
            KeyCode::Char('#'),
        ] {
            app.handle_normal_key(key(code));
        }
        assert!(!app.has_pending_mutations(), "nothing enqueued");
        assert!(
            matches!(app.input_mode, InputMode::Normal),
            "no modal or form opened"
        );

        app.handle_normal_key(key(KeyCode::Char('u')));
        let m = app.take_next_mutation().expect("Restore queued");
        assert!(matches!(
            m,
            PendingMutation::Restore(ref targets)
                if targets == &[crate::core::commands::TrashEntity::Task("t1".to_string())]
        ));
    }

    #[test]
    fn shift_s_toggles_the_left_inbox_section() {
        let mut app = app_in_inbox_with_departure();
        assert!(app.inbox_watch.show, "shown by default");
        app.handle_normal_key(key(KeyCode::Char('S')));
        assert!(!app.inbox_watch.show);
        app.handle_normal_key(key(KeyCode::Char('S')));
        assert!(app.inbox_watch.show);
        assert!(
            !app.filters.show_logged_in_project,
            "the Inbox branch must not touch the project-logged toggle"
        );
    }

    #[test]
    fn shift_x_clears_the_left_inbox_list() {
        let mut app = app_in_inbox_with_departure();
        app.handle_normal_key(key(KeyCode::Char('X')));
        assert!(app.inbox_watch.departed.is_empty());
        assert!(app.inbox_watch.show, "clearing does not hide the section");
    }

    #[test]
    fn shift_x_outside_the_inbox_leaves_the_list_alone() {
        let mut app = app_in_inbox_with_departure();
        app.sidebar.items = vec![SidebarItem::Today];
        app.sidebar.index = 0;
        app.handle_normal_key(key(KeyCode::Char('X')));
        assert_eq!(app.inbox_watch.departed.len(), 1);
    }

    #[test]
    fn q_sets_should_quit() {
        let mut app = app_with_task();
        app.handle_normal_key(key(KeyCode::Char('q')));
        assert!(app.loop_flags.should_quit);
    }

    #[test]
    fn i_navigates_to_inbox_view() {
        let mut app = app_with_task();
        app.handle_normal_key(key(KeyCode::Char('i')));
        let item = app
            .sidebar
            .items
            .get(app.sidebar.index)
            .expect("sidebar selection");
        assert!(matches!(item, SidebarItem::Inbox));
    }

    #[test]
    fn m_arms_mark_chord_without_committing() {
        let mut app = app_with_task();
        app.handle_normal_key(key(KeyCode::Char('m')));
        assert!(app.chord.m, "mark chord armed");
        assert!(!app.has_pending_mutations());
    }

    #[test]
    fn m_then_t_enqueues_set_gtd_flag_today_and_clears_chord() {
        let mut app = app_with_task();
        app.handle_normal_key(key(KeyCode::Char('m')));
        app.handle_normal_key(key(KeyCode::Char('t')));
        assert!(!app.chord.m, "chord consumed");
        let m = app.take_next_mutation().expect("SetGtdFlag queued");
        assert!(matches!(m, PendingMutation::SetGtdFlag(ref id, _) if id == "t1"));
    }

    #[test]
    fn cap_c_arms_create_chord_then_cap_a_opens_create_area_modal() {
        let mut app = app_with_task();
        app.handle_normal_key(key(KeyCode::Char('C')));
        assert!(app.chord.c, "create chord armed");

        app.handle_normal_key(key(KeyCode::Char('A')));
        assert!(matches!(app.input_mode, InputMode::CreateArea));
        assert!(app.modals.create_entity.is_some());
        assert!(!app.chord.c, "chord consumed");
    }

    #[test]
    fn a_alone_sets_available_task_filter() {
        let mut app = app_with_task();
        app.handle_normal_key(key(KeyCode::Char('a')));
        assert!(matches!(app.filters.status, TaskFilter::Available));
    }

    #[test]
    fn space_toggles_task_completion() {
        let mut app = app_with_task();
        // Move to tasks column so the shortcut targets the selected task.
        app.selected_column = 1;
        app.handle_normal_key(key(KeyCode::Char(' ')));
        let m = app.take_next_mutation().expect("ToggleCompletion queued");
        assert!(matches!(m, PendingMutation::ToggleCompletion(ref id) if id == "t1"));
    }

    #[test]
    fn slash_enters_search_mode_with_empty_query() {
        let mut app = app_with_task();
        app.handle_normal_key(key(KeyCode::Char('/')));
        assert!(matches!(app.input_mode, InputMode::Search));
        assert!(app.search.query.is_empty());
    }

    #[test]
    fn semicolon_enters_leap_mode() {
        let mut app = app_with_task();
        app.handle_normal_key(key(KeyCode::Char(';')));
        assert!(matches!(app.input_mode, InputMode::Leap));
        assert!(app.modals.leap.is_some());
    }

    #[test]
    fn question_mark_via_dispatcher_toggles_help_overlay() {
        // `?` is owned by `handle_global_key`, not `handle_normal_key`, so we
        // exercise the dispatcher to hit the right code path.
        let mut app = app_with_task();
        assert!(!app.show_help);
        app.handle_key(key(KeyCode::Char('?')));
        assert!(app.show_help);
        // Any subsequent keypress clears the overlay (global handler).
        app.handle_key(key(KeyCode::Char('?')));
        assert!(!app.show_help);
    }

    fn app_in_collections_view(collections: Vec<crate::models::Collection>) -> App {
        let mut app = app_with_task();
        app.data.collections = collections;
        app.sidebar.view = crate::app::SidebarView::Collections;
        app.rebuild_sidebar();
        app.selected_column = 0;
        app
    }

    #[test]
    fn plus_opens_collection_create_form_in_collections_view_only() {
        let mut app = app_with_task(); // Lists view
        app.handle_normal_key(key(KeyCode::Char('+')));
        assert!(app.modals.collection_form.is_none());
        assert!(matches!(app.input_mode, InputMode::Normal));

        let mut app = app_in_collections_view(vec![]);
        app.handle_normal_key(key(KeyCode::Char('+')));
        assert!(matches!(app.input_mode, InputMode::CollectionForm));
        let form = app
            .modals
            .collection_form
            .as_ref()
            .expect("create form opened");
        assert!(form.editing_id.is_none());
        assert!(form.rules.is_empty());
    }

    #[test]
    fn e_on_collection_row_opens_seeded_edit_form() {
        let collection: crate::models::Collection = serde_json::from_value(serde_json::json!({
            "id": "c1",
            "name": "Errands",
            "matchLogic": "any",
            "filterRules": {"rules": [
                {"field": "flagged", "operator": "equals", "value": true}
            ]}
        }))
        .unwrap();
        let mut app = app_in_collections_view(vec![collection]);
        assert!(matches!(
            app.sidebar.items.get(app.sidebar.index),
            Some(SidebarItem::Collection(_))
        ));

        app.handle_normal_key(key(KeyCode::Char('e')));

        assert!(matches!(app.input_mode, InputMode::CollectionForm));
        let form = app
            .modals
            .collection_form
            .as_ref()
            .expect("edit form opened");
        assert_eq!(form.editing_id.as_deref(), Some("c1"));
        assert_eq!(form.name, "Errands");
        assert!(!form.match_all);
        assert_eq!(form.rules.len(), 1);
    }

    #[test]
    fn e_refuses_edit_when_stored_rules_are_malformed() {
        let collection: crate::models::Collection = serde_json::from_value(serde_json::json!({
            "id": "c1",
            "name": "Broken",
            "filterRules": {"rules": [
                {"field": "bogus", "operator": "equals", "value": 1}
            ]}
        }))
        .unwrap();
        let mut app = app_in_collections_view(vec![collection]);

        app.handle_normal_key(key(KeyCode::Char('e')));

        assert!(app.modals.collection_form.is_none());
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(
            app.undo
                .feedback
                .as_deref()
                .is_some_and(|m| m.contains("Cannot edit collection")),
            "refusal is surfaced in the status line"
        );
    }

    // ── Trash ────────────────────────────────────────────────────────────

    fn trashed(id: &str) -> Task {
        Task {
            id: id.to_string(),
            title: id.to_string(),
            is_in_inbox: true,
            is_trashed: true,
            trashed_batch_id: Some(format!("batch-{id}")),
            ..Task::default()
        }
    }

    fn app_in_trash(tasks: Vec<Task>) -> App {
        let mut app = App::new(vec![], vec![], tasks, vec![], None);
        app.handle_normal_key(key(KeyCode::Char('7')));
        app.selected_column = 1;
        app.task_list.state.select(Some(0));
        app
    }

    #[test]
    fn backspace_on_a_live_task_moves_it_to_trash_without_a_modal() {
        let mut app = app_with_task();
        app.handle_normal_key(key(KeyCode::Backspace));
        let m = app.take_next_mutation().expect("TrashTask queued");
        assert!(matches!(m, PendingMutation::TrashTask(ref id) if id == "t1"));
        assert!(matches!(app.input_mode, InputMode::Normal));
    }

    #[test]
    fn backspace_on_a_header_deletes_it_outright_without_a_modal() {
        let project = crate::models::Project {
            id: "p1".to_string(),
            name: "P".to_string(),
            ..Default::default()
        };
        let header = Task {
            id: "t1".to_string(),
            title: "Section".to_string(),
            project_id: Some("p1".to_string()),
            task_type: Some(crate::models::TaskType::Header),
            ..Task::default()
        };
        let mut app = App::new(vec![], vec![project], vec![header], vec![], None);
        app.sidebar.index = app
            .sidebar
            .items
            .iter()
            .position(|i| matches!(i, SidebarItem::Project(id) if id == "p1"))
            .expect("project row");
        app.selected_column = 1;
        let row = app
            .get_grouped_tasks()
            .iter()
            .position(|i| matches!(i, DisplayItem::Task(t) if t.id == "t1"))
            .expect("header row rendered in its project");
        app.task_list.state.select(Some(row));
        app.handle_normal_key(key(KeyCode::Backspace));
        let m = app.take_next_mutation().expect("DeleteHeader queued");
        assert!(matches!(m, PendingMutation::DeleteHeader(ref id) if id == "t1"));
        assert!(matches!(app.input_mode, InputMode::Normal));
    }

    #[test]
    fn seven_opens_the_trash_view() {
        let app = app_in_trash(vec![trashed("t1")]);
        assert_eq!(app.sidebar.view, crate::app::SidebarView::Trash);
        assert_eq!(app.sidebar.items[0], SidebarItem::TrashBack);
        assert_eq!(
            app.sidebar.items[app.sidebar.index],
            SidebarItem::TrashBand(crate::app::TrashBand::All),
            "entry lands on All"
        );
        assert_eq!(app.get_grouped_tasks().len(), 1);
    }

    #[test]
    fn in_trash_live_task_actions_are_inert() {
        let mut app = app_in_trash(vec![trashed("t1")]);
        for code in [
            KeyCode::Char(' '),
            KeyCode::Char('f'),
            KeyCode::Char('M'),
            KeyCode::Char('#'),
            KeyCode::Char('J'),
            KeyCode::Char('K'),
            KeyCode::Char('a'),
            KeyCode::Char('n'),
        ] {
            app.handle_normal_key(key(code));
        }
        assert!(!app.has_pending_mutations(), "nothing enqueued");
        assert!(
            matches!(app.input_mode, InputMode::Normal),
            "no modal opened"
        );
        assert!(
            matches!(app.filters.status, TaskFilter::All),
            "status filter untouched"
        );
    }

    #[test]
    fn in_trash_u_restores_the_focused_row() {
        let mut app = app_in_trash(vec![trashed("t1")]);
        app.handle_normal_key(key(KeyCode::Char('u')));
        let m = app.take_next_mutation().expect("Restore queued");
        assert!(matches!(
            m,
            PendingMutation::Restore(ref targets)
                if targets == &[crate::core::commands::TrashEntity::Task("t1".to_string())]
        ));
    }

    #[test]
    fn in_trash_u_on_a_batch_row_restores_the_batch() {
        let mut parent = trashed("parent");
        parent.trashed_batch_id = Some("b".to_string());
        let mut child = trashed("child");
        child.parent_id = Some("parent".to_string());
        child.trashed_batch_id = Some("b".to_string());
        let mut app = app_in_trash(vec![parent, child]);
        app.selected_column = 0;
        // Back, six bands, divider, then the batch entry.
        app.sidebar.index = 8;
        assert!(matches!(app.sidebar.items[8], SidebarItem::TrashBatch(..)));
        app.handle_normal_key(key(KeyCode::Char('u')));
        assert!(matches!(
            app.take_next_mutation(),
            Some(PendingMutation::RestoreBatch(ref b)) if b == "b"
        ));
    }

    #[test]
    fn in_trash_backspace_asks_before_deleting_permanently() {
        let mut app = app_in_trash(vec![trashed("t1")]);
        app.handle_normal_key(key(KeyCode::Backspace));
        assert!(matches!(app.input_mode, InputMode::ConfirmDelete));
        assert!(matches!(
            app.modals.confirm_delete.as_ref().map(|s| &s.target),
            Some(crate::app::DeleteTarget::TrashedTask(id)) if id == "t1"
        ));
        assert!(
            !app.has_pending_mutations(),
            "nothing deleted until confirmed"
        );
    }

    #[test]
    fn in_trash_shift_x_asks_before_emptying_with_a_count() {
        let mut app = app_in_trash(vec![trashed("t1"), trashed("t2")]);
        app.handle_normal_key(key(KeyCode::Char('X')));
        assert!(matches!(
            app.modals.confirm_delete.as_ref().map(|s| &s.target),
            Some(crate::app::DeleteTarget::EmptyTrash(ids)) if ids.len() == 2
        ));

        let mut empty = app_in_trash(vec![]);
        empty.handle_normal_key(key(KeyCode::Char('X')));
        assert!(empty.modals.confirm_delete.is_none());
        assert_eq!(
            empty.undo.feedback.as_deref(),
            Some("Trash is already empty")
        );
    }

    #[test]
    fn in_trash_view_switches_and_navigation_still_work() {
        let mut app = app_in_trash(vec![trashed("t1")]);
        app.handle_normal_key(key(KeyCode::Char('1')));
        assert_eq!(app.sidebar.view, crate::app::SidebarView::Lists);
        app.handle_normal_key(key(KeyCode::Char('i')));
        assert!(matches!(
            app.sidebar.items.get(app.sidebar.index),
            Some(SidebarItem::Inbox)
        ));
    }

    #[test]
    fn g_x_reports_when_the_focused_task_has_no_link() {
        let mut app = app_with_task();
        app.handle_normal_key(key(KeyCode::Char('g')));
        app.handle_normal_key(key(KeyCode::Char('x')));
        assert_eq!(
            app.undo.feedback.as_deref(),
            Some("No link in this task's notes")
        );
        assert!(app.marks.is_empty(), "g x must not mark the task");
        assert!(!app.chord.g);
    }

    #[test]
    fn a_key_between_g_and_x_disarms_the_chord() {
        let mut app = app_with_task();
        app.handle_normal_key(key(KeyCode::Char('g')));
        app.handle_normal_key(key(KeyCode::Char('a')));
        app.handle_normal_key(key(KeyCode::Char('x')));
        assert!(app.marks.contains("t1"), "bare x marks the task");
        assert_ne!(
            app.undo.feedback.as_deref(),
            Some("No link in this task's notes")
        );
    }

    #[test]
    fn g_x_needs_a_task_pane_focus() {
        let mut app = app_with_task();
        app.selected_column = 0;
        app.handle_normal_key(key(KeyCode::Char('g')));
        app.handle_normal_key(key(KeyCode::Char('x')));
        assert_eq!(app.undo.feedback.as_deref(), Some("No task selected"));
    }

    fn active_plan(id: &str) -> crate::models::Plan {
        crate::models::Plan {
            id: id.into(),
            name: id.into(),
            is_active: true,
            ..crate::models::Plan::default()
        }
    }

    #[test]
    fn g_p_swaps_the_today_slot_and_never_adds_to_the_plan() {
        let mut app = app_with_task();
        app.set_plans(vec![active_plan("a")], true);
        app.selected_column = 1;
        app.task_list.state.select(Some(0));
        app.handle_normal_key(key(KeyCode::Char('g')));
        app.handle_normal_key(key(KeyCode::Char('p')));
        let Some(PendingMutation::WritePlans(w)) = app.take_next_mutation() else {
            panic!("g p writes the slot");
        };
        assert!(w.changes.updated_plans.iter().all(|p| !p.is_active));
        assert!(
            w.changes
                .updated_plans
                .iter()
                .all(|p| p.task_ids.is_empty())
        );
        assert!(!app.chord.g);
    }

    #[test]
    fn a_key_between_g_and_p_disarms_the_swap() {
        let mut app = app_with_task();
        app.set_plans(vec![active_plan("a")], true);
        app.selected_column = 1;
        app.task_list.state.select(Some(0));
        app.handle_normal_key(key(KeyCode::Char('g')));
        app.handle_normal_key(key(KeyCode::Char('a')));
        app.handle_normal_key(key(KeyCode::Char('p')));
        // Bare `p` adds the task to the plan: membership, not the slot.
        let Some(PendingMutation::WritePlans(w)) = app.take_next_mutation() else {
            panic!("bare p writes the plan");
        };
        assert_eq!(w.changes.updated_plans[0].task_ids, vec!["t1".to_string()]);
        assert!(w.changes.updated_plans[0].is_active);
    }

    #[test]
    fn g_p_is_inert_in_trash_and_leaves_no_chord_armed() {
        let mut app = app_in_trash(vec![trashed("t1")]);
        app.set_plans(vec![active_plan("a")], true);
        app.handle_normal_key(key(KeyCode::Char('g')));
        app.handle_normal_key(key(KeyCode::Char('p')));
        assert!(app.take_next_mutation().is_none());
        assert!(!app.chord.g);
    }

    /// A claimed non-chord key (`t` = Today) after `z` disarms the fold
    /// chord, so the next `r` is the Remaining filter, not `z r`.
    #[test]
    fn a_stale_z_does_not_swallow_a_later_r() {
        let mut app = app_with_task();
        for c in ['z', 't', 'r'] {
            app.handle_key(key(KeyCode::Char(c)));
        }
        assert!(matches!(app.filters.status, TaskFilter::Remaining));
        assert_eq!(app.chord.armed_prefix(), None);
    }

    /// Same in Forecast: `z`, a claimed filter key, `r` must not toggle the
    /// projected repeats.
    #[test]
    fn a_stale_z_in_forecast_does_not_toggle_repeats() {
        let mut app = app_with_task();
        app.handle_key(key(KeyCode::Char('4')));
        let before = app.forecast.show_repeats;
        for c in ['z', 'F', 'r'] {
            app.handle_key(key(KeyCode::Char(c)));
        }
        assert_eq!(app.forecast.show_repeats, before);
        assert!(matches!(app.filters.status, TaskFilter::Remaining));
    }

    /// A claimed non-chord key after `m` disarms the mark chord, so a later
    /// `t` goes to Today instead of marking the task Today.
    #[test]
    fn a_stale_m_does_not_turn_a_later_t_into_a_mark() {
        let mut app = app_with_task();
        for c in ['m', 'v', 't'] {
            app.handle_key(key(KeyCode::Char(c)));
        }
        assert!(app.take_next_mutation().is_none(), "no mark queued");
        assert_eq!(app.chord.armed_prefix(), None);
    }

    /// The `C` chord follows the same rule: `C`, `t`, `A` is Show all.
    #[test]
    fn a_stale_cap_c_does_not_turn_a_later_a_into_create_area() {
        let mut app = app_with_task();
        for c in ['C', 't', 'A'] {
            app.handle_key(key(KeyCode::Char(c)));
        }
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(matches!(app.filters.status, TaskFilter::All));
    }
}
