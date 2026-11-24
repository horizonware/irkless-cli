//! Keys of the Today-slot picker and the create-plan popover (`cli-plans`
//! D7), plus the Normal-mode plan keys (D6/D10): Return on the slot row,
//! `p`, `P`, and Backspace in a plan view.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::plans::PlanField;
use crate::app::{App, InputMode, SidebarItem};
use crate::core::plans;

impl App {
    pub(in crate::app::input) fn handle_plan_picker_key(&mut self, key: KeyEvent) {
        let entries = self.plan_picker_entries();
        let Some(picker) = self.modals.plan_picker.as_mut() else {
            self.input_mode = InputMode::Normal;
            return;
        };
        let last = entries.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc => {
                self.modals.plan_picker = None;
                self.input_mode = InputMode::Normal;
            }
            KeyCode::Char('j') | KeyCode::Down => picker.selected = (picker.selected + 1).min(last),
            KeyCode::Char('k') | KeyCode::Up => picker.selected = picker.selected.saturating_sub(1),
            KeyCode::Enter => {
                if let Some(entry) = entries.get(picker.selected).cloned() {
                    self.choose_plan_entry(&entry);
                }
            }
            _ => {}
        }
    }

    pub(in crate::app::input) fn handle_plan_create_key(&mut self, key: KeyEvent) {
        let Some(state) = self.modals.plan_create.as_mut() else {
            self.input_mode = InputMode::Normal;
            return;
        };
        match key.code {
            KeyCode::Esc => {
                self.modals.plan_create = None;
                self.input_mode = InputMode::Normal;
            }
            KeyCode::Enter => self.save_plan_create(),
            KeyCode::Tab => state.field = state.field.next(true),
            KeyCode::BackTab => state.field = state.field.next(false),
            KeyCode::Left if state.field == PlanField::Glyph => {
                state.glyph = plans::cycle_glyph(state.glyph, -1);
            }
            KeyCode::Right if state.field == PlanField::Glyph => {
                state.glyph = plans::cycle_glyph(state.glyph, 1);
            }
            KeyCode::Char(' ') if state.field == PlanField::IncludeDue => {
                state.include_due = !state.include_due;
            }
            KeyCode::Backspace if state.field == PlanField::Name => {
                state.name.pop();
                state.error = None;
            }
            KeyCode::Char(c)
                if state.field == PlanField::Name
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                state.name.push(c);
                state.error = None;
            }
            _ => {}
        }
    }

    /// Normal-mode plan keys. Runs before the generic task keys so Return on
    /// the slot row and Backspace in a plan view take their plan meaning.
    pub(in crate::app::input) fn handle_plan_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Enter if self.sidebar_on_today_slot() => self.open_plan_picker(),
            KeyCode::Char('p') => {
                if self.selected_column == 0 {
                    if let Some(SidebarItem::Project(id)) =
                        self.sidebar.items.get(self.sidebar.index).cloned()
                    {
                        self.add_sidebar_project_to_slot(&id);
                    }
                } else {
                    self.add_selected_task_to_slot();
                }
                true
            }
            KeyCode::Char('P') => {
                self.goto_gtd_view(&SidebarItem::Today);
                true
            }
            KeyCode::Backspace if self.selected_column == 1 => match self.current_plan().cloned() {
                Some(plan) => {
                    self.remove_selected_from_plan(&plan);
                    true
                }
                None => false,
            },
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, InputMode, PendingMutation, SidebarItem, SidebarView};
    use crate::core::commands::GtdFlag;
    use crate::core::plans;
    use crate::models::{Plan, Project, Task};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn task(id: &str, extra: serde_json::Value) -> Task {
        let mut v = serde_json::json!({"id": id, "title": id, "order": "0|a"});
        for (k, val) in extra.as_object().unwrap() {
            v[k] = val.clone();
        }
        serde_json::from_value(v).unwrap()
    }

    fn plan(id: &str, active: bool, members: &[&str]) -> Plan {
        Plan {
            id: id.into(),
            name: id.into(),
            is_active: active,
            sort_order: i64::from(id.as_bytes()[0]),
            task_ids: members.iter().map(|s| (*s).to_string()).collect(),
            ..Plan::default()
        }
    }

    /// Lists view, sidebar cursor on the Today slot.
    fn app(plans: Vec<Plan>, enabled: bool, tasks: Vec<Task>) -> App {
        let mut app = App::new(
            vec![],
            vec![Project {
                id: "roof".into(),
                name: "Roof".into(),
                ..Project::default()
            }],
            tasks,
            vec![],
            None,
        );
        app.set_plans(plans, enabled);
        app.sidebar.view = SidebarView::Lists;
        app.rebuild_sidebar();
        app.sidebar.index = 2;
        app.selected_column = 0;
        app
    }

    fn written(app: &mut App) -> crate::app::PlanWrite {
        match app.take_next_mutation() {
            Some(PendingMutation::WritePlans(w)) => w,
            _ => panic!("expected a WritePlans mutation"),
        }
    }

    /// Focus the task pane on the row with `id`.
    fn select_task(app: &mut App, id: &str) {
        app.selected_column = 1;
        let i = app
            .get_grouped_tasks()
            .iter()
            .position(|d| matches!(d, crate::app::DisplayItem::Task(t) if t.id == id))
            .expect("row shown");
        app.task_list.state.select(Some(i));
    }

    #[test]
    fn return_on_the_slot_opens_the_picker_on_the_current_entry() {
        let mut app = app(
            vec![plan("a", false, &[]), plan("b", true, &[])],
            true,
            vec![],
        );
        app.handle_key(key(KeyCode::Enter));
        assert!(matches!(app.input_mode, InputMode::PlanPicker));
        let entries = app.plan_picker_entries();
        let at = app.modals.plan_picker.as_ref().unwrap().selected;
        assert_eq!(
            entries[at],
            crate::app::plans::PickerEntry::Plan("b".into())
        );
        assert_eq!(entries.len(), 4, "Today, a, b, Create");
    }

    #[test]
    fn choosing_a_plan_writes_both_flags_and_esc_writes_nothing() {
        let mut app = app(
            vec![plan("a", false, &[]), plan("b", true, &[])],
            true,
            vec![],
        );
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Esc));
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(app.take_next_mutation().is_none());

        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Char('k'))); // b → a
        app.handle_key(key(KeyCode::Enter));
        let w = written(&mut app);
        let flags: Vec<(String, bool)> = w
            .changes
            .updated_plans
            .iter()
            .map(|p| (p.id.clone(), p.is_active))
            .collect();
        assert_eq!(flags, vec![("a".into(), true), ("b".into(), false)]);
        assert!(app.modals.plan_picker.is_none());
    }

    #[test]
    fn choosing_today_clears_the_active_plan() {
        let mut app = app(vec![plan("b", true, &[])], true, vec![]);
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Char('k'))); // → Today
        app.handle_key(key(KeyCode::Enter));
        let w = written(&mut app);
        assert!(!w.changes.updated_plans[0].is_active);
    }

    #[test]
    fn create_refuses_a_blank_name_then_saves_an_active_plan() {
        let mut app = app(vec![plan("a", true, &[])], true, vec![]);
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Char('j')));
        app.handle_key(key(KeyCode::Char('j'))); // Create…
        app.handle_key(key(KeyCode::Enter));
        assert!(matches!(app.input_mode, InputMode::PlanCreate));

        app.handle_key(key(KeyCode::Enter));
        let state = app.modals.plan_create.as_ref().expect("still open");
        assert_eq!(state.error.as_deref(), Some("Name is required"));
        assert!(app.take_next_mutation().is_none());

        for c in "Weekend".chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Char(' '))); // include due on
        app.handle_key(key(KeyCode::Tab));
        for _ in 0..4 {
            app.handle_key(key(KeyCode::Right)); // sun → coffee
        }
        app.handle_key(key(KeyCode::Enter));
        let w = written(&mut app);
        let new = &w.changes.added_plans[0];
        assert_eq!(new.name, "Weekend");
        assert_eq!(new.glyph.as_deref(), Some("coffee"));
        assert!(plans::include_due(new) && new.is_active);
        assert_eq!(w.changes.updated_plans[0].id, "a", "previous slot cleared");
        assert!(matches!(app.input_mode, InputMode::Normal));
    }

    #[test]
    fn without_plans_on_the_server_return_opens_nothing_and_p_is_m_t() {
        let mut app = app(
            vec![plan("a", true, &[])],
            false,
            vec![task("t1", serde_json::json!({"isInToday": true}))],
        );
        assert_eq!(app.sidebar.items[2], SidebarItem::Today);
        app.handle_key(key(KeyCode::Enter));
        assert!(!matches!(app.input_mode, InputMode::PlanPicker));

        select_task(&mut app, "t1");
        app.handle_key(key(KeyCode::Char('p')));
        assert!(matches!(
            app.take_next_mutation(),
            Some(PendingMutation::SetGtdFlag(id, GtdFlag::Today)) if id == "t1"
        ));
    }

    #[test]
    fn p_adds_the_task_to_the_slot_plan_once() {
        let mut app = app(
            vec![plan("w", true, &["m"])],
            true,
            vec![task("m", serde_json::json!({}))],
        );
        app.data
            .tasks
            .push(task("t2", serde_json::json!({"isInInbox": true})));
        app.sidebar.index = 0; // Inbox
        select_task(&mut app, "t2");
        app.handle_key(key(KeyCode::Char('p')));
        let w = written(&mut app);
        assert_eq!(w.changes.updated_plans[0].task_ids, vec!["m", "t2"]);
        assert_eq!(w.feedback.as_deref(), Some("Added task to w"));
        assert!(w.changes.updated_tasks.is_empty());

        app.sidebar.index = 2; // the plan view
        select_task(&mut app, "m");
        app.handle_key(key(KeyCode::Char('p')));
        assert!(app.take_next_mutation().is_none());
        assert_eq!(app.undo.feedback.as_deref(), Some("m is already in w"));
    }

    #[test]
    fn p_on_a_sidebar_project_adds_it_and_capital_p_goes_to_the_slot() {
        let mut app = app(vec![plan("w", true, &[])], true, vec![]);
        app.sidebar.index = app
            .sidebar
            .items
            .iter()
            .position(|i| *i == SidebarItem::Project("roof".into()))
            .unwrap();
        app.handle_key(key(KeyCode::Char('p')));
        let w = written(&mut app);
        assert_eq!(w.changes.updated_plans[0].project_ids, vec!["roof"]);
        assert_eq!(w.feedback.as_deref(), Some("Added project to w"));

        app.handle_key(key(KeyCode::Char('P')));
        assert_eq!(
            app.sidebar.items[app.sidebar.index],
            SidebarItem::Plan("w".into())
        );
    }

    #[test]
    fn backspace_in_a_plan_view_removes_members_and_explains_due_rows() {
        let mut p = plan("w", true, &["m"]);
        p.options = Some(serde_json::json!({"includeDue": true}));
        let mut app = app(
            vec![p],
            true,
            vec![
                task("m", serde_json::json!({"isInInbox": true})),
                task(
                    "late",
                    serde_json::json!({"isInInbox": true, "dueDate": "2020-01-01"}),
                ),
            ],
        );
        select_task(&mut app, "late");
        app.handle_key(key(KeyCode::Backspace));
        assert!(app.take_next_mutation().is_none(), "never trashed");
        assert_eq!(
            app.undo.feedback.as_deref(),
            Some("Listed via Due — not a plan member")
        );

        select_task(&mut app, "m");
        app.handle_key(key(KeyCode::Backspace));
        let w = written(&mut app);
        assert!(w.changes.updated_plans[0].task_ids.is_empty());
        assert_eq!(w.feedback.as_deref(), Some("Removed task from w"));
    }
}
