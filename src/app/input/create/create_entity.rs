//! Create-area / create-project / create-header modal key handler
//! (`InputMode::CreateArea | CreateProject | CreateHeader`).

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::display::text_cursor::{
    delete_char_before, floor_char_boundary, next_char_boundary, prev_char_boundary,
};
use crate::app::{App, CreateEntityField, InputMode};

impl App {
    pub(in crate::app::input) fn handle_create_entity_key(&mut self, key: KeyEvent) {
        {
            if let Some(ref mut form) = self.modals.create_entity {
                // Headers have only a Name field.
                let is_header = matches!(self.input_mode, InputMode::CreateHeader);
                // Ctrl+S or Enter to save. Headers have only a Name field,
                // so Enter submits directly from the name field.
                if (key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('s'))
                    || (key.code == KeyCode::Enter
                        && form.active_field == CreateEntityField::Position)
                    || (key.code == KeyCode::Enter && is_header)
                {
                    self.submit_create_entity();
                    return;
                }
                match key.code {
                    KeyCode::Esc => {
                        self.modals.create_entity = None;
                        self.input_mode = InputMode::Normal;
                    }
                    KeyCode::Tab | KeyCode::BackTab if !is_header => {
                        form.active_field = match form.active_field {
                            CreateEntityField::Name => CreateEntityField::Position,
                            CreateEntityField::Position => CreateEntityField::Name,
                        };
                    }
                    KeyCode::Up if !is_header => {
                        if form.active_field == CreateEntityField::Position
                            && form.selected_option > 0
                        {
                            form.selected_option -= 1;
                        }
                    }
                    KeyCode::Down if !is_header => {
                        if form.active_field == CreateEntityField::Position
                            && form.selected_option < form.options.len().saturating_sub(1)
                        {
                            form.selected_option += 1;
                        }
                    }
                    KeyCode::Char('j')
                        if !is_header && form.active_field == CreateEntityField::Position =>
                    {
                        if form.selected_option < form.options.len().saturating_sub(1) {
                            form.selected_option += 1;
                        }
                    }
                    KeyCode::Char('k')
                        if !is_header && form.active_field == CreateEntityField::Position =>
                    {
                        if form.selected_option > 0 {
                            form.selected_option -= 1;
                        }
                    }
                    KeyCode::Enter if !is_header => {
                        // Enter on Name field moves to Position (area/project flows only;
                        // header flow submits directly from the name field, handled above).
                        if form.active_field == CreateEntityField::Name {
                            form.active_field = CreateEntityField::Position;
                        }
                    }
                    KeyCode::Char(c) => {
                        if form.active_field == CreateEntityField::Name {
                            // Byte cursor on a char boundary (`text_cursor`).
                            let at = floor_char_boundary(&form.name, form.name_cursor);
                            form.name.insert(at, c);
                            form.name_cursor = at + c.len_utf8();
                        }
                    }
                    KeyCode::Backspace => {
                        if form.active_field == CreateEntityField::Name && form.name_cursor > 0 {
                            let at = floor_char_boundary(&form.name, form.name_cursor);
                            form.name_cursor = delete_char_before(&mut form.name, at);
                        }
                    }
                    KeyCode::Left => {
                        if form.active_field == CreateEntityField::Name {
                            form.name_cursor = prev_char_boundary(&form.name, form.name_cursor);
                        }
                    }
                    KeyCode::Right => {
                        if form.active_field == CreateEntityField::Name {
                            form.name_cursor = next_char_boundary(&form.name, form.name_cursor);
                        }
                    }
                    KeyCode::Home => {
                        if form.active_field == CreateEntityField::Name {
                            form.name_cursor = 0;
                        }
                    }
                    KeyCode::End => {
                        if form.active_field == CreateEntityField::Name {
                            form.name_cursor = form.name.len();
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, CreateEntityField, CreateEntityState, InputMode, PendingMutation};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::CONTROL)
    }

    fn create_area_app() -> App {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.input_mode = InputMode::CreateArea;
        app.modals.create_entity = Some(CreateEntityState {
            anchor: None,
            name: String::new(),
            name_cursor: 0,
            active_field: CreateEntityField::Name,
            options: vec![
                ("__top__".to_string(), "At top".to_string()),
                ("a1".to_string(), "After A1".to_string()),
            ],
            selected_option: 0,
        });
        app
    }

    #[test]
    fn esc_cancels_and_clears_form() {
        let mut app = create_area_app();
        app.handle_create_entity_key(key(KeyCode::Esc));
        assert!(app.modals.create_entity.is_none());
        assert!(matches!(app.input_mode, InputMode::Normal));
    }

    #[test]
    fn empty_name_blocks_submission() {
        // Ctrl+S submits; name is empty so the form re-opens and no mutation
        // is queued.
        let mut app = create_area_app();
        app.handle_create_entity_key(ctrl(KeyCode::Char('s')));
        assert!(app.modals.create_entity.is_some(), "form reopens");
        assert!(!app.has_pending_mutations());
    }

    #[test]
    fn ctrl_s_with_name_submits_create_area_mutation() {
        let mut app = create_area_app();
        app.handle_create_entity_key(key(KeyCode::Char('M')));
        app.handle_create_entity_key(key(KeyCode::Char('y')));

        app.handle_create_entity_key(ctrl(KeyCode::Char('s')));

        assert!(matches!(app.input_mode, InputMode::Normal));
        let m = app.take_next_mutation().expect("CreateEntity queued");
        assert!(matches!(m, PendingMutation::CreateEntity(_)));
    }

    #[test]
    fn tab_cycles_between_name_and_position_fields() {
        let mut app = create_area_app();
        assert!(matches!(
            app.modals.create_entity.as_ref().unwrap().active_field,
            CreateEntityField::Name
        ));

        app.handle_create_entity_key(key(KeyCode::Tab));
        assert!(matches!(
            app.modals.create_entity.as_ref().unwrap().active_field,
            CreateEntityField::Position
        ));

        app.handle_create_entity_key(key(KeyCode::Tab));
        assert!(matches!(
            app.modals.create_entity.as_ref().unwrap().active_field,
            CreateEntityField::Name
        ));
    }
}
