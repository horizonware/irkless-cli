//! Plan UI state and actions (`cli-plans` D6, D7, D10): the Today-slot
//! picker, the create popover, and the plan writes behind `p` / Backspace.
//! Every action builds whole plans with `core::plans` and queues ONE
//! [`PendingMutation::WritePlans`] — one undo entry, never a task write.
//! Keys live in `input/plans.rs`, rendering in `rendering/modals/plans.rs`.

use super::mutation_outcome::MutationContext;
use super::task_logic::plan_view::plan_label;
use super::{App, DisplayItem, InputMode, PendingMutation, PlanWrite, SidebarItem, SlotSelect};
use crate::core::commands::ChangeSet;
use crate::core::plans::{self, PlanRowSource};
use crate::models::Plan;

/// One row of the Today-slot picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PickerEntry {
    Today,
    Plan(String),
    Create,
}

/// The Today-slot picker (`InputMode::PlanPicker`).
#[derive(Debug, Clone, Default)]
pub(crate) struct PlanPickerState {
    /// The rows as they were when it was opened: they stay put.
    pub entries: Vec<PickerEntry>,
    pub selected: usize,
}

/// A field of the create popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PlanField {
    #[default]
    Name,
    IncludeDue,
    Glyph,
}

impl PlanField {
    pub(crate) const fn next(self, forward: bool) -> Self {
        match (self, forward) {
            (Self::Name, true) | (Self::Glyph, false) => Self::IncludeDue,
            (Self::IncludeDue, true) | (Self::Name, false) => Self::Glyph,
            (Self::Glyph, true) | (Self::IncludeDue, false) => Self::Name,
        }
    }
}

/// The create popover (`InputMode::PlanCreate`).
#[derive(Debug, Clone)]
pub(crate) struct PlanCreateState {
    pub name: String,
    pub include_due: bool,
    /// Stored (web) glyph name.
    pub glyph: &'static str,
    pub field: PlanField,
    pub error: Option<String>,
}

impl Default for PlanCreateState {
    fn default() -> Self {
        Self {
            name: String::new(),
            include_due: false,
            glyph: plans::DEFAULT_GLYPH,
            field: PlanField::Name,
            error: None,
        }
    }
}

impl App {
    /// Picker rows: Today, every plan in sort order, Create….
    pub(crate) fn plan_picker_entries(&self) -> Vec<PickerEntry> {
        let mut out = vec![PickerEntry::Today];
        out.extend(
            plans::sorted(&self.data.plans)
                .into_iter()
                .map(|p| PickerEntry::Plan(p.id.clone())),
        );
        out.push(PickerEntry::Create);
        out
    }

    pub(crate) fn remember_plan_for_new_tasks(&mut self) {
        self.modals.new_tasks_plan = Some(self.current_plan().map(|plan| plan.id.clone()));
    }

    /// What a handler that creates tasks may read.
    pub(crate) fn context_for_new_tasks(&self) -> MutationContext {
        let mut ctx = self.mutation_context();
        if let Some(plan_id) = &self.modals.new_tasks_plan {
            let mut plans = self.data.plans.iter();
            ctx.current_plan = plans
                .find(|plan| Some(&plan.id) == plan_id.as_ref())
                .cloned();
        }
        ctx
    }

    /// Whether `entry` is what the Today slot holds now (the `●` mark).
    pub(crate) fn picker_entry_is_current(&self, entry: &PickerEntry) -> bool {
        match (entry, self.slot_plan()) {
            (PickerEntry::Today, None) => true,
            (PickerEntry::Plan(id), Some(p)) => p.id == *id,
            _ => false,
        }
    }

    /// Return on the Today-slot row: open the picker, on its current entry.
    /// `false` (nothing opened) when the server has no plans (D1).
    pub(crate) fn open_plan_picker(&mut self) -> bool {
        if !self.data.plans_enabled {
            return false;
        }
        let entries = self.plan_picker_entries();
        let selected = entries
            .iter()
            .position(|e| self.picker_entry_is_current(e))
            .unwrap_or(0);
        self.modals.plan_picker = Some(PlanPickerState { entries, selected });
        self.input_mode = InputMode::PlanPicker;
        true
    }

    /// Choose a picker row: close first, then write (D7). The current entry
    /// writes nothing.
    pub(crate) fn choose_plan_entry(&mut self, entry: &PickerEntry) {
        self.modals.plan_picker = None;
        self.input_mode = InputMode::Normal;
        if *entry == PickerEntry::Create {
            self.modals.plan_create = Some(PlanCreateState::default());
            self.input_mode = InputMode::PlanCreate;
            return;
        }
        self.select_slot(entry, true);
    }

    /// Put `entry` (Today or a plan) in the Today slot: one slot write, with
    /// an undo entry only when `record_undo`. The current entry writes nothing.
    fn select_slot(&mut self, entry: &PickerEntry, record_undo: bool) {
        let (target, label) = match entry {
            PickerEntry::Create => return,
            PickerEntry::Today => (None, "Today".to_string()),
            PickerEntry::Plan(id) => match self.data.plans.iter().find(|p| p.id == *id) {
                Some(p) => (Some(id.clone()), p.name.clone()),
                None => {
                    self.undo.feedback = Some("That plan was deleted elsewhere".to_string());
                    return;
                }
            },
        };
        let changes = plans::select(&self.data.plans, target.as_deref());
        if changes.is_empty() {
            return;
        }
        self.enqueue_mutation(PendingMutation::WritePlans(PlanWrite {
            label: "Choose Today slot".to_string(),
            changes,
            feedback: Some(format!("{label} fills the Today slot")),
            record_undo,
            select: Some(SlotSelect { plan_id: target }),
        }));
    }

    /// `g p` (`plans-slot-toggle`; web: double-click the Today row): a plan
    /// in the slot → Today; Today → the last plan the slot held on this
    /// device. The picker's slot write minus the undo entry, then the slot row. A swap
    /// that can't happen writes nothing and says why; a remembered plan that
    /// no longer resolves is dropped.
    pub(crate) fn toggle_today_slot(&mut self) {
        if !self.data.plans_enabled {
            self.undo.feedback = Some("Plans aren't available here".to_string());
            return;
        }
        let target = if self.slot_plan().is_some() {
            PickerEntry::Today
        } else {
            let last = self.sidebar.last_slot_plan.clone();
            match last {
                Some(id) if self.data.plans.iter().any(|p| p.id == id) => PickerEntry::Plan(id),
                stale => {
                    if stale.is_some() {
                        self.sidebar.last_slot_plan = None;
                        self.save_workspace();
                    }
                    self.undo.feedback =
                        Some("No plan to swap to — Return on Today picks one".to_string());
                    return;
                }
            }
        };
        // No undo entry (web records none): replaying a swap's older plan
        // snapshot would drop members added since.
        self.select_slot(&target, false);
        self.goto_gtd_view(&SidebarItem::Today);
    }

    /// Record the plan the slot shows now (picker, create, swap, undo, or a
    /// selection synced from another device) as the `g p` target. Today in
    /// the slot, or plans off, forgets nothing.
    pub(crate) fn remember_slot_plan(&mut self) {
        let Some(id) = self.slot_plan().map(|p| p.id.clone()) else {
            return;
        };
        if self.sidebar.last_slot_plan.as_deref() != Some(id.as_str()) {
            self.sidebar.last_slot_plan = Some(id);
            self.save_workspace();
        }
    }

    /// Save the create popover; a blank name keeps it open and says so.
    pub(crate) fn save_plan_create(&mut self) {
        let Some(state) = self.modals.plan_create.as_mut() else {
            return;
        };
        let name = state.name.trim().to_string();
        if name.is_empty() {
            state.error = Some("Name is required".to_string());
            state.field = PlanField::Name;
            return;
        }
        let (glyph, include_due) = (state.glyph, state.include_due);
        self.modals.plan_create = None;
        self.input_mode = InputMode::Normal;
        let now = chrono::Utc::now().to_rfc3339();
        let id = uuid::Uuid::new_v4().to_string();
        let changes = plans::create(&self.data.plans, id, &name, glyph, include_due, &now);
        self.write_plans("Create plan", changes, format!("Created plan {name}"));
    }

    /// `p` on a task row (D6): add it to the slot's plan, or — Today in the
    /// slot / no plans on the server — exactly `m t`.
    pub(crate) fn add_selected_task_to_slot(&mut self) {
        let Some(plan) = self.slot_plan().cloned() else {
            self.dispatch_mark(crate::core::commands::GtdFlag::Today);
            return;
        };
        let Some(task) = self.selected_task_row() else {
            return;
        };
        match plans::add_task(&plan, &task.id) {
            Some(next) => {
                self.write_one_plan("Add to plan", next, format!("Added task to {}", plan.name));
            }
            None => {
                self.undo.feedback = Some(format!("{} is already in {}", task.title, plan.name));
            }
        }
    }

    /// `p` on a sidebar project (D10): add the project to the slot's plan.
    pub(crate) fn add_sidebar_project_to_slot(&mut self, project_id: &str) {
        let Some(plan) = self.slot_plan().cloned() else {
            self.undo.feedback = Some("Today holds the slot — no plan to add to".to_string());
            return;
        };
        let name = self
            .data
            .projects
            .iter()
            .find(|p| p.id == project_id)
            .map_or_else(String::new, |p| p.name.clone());
        match plans::add_project(&plan, project_id) {
            Some(next) => self.write_one_plan(
                "Add project to plan",
                next,
                format!("Added project to {}", plan.name),
            ),
            None => self.undo.feedback = Some(format!("{name} is already in {}", plan.name)),
        }
    }

    /// Backspace in a plan view (D6): remove a stored member; any other row
    /// stays put and the status line says why. Never trashes.
    pub(crate) fn remove_selected_from_plan(&mut self, plan: &Plan) {
        let Some(task) = self.selected_task_row() else {
            return;
        };
        if task.is_context_parent {
            self.undo.feedback = Some("Shown for its subtask — not a plan member".to_string());
            return;
        }
        match plans::row_source(plan, &task) {
            PlanRowSource::Member => {
                if let Some(next) = plans::remove_task(plan, &task.id) {
                    self.write_one_plan(
                        "Remove from plan",
                        next,
                        format!("Removed task from {}", plan.name),
                    );
                }
            }
            PlanRowSource::MemberProject(pid) => {
                let project = self
                    .data
                    .projects
                    .iter()
                    .find(|p| p.id == pid)
                    .map_or("its project", |p| p.name.as_str());
                self.undo.feedback = Some(format!("Listed via {project} — not a plan member"));
            }
            PlanRowSource::Due => {
                self.undo.feedback = Some("Listed via Due — not a plan member".to_string());
            }
        }
    }

    /// The task under the task-pane cursor (context parents included).
    pub(crate) fn selected_task_row(&self) -> Option<crate::models::Task> {
        if self.selected_column != 1 {
            return None;
        }
        let i = self.task_list.state.selected()?;
        match self.get_grouped_tasks().get(i) {
            Some(DisplayItem::Task(task)) => Some((**task).clone()),
            _ => None,
        }
    }

    /// Whether the sidebar cursor is on the Today slot row (Today or a plan).
    pub(crate) fn sidebar_on_today_slot(&self) -> bool {
        self.selected_column == 0
            && matches!(
                self.sidebar.items.get(self.sidebar.index),
                Some(SidebarItem::Today | SidebarItem::Plan(_))
            )
    }

    fn write_one_plan(&mut self, label: &str, plan: Plan, feedback: String) {
        let changes = ChangeSet {
            updated_plans: vec![plan],
            ..ChangeSet::default()
        };
        self.write_plans(label, changes, feedback);
    }

    fn write_plans(&mut self, label: &str, changes: ChangeSet, feedback: String) {
        self.enqueue_mutation(PendingMutation::WritePlans(PlanWrite {
            label: label.to_string(),
            changes,
            feedback: Some(feedback),
            record_undo: true,
            select: None,
        }));
    }

    /// Picker label for an entry.
    pub(crate) fn picker_entry_label(&self, entry: &PickerEntry) -> String {
        match entry {
            PickerEntry::Today => crate::app::display::glyphs::gtd_box_label_with_glyph(
                crate::core::gtd::GtdBox::Today,
            ),
            PickerEntry::Plan(id) => self
                .data
                .plans
                .iter()
                .find(|p| p.id == *id)
                .map_or_else(|| "(deleted elsewhere)".to_string(), plan_label),
            PickerEntry::Create => "+ Create plan…".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::{App, PendingMutation, SidebarItem, SidebarView};
    use crate::core::workspace::WorkspaceData;
    use crate::models::Plan;

    fn plan(id: &str, active: bool) -> Plan {
        Plan {
            id: id.into(),
            name: id.into(),
            is_active: active,
            sort_order: i64::from(id.as_bytes()[0]),
            ..Plan::default()
        }
    }

    /// Lists view on Inbox, plans loaded the way the event loop does it.
    fn app(plans: Vec<Plan>, enabled: bool) -> App {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.sidebar.view = SidebarView::Lists;
        app.rebuild_sidebar();
        app.sidebar.index = 0;
        app.selected_column = 0;
        app.set_plans(plans, enabled);
        app
    }

    /// Land the queued plan write the way a sync pull would hand it back.
    fn land(app: &mut App) {
        let Some(PendingMutation::WritePlans(w)) = app.take_next_mutation() else {
            panic!("expected a plan write");
        };
        let mut plans = app.data.plans.clone();
        for next in w.changes.updated_plans {
            match plans.iter_mut().find(|p| p.id == next.id) {
                Some(slot) => *slot = next,
                None => plans.push(next),
            }
        }
        app.set_plans(plans, true);
    }

    fn slot_id(app: &App) -> Option<String> {
        app.slot_plan().map(|p| p.id.clone())
    }

    #[test]
    fn a_plan_in_the_slot_swaps_to_today_and_back() {
        let mut app = app(vec![plan("a", true), plan("b", false)], true);
        app.toggle_today_slot();
        land(&mut app);
        assert_eq!(slot_id(&app), None, "Today holds the slot");
        assert_eq!(app.sidebar.last_slot_plan.as_deref(), Some("a"));

        app.toggle_today_slot();
        land(&mut app);
        assert_eq!(slot_id(&app).as_deref(), Some("a"), "back to the last plan");
    }

    #[test]
    fn the_swap_goes_to_the_slot_row() {
        let mut app = app(vec![plan("a", true)], true);
        assert!(matches!(
            app.sidebar.items.get(app.sidebar.index),
            Some(SidebarItem::Inbox)
        ));
        app.toggle_today_slot();
        assert!(matches!(
            app.sidebar.items.get(app.sidebar.index),
            Some(SidebarItem::Today | SidebarItem::Plan(_))
        ));
        assert_eq!(app.selected_column, 1);
    }

    #[test]
    fn a_plan_active_at_startup_or_synced_in_is_remembered() {
        let mut app = app(vec![plan("a", true), plan("b", false)], true);
        assert_eq!(app.sidebar.last_slot_plan.as_deref(), Some("a"));
        // Another device picks b: the next pull records it.
        app.set_plans(vec![plan("a", false), plan("b", true)], true);
        assert_eq!(app.sidebar.last_slot_plan.as_deref(), Some("b"));
        // Today on the server forgets nothing.
        app.set_plans(vec![plan("a", false), plan("b", false)], true);
        assert_eq!(app.sidebar.last_slot_plan.as_deref(), Some("b"));
    }

    #[test]
    fn a_landed_plan_write_is_remembered() {
        let mut app = app(vec![plan("a", false)], true);
        assert_eq!(app.sidebar.last_slot_plan, None);
        app.apply_workspace(WorkspaceData {
            plans: vec![plan("a", true)],
            ..WorkspaceData::default()
        });
        assert_eq!(app.sidebar.last_slot_plan.as_deref(), Some("a"));
    }

    #[test]
    fn today_with_no_last_plan_writes_nothing_and_says_why() {
        let mut app = app(vec![plan("a", false)], true);
        app.toggle_today_slot();
        assert!(app.take_next_mutation().is_none());
        assert!(
            app.undo
                .feedback
                .as_deref()
                .is_some_and(|f| f.contains("No plan"))
        );
    }

    #[test]
    fn a_last_plan_deleted_elsewhere_is_dropped() {
        let mut app = app(vec![plan("a", false)], true);
        app.sidebar.last_slot_plan = Some("gone".into());
        app.toggle_today_slot();
        assert!(app.take_next_mutation().is_none());
        assert_eq!(app.sidebar.last_slot_plan, None);
        assert!(app.undo.feedback.is_some());
    }

    #[test]
    fn plans_disabled_writes_nothing_and_keeps_the_memory() {
        let mut app = app(vec![plan("a", true)], false);
        app.sidebar.last_slot_plan = Some("a".into());
        app.toggle_today_slot();
        assert!(app.take_next_mutation().is_none());
        assert_eq!(app.sidebar.last_slot_plan.as_deref(), Some("a"));
        assert!(app.undo.feedback.is_some());
    }

    #[test]
    fn outside_the_lists_sidebar_the_swap_writes_but_stays_put() {
        // No Today row to land on (like `P` / `t`): the write's status line
        // says what happened.
        let mut app = app(vec![plan("a", true)], true);
        app.sidebar.view = SidebarView::Tags;
        app.rebuild_sidebar();
        app.selected_column = 0;
        let index = app.sidebar.index;
        app.toggle_today_slot();
        let Some(PendingMutation::WritePlans(w)) = app.take_next_mutation() else {
            panic!("expected a plan write");
        };
        assert_eq!(w.feedback.as_deref(), Some("Today fills the Today slot"));
        assert_eq!(app.sidebar.view, SidebarView::Tags);
        assert_eq!((app.sidebar.index, app.selected_column), (index, 0));
    }
}
