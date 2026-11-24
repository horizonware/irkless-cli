//! Plan UI state and actions (`cli-plans` D6, D7, D10): the Today-slot
//! picker, the create popover, and the plan writes behind `p` / Backspace.
//! Every action builds whole plans with `core::plans` and queues ONE
//! [`PendingMutation::WritePlans`] — one undo entry, never a task write.
//! Keys live in `input/plans.rs`, rendering in `rendering/modals/plans.rs`.

use super::task_logic::plan_view::plan_label;
use super::{App, DisplayItem, InputMode, PendingMutation, PlanWrite, SidebarItem};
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
        self.modals.plan_picker = Some(PlanPickerState { selected });
        self.input_mode = InputMode::PlanPicker;
        true
    }

    /// Choose a picker row: close first, then write (D7). The current entry
    /// writes nothing.
    pub(crate) fn choose_plan_entry(&mut self, entry: &PickerEntry) {
        self.modals.plan_picker = None;
        self.input_mode = InputMode::Normal;
        let (target, label) = match entry {
            PickerEntry::Create => {
                self.modals.plan_create = Some(PlanCreateState::default());
                self.input_mode = InputMode::PlanCreate;
                return;
            }
            PickerEntry::Today => (None, "Today".to_string()),
            PickerEntry::Plan(id) => match self.data.plans.iter().find(|p| p.id == *id) {
                Some(p) => (Some(id.as_str()), p.name.clone()),
                None => return,
            },
        };
        let changes = plans::select(&self.data.plans, target);
        if changes.is_empty() {
            return;
        }
        self.write_plans(
            "Choose Today slot",
            changes,
            format!("{label} fills the Today slot"),
        );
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
                .map(plan_label)
                .unwrap_or_default(),
            PickerEntry::Create => "+ Create plan…".to_string(),
        }
    }
}
