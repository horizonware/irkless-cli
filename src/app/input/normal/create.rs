//! Task creation: quick add (`Ctrl+N`), single-line capture (`n`), the full
//! task form (`N`), the create-chord prefix (`C`) and the inline `+` add row.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{App, InputMode, QuickAddField, QuickAddState, SidebarView};

impl App {
    /// Task-creation keys: `Ctrl+N`, `n`, `N`, the `C` chord prefix and `+`.
    ///
    /// Returns `true` when the key was consumed.
    pub(super) fn handle_create_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.open_quick_add();
            }
            KeyCode::Char('n') => {
                self.open_capture();
            }
            KeyCode::Char('N') => {
                self.open_create_task_modal();
            }
            // `C` `C`: convert a task to a project or a project to a task.
            KeyCode::Char('C') if self.chord.c => {
                self.chord.c = false;
                self.start_conversion();
            }
            // `C` `T`: new tag (parent = the selected tag in the Tags view).
            KeyCode::Char('T') if self.chord.c => {
                self.chord.c = false;
                self.open_create_tag_form();
            }
            KeyCode::Char('C') => {
                // C prefix for create shortcuts: CA = area, CP = project
                self.chord.clear();
                self.chord.c = true;
            }
            KeyCode::Char('+') => {
                // Create a Collection (Collections view only).
                if self.sidebar.view == SidebarView::Collections {
                    self.open_collection_create_form();
                }
            }
            _ => return false,
        }
        true
    }

    /// Open the Quick Add modal (multi-line task capture) empty, in the
    /// current create location. `Ctrl+N`, and a paste in Normal mode.
    pub(in crate::app::input) fn open_quick_add(&mut self) {
        self.build_location_items();
        self.remember_plan_for_new_tasks();
        let current_location = self.get_current_create_location();
        self.modals.quick_add = Some(QuickAddState {
            lines: vec![String::new()],
            cursor_line: 0,
            cursor_col: 0,
            location: current_location,
            active_field: QuickAddField::Text,
            show_location_picker: false,
            location_search: String::new(),
            location_filtered: (0..self.move_modal.items.len()).collect(),
            location_selected: 0,
        });
        self.input_mode = InputMode::QuickAdd;
    }
}
