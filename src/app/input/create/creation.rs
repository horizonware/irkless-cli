//! Opening and submitting the create-entity modals (task, area, project,
//! header) and the LexoRank order each new entity is given.

use chrono::Utc;
use edtui::{EditorEventHandler, EditorState};

use crate::app::{
    App, CalendarTarget, CreateEntityField, CreateEntityState, DisplayItem, InputMode,
    PendingCreateEntity, PendingMutation, TaskFormField, TaskFormState,
};
use std::collections::HashSet;

use crate::app::task_logic::has_rank;
use crate::core::rank::key::canonicalise;
use crate::core::rank::{Slot, compare_by_rank, service};
use crate::models::{Area, Task};

impl App {
    pub(crate) fn open_create_task_modal(&mut self) {
        self.build_location_items();
        self.remember_plan_for_new_tasks();
        self.input_mode = InputMode::CreateTask;
        let today = Utc::now().date_naive();
        let current_location = self.get_current_create_location();
        self.modals.task_form = Some(TaskFormState {
            active_field: TaskFormField::Title,
            title: String::new(),
            title_cursor: 0,
            tag_input: String::new(),
            tag_input_cursor: 0,
            selected_tags: Vec::new(),
            filtered_tags: self.data.tags.clone(),
            tag_select_index: 0,
            notes_state: EditorState::default(),
            notes_handler: EditorEventHandler::default(),
            defer_until: String::new(),
            defer_cursor: 0,
            due_by: String::new(),
            due_cursor: 0,
            is_flagged: false,
            is_today: false,
            location: current_location,
            gtd: None,
            calendar_date: today,
            show_calendar: false,
            calendar_target: CalendarTarget::Defer,
            show_location_picker: false,
            location_search: String::new(),
            location_filtered: (0..self.move_modal.items.len()).collect(),
            location_selected: 0,
            editing_task_id: None,
            opened: None,
            sibling_of: None,
            completion_independent: None,
            follow_up: Some(crate::app::forms::follow_up::FollowUpState::for_task(None)),
            repeat_row: crate::app::repeat::RepeatRow::default(),
        });
    }

    /// Open the create area modal (NA keybinding)
    pub(in crate::app::input) fn open_create_area_modal(&mut self) {
        // Build area options: "At top", then "After: {area_name}" for each existing area
        let sorted_areas = self.sorted_areas();
        let mut options: Vec<(String, String)> = Vec::with_capacity(sorted_areas.len() + 1);
        options.push(("__top__".to_string(), "At top".to_string()));
        for area in &sorted_areas {
            options.push((area.id.clone(), format!("After: {}", area.name)));
        }
        let default_selected = options.len().saturating_sub(1); // Default to last area
        self.modals.create_entity = Some(CreateEntityState {
            anchor: None,
            name: String::new(),
            name_cursor: 0,
            active_field: CreateEntityField::Name,
            options,
            selected_option: default_selected,
        });
        self.input_mode = InputMode::CreateArea;
    }

    /// Open the create project modal (NP keybinding)
    pub(in crate::app::input) fn open_create_project_modal(&mut self) {
        // Build area options: "No Area", then each area name
        let sorted_areas = self.sorted_areas();
        let mut options: Vec<(String, String)> = Vec::with_capacity(sorted_areas.len() + 1);
        options.push(("__none__".to_string(), "No Area".to_string()));
        for area in &sorted_areas {
            options.push((area.id.clone(), area.name.clone()));
        }
        self.modals.create_entity = Some(CreateEntityState {
            anchor: None,
            name: String::new(),
            name_cursor: 0,
            active_field: CreateEntityField::Name,
            options,
            selected_option: 0,
        });
        self.input_mode = InputMode::CreateProject;
    }

    /// Open the create-header modal. Creates a header task inserted immediately
    /// above the currently selected task, inheriting its project/area. Silently
    /// no-ops if the selection isn't a task (e.g. focus is on a date divider or
    /// the sidebar column).
    pub(in crate::app::input) fn open_create_header_modal(&mut self) {
        if self.selected_column != 1 {
            return;
        }
        // Header rows are positional dividers of the flat list; a grouped
        // list does not show them (`cli-gtd-status-grouping`).
        if self.status_grouping_active() {
            self.undo.feedback = Some("Turn status grouping off (v) to add a header".to_string());
            return;
        }
        let Some(anchor) = self.selected_task_row() else {
            return;
        };

        self.modals.create_entity = Some(CreateEntityState {
            anchor: Some(anchor.id),
            name: String::new(),
            name_cursor: 0,
            active_field: CreateEntityField::Name,
            options: Vec::new(), // unused for headers
            selected_option: 0,
        });
        self.input_mode = InputMode::CreateHeader;
    }

    /// Submit the create area/project form
    pub(in crate::app::input) fn submit_create_entity(&mut self) {
        let Some(form) = self.modals.create_entity.take() else {
            return;
        };
        if form.name.trim().is_empty() {
            // Don't create with empty name — reopen form
            self.modals.create_entity = Some(form);
            return;
        }

        // Header-task creation: compute rank between the item above and the
        // currently selected task, inherit project/area from the anchor.
        if matches!(self.input_mode, InputMode::CreateHeader) {
            let items = self.get_grouped_tasks();
            let anchor = items.iter().enumerate().find_map(|(idx, item)| match item {
                DisplayItem::Task(t) if form.anchor.as_ref() == Some(&t.id) => {
                    Some((idx, t.clone()))
                }
                _ => None,
            });
            let Some((idx, anchor)) = anchor else {
                self.modals.create_entity = Some(form);
                self.undo.feedback = Some(
                    "Not added: the task it was to go above left this list. Esc, then pick another"
                        .to_string(),
                );
                return;
            };
            if !self.ranks_ready() {
                self.input_mode = InputMode::Normal;
                return;
            }
            let header_order = self.header_order_before(&items, idx, &anchor);

            let id = uuid::Uuid::new_v4().to_string();
            self.enqueue_mutation(PendingMutation::CreateEntity(PendingCreateEntity::Header {
                id,
                title: form.name.trim().to_string(),
                order: header_order,
                project_id: anchor.project_id.clone(),
                area_id: anchor.area_id.clone(),
            }));
            self.input_mode = InputMode::Normal;
            return;
        }

        if !self.ranks_ready() {
            self.input_mode = InputMode::Normal;
            return;
        }
        let is_area = matches!(self.input_mode, InputMode::CreateArea);
        let selected = form.options.get(form.selected_option);
        let selected_id = selected.map_or("__top__", |(id, _)| id.as_str());

        let id = uuid::Uuid::new_v4().to_string();

        if is_area {
            let order = self.calculate_area_order(selected_id);
            self.enqueue_mutation(PendingMutation::CreateEntity(PendingCreateEntity::Area {
                id,
                name: form.name.trim().to_string(),
                order,
            }));
        } else {
            let area_id = if selected_id == "__none__" {
                None
            } else {
                Some(selected_id.to_string())
            };
            let order = self.calculate_project_order(area_id.as_deref());
            self.enqueue_mutation(PendingMutation::CreateEntity(
                PendingCreateEntity::Project {
                    id,
                    name: form.name.trim().to_string(),
                    order,
                    area_id,
                },
            ));
        }

        self.input_mode = InputMode::Normal;
    }

    /// Rank of a header created directly above the display row `idx`: the
    /// root slot between the nearest ranked row above and the anchor,
    /// resolved against the whole task set (a hidden task between them
    /// tightens the gap — spec scenario "Creating a header between two rows
    /// with a hidden row between them").
    fn header_order_before(&self, items: &[DisplayItem], idx: usize, anchor: &Task) -> String {
        let none = HashSet::new();
        let slot = Slot::Root {
            before_id: Self::neighbour_task_id(items, idx, -1, &none),
            after_id: has_rank(anchor).then(|| anchor.id.clone()),
        };
        service::rank_for_slot(&self.data.task_rank_rows(), &slot, &[])
    }

    /// Rank of a new area: at the top (head before the first area) or right
    /// after the chosen area, against every area.
    fn calculate_area_order(&self, after_id: &str) -> String {
        let sorted: Vec<Area> = self
            .sorted_areas()
            .into_iter()
            .filter(|a| a.order.as_deref().and_then(canonicalise).is_some())
            .collect();
        let slot = if after_id == "__top__" {
            Slot::Root {
                before_id: None,
                after_id: sorted.first().map(|a| a.id.clone()),
            }
        } else {
            match sorted.iter().position(|a| a.id == after_id) {
                Some(i) => Slot::Root {
                    before_id: Some(sorted[i].id.clone()),
                    after_id: sorted.get(i + 1).map(|a| a.id.clone()),
                },
                None => Slot::tail(),
            }
        };
        service::rank_for_slot(&self.data.area_rank_rows(), &slot, &[])
    }

    /// Rank of a new project at the end of an area's projects (or of the
    /// area-less ones): after that group's last project, resolved against
    /// the ONE project sequence across every area (C7), so it never equals a
    /// project's rank in another area.
    fn calculate_project_order(&self, area_id: Option<&str>) -> String {
        let last = self
            .data
            .projects
            .iter()
            .filter(|p| p.area_id.as_deref() == area_id)
            .filter(|p| p.order.as_deref().and_then(canonicalise).is_some())
            .max_by(|a, b| compare_by_rank(*a, *b));
        let slot = match last {
            Some(p) => Slot::Root {
                before_id: Some(p.id.clone()),
                after_id: None,
            },
            None => Slot::tail(),
        };
        service::rank_for_slot(&self.data.project_rank_rows(), &slot, &[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::rank::service::{Splay, set_splay};
    use crate::models::Project;

    fn area(id: &str, order: &str) -> Area {
        Area {
            id: id.to_string(),
            name: id.to_string(),
            order: Some(order.to_string()),
            ..Area::default()
        }
    }

    fn project(id: &str, area_id: Option<&str>, order: &str) -> Project {
        Project {
            id: id.to_string(),
            name: id.to_string(),
            area_id: area_id.map(str::to_string),
            order: Some(order.to_string()),
            ..Project::default()
        }
    }
    fn cmp(a: &str, b: &str) -> std::cmp::Ordering {
        crate::core::rank::key::compare_ranks(a, b).unwrap()
    }

    #[test]
    fn area_creation_ranks_against_every_area() {
        set_splay(Splay::Off);
        let app = App::new(
            vec![area("a1", "0|1"), area("a2", "0|9")],
            vec![],
            vec![],
            vec![],
            None,
        );

        let top = app.calculate_area_order("__top__");
        assert_eq!(top, "0|0zzzi", "head step before the first area");
        assert!(cmp(&top, "0|1").is_lt());

        assert_eq!(
            app.calculate_area_order("a1"),
            "0|5",
            "midpoint of 0|1..0|9"
        );
        assert_eq!(app.calculate_area_order("a2"), "0|9000i", "tail step");
        assert_eq!(app.calculate_area_order("missing"), "0|9000i");
    }

    /// Spec scenario "Creating a project in an area": projects are ONE
    /// sequence across areas (C7), so a project appended to one area's
    /// projects never takes another area's rank.
    #[test]
    fn project_creation_is_global_across_areas() {
        set_splay(Splay::Off);
        let app = App::new(
            vec![],
            vec![
                project("p1", Some("a1"), "0|1"),
                project("q1", Some("a2"), "0|4"),
                project("p2", Some("a1"), "0|9"),
                project("p3", None, "0|m"),
            ],
            vec![],
            vec![],
            None,
        );

        let in_a2 = app.calculate_project_order(Some("a2"));
        assert!(
            cmp(&in_a2, "0|4").is_gt() && cmp(&in_a2, "0|9").is_lt(),
            "{in_a2}"
        );
        assert_eq!(in_a2, "0|6i", "between q1 and the next project in ANY area");
        assert_eq!(
            app.calculate_project_order(Some("a1")),
            "0|fi",
            "after p2, below p3 (area-less) — one sequence"
        );
        let empty = app.calculate_project_order(Some("empty"));
        assert_eq!(
            empty, "0|m000i",
            "an empty area appends after the global last"
        );
        for p in &app.data.projects {
            for new in [&in_a2, &empty] {
                assert!(cmp(new, p.order.as_deref().unwrap()).is_ne());
            }
        }
    }

    /// Spec scenario "Creating a header between two rows with a hidden row
    /// between them".
    #[test]
    fn header_rank_is_tightened_to_a_hidden_row_between_the_visible_rows() {
        set_splay(Splay::Off);
        let task = |id: &str, extra: serde_json::Value| -> Task {
            let mut v = serde_json::json!({"id": id, "title": id});
            for (k, val) in extra.as_object().unwrap() {
                v[k] = val.clone();
            }
            serde_json::from_value(v).unwrap()
        };
        let mut app = App::new(
            vec![],
            vec![],
            vec![
                task("up", serde_json::json!({"isAnytime": true, "order": "0|a"})),
                task(
                    "hidden",
                    serde_json::json!({"isInSomedayMaybe": true, "order": "0|m"}),
                ),
                task(
                    "anchor",
                    serde_json::json!({"isAnytime": true, "order": "0|t"}),
                ),
            ],
            vec![],
            None,
        );
        app.sidebar.items = vec![crate::app::SidebarItem::Anytime];
        app.sidebar.index = 0;
        let items = app.get_grouped_tasks();
        let idx = items
            .iter()
            .position(|i| matches!(i, DisplayItem::Task(t) if t.id == "anchor"))
            .unwrap();
        let anchor = match &items[idx] {
            DisplayItem::Task(t) => t.as_ref().clone(),
            _ => unreachable!(),
        };

        let order = app.header_order_before(&items, idx, &anchor);

        assert!(
            cmp(&order, "0|a").is_gt() && cmp(&order, "0|m").is_lt(),
            "{order}"
        );
    }
}
