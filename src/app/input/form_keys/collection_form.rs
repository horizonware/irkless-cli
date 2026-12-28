//! Collection create/edit modal key handler (`InputMode::CollectionForm`).
//! Maps keys onto the pure transitions in `app::collection_form`; the rule
//! picker sub-flow (field → operator/compact → value) runs while
//! `form.picker` is `Some`.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::display::text_cursor::{
    delete_char_before, next_char_boundary, prev_char_boundary,
};
use crate::app::forms::sent::SentForm;
use crate::app::{App, CollectionFormFocus, InputMode, PendingMutation, PickerStage};

impl App {
    pub(in crate::app::input) fn handle_collection_form_key(&mut self, key: KeyEvent) {
        if self.modals.collection_form.is_none() {
            return;
        }

        // Ctrl+S saves from anywhere (picker included — it abandons the draft).
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('s') {
            self.submit_collection_form();
            return;
        }

        if self
            .modals
            .collection_form
            .as_ref()
            .is_some_and(|f| f.picker.is_some())
        {
            self.handle_collection_picker_key(key);
            return;
        }

        let Some(form) = self.modals.collection_form.as_mut() else {
            return;
        };
        let focus = form.focus;

        match key.code {
            KeyCode::Esc => {
                self.modals.collection_form = None;
                self.input_mode = InputMode::Normal;
            }
            KeyCode::Tab | KeyCode::Down => form.focus_next(),
            KeyCode::BackTab | KeyCode::Up => form.focus_prev(),
            KeyCode::Enter => match focus {
                CollectionFormFocus::Name => form.focus_next(),
                CollectionFormFocus::MatchLogic => form.match_all = !form.match_all,
                CollectionFormFocus::Rule(index) => form.open_picker(index),
                CollectionFormFocus::AddRule => form.add_rule(),
                CollectionFormFocus::Save => self.submit_collection_form(),
                CollectionFormFocus::Cancel => {
                    self.modals.collection_form = None;
                    self.input_mode = InputMode::Normal;
                }
            },
            KeyCode::Char(' ') if focus == CollectionFormFocus::MatchLogic => {
                form.match_all = !form.match_all;
            }
            KeyCode::Char('d') | KeyCode::Delete
                if matches!(focus, CollectionFormFocus::Rule(_)) =>
            {
                form.remove_focused_rule();
            }
            KeyCode::Backspace => {
                if focus == CollectionFormFocus::Name {
                    form.name_cursor = delete_char_before(&mut form.name, form.name_cursor);
                } else if matches!(focus, CollectionFormFocus::Rule(_)) {
                    form.remove_focused_rule();
                }
            }
            KeyCode::Left if focus == CollectionFormFocus::Name => {
                form.name_cursor = prev_char_boundary(&form.name, form.name_cursor);
            }
            KeyCode::Right if focus == CollectionFormFocus::Name => {
                form.name_cursor = next_char_boundary(&form.name, form.name_cursor);
            }
            KeyCode::Home if focus == CollectionFormFocus::Name => form.name_cursor = 0,
            KeyCode::End if focus == CollectionFormFocus::Name => {
                form.name_cursor = form.name.len();
            }
            KeyCode::Char(c) => {
                if focus == CollectionFormFocus::Name {
                    form.name.insert(form.name_cursor, c);
                    form.name_cursor += c.len_utf8();
                } else if c == 'j' {
                    form.focus_next();
                } else if c == 'k' {
                    form.focus_prev();
                }
            }
            _ => {}
        }
    }

    fn handle_collection_picker_key(&mut self, key: KeyEvent) {
        let (entity_ids, _) = self.collection_picker_entities();
        let (tag_ids, _) = self.collection_picker_tags();
        let Some(form) = self.modals.collection_form.as_mut() else {
            return;
        };

        if key.code == KeyCode::Esc {
            form.picker = None;
            return;
        }

        // Text-style stages edit their buffer in place.
        if let Some(picker) = form.picker.as_mut() {
            match &mut picker.stage {
                PickerStage::ValueRelative { amount, unit_index } => match key.code {
                    KeyCode::Char(c @ '0'..='9') => amount.push(c),
                    KeyCode::Backspace => {
                        amount.pop();
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        *unit_index = unit_index.checked_sub(1).unwrap_or(3);
                    }
                    KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                        *unit_index = (*unit_index + 1) % 4;
                    }
                    KeyCode::Enter => {
                        form.picker_confirm(&entity_ids);
                    }
                    _ => {}
                },
                PickerStage::ValueDate { text } => match key.code {
                    KeyCode::Char(c) if c.is_ascii_digit() || c == '-' => text.push(c),
                    KeyCode::Backspace => {
                        text.pop();
                    }
                    KeyCode::Enter => {
                        form.picker_confirm(&entity_ids);
                    }
                    _ => {}
                },
                PickerStage::ValueDateRange {
                    from,
                    to,
                    editing_to,
                } => match key.code {
                    KeyCode::Char(c) if c.is_ascii_digit() || c == '-' => {
                        if *editing_to {
                            to.push(c);
                        } else {
                            from.push(c);
                        }
                    }
                    KeyCode::Backspace => {
                        if *editing_to {
                            to.pop();
                        } else {
                            from.pop();
                        }
                    }
                    KeyCode::Tab | KeyCode::BackTab => *editing_to = !*editing_to,
                    KeyCode::Enter => {
                        form.picker_confirm(&entity_ids);
                    }
                    _ => {}
                },
                PickerStage::ValueNumber { text } => match key.code {
                    KeyCode::Char(c @ '0'..='9') => text.push(c),
                    KeyCode::Backspace => {
                        text.pop();
                    }
                    KeyCode::Enter => {
                        form.picker_confirm(&entity_ids);
                    }
                    _ => {}
                },
                // List-style stages below.
                _ => match key.code {
                    KeyCode::Down | KeyCode::Char('j') => {
                        form.picker_move(1, entity_ids.len(), tag_ids.len());
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        form.picker_move(-1, entity_ids.len(), tag_ids.len());
                    }
                    KeyCode::Char(' ') => form.picker_toggle_tag(&tag_ids),
                    KeyCode::Enter => {
                        form.picker_confirm(&entity_ids);
                    }
                    _ => {}
                },
            }
        }
    }

    /// Validate + queue the save mutation, closing the modal on success.
    fn submit_collection_form(&mut self) {
        let Some(form) = self.modals.collection_form.as_mut() else {
            return;
        };
        form.picker = None;
        if let Some(data) = form.build_save_data() {
            let sent = SentForm::Collection(Box::new(form.clone()));
            self.keep_sent_form(sent);
            self.modals.collection_form = None;
            self.input_mode = InputMode::Normal;
            self.enqueue_mutation(PendingMutation::SaveCollection(data));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::CollectionFormState;
    use serde_json::json;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::CONTROL)
    }

    fn form_app() -> App {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.modals.collection_form = Some(CollectionFormState::new_create());
        app.input_mode = InputMode::CollectionForm;
        app
    }

    fn type_str(app: &mut App, s: &str) {
        for c in s.chars() {
            app.handle_collection_form_key(key(KeyCode::Char(c)));
        }
    }

    #[test]
    fn esc_cancels_and_clears_form() {
        let mut app = form_app();
        app.handle_collection_form_key(key(KeyCode::Esc));
        assert!(app.modals.collection_form.is_none());
        assert!(matches!(app.input_mode, InputMode::Normal));
    }

    #[test]
    fn empty_name_blocks_save_and_sets_error() {
        let mut app = form_app();
        app.handle_collection_form_key(ctrl(KeyCode::Char('s')));
        assert!(app.modals.collection_form.is_some(), "form stays open");
        assert!(app.modals.collection_form.as_ref().unwrap().error.is_some());
        assert!(!app.has_pending_mutations());
    }

    #[test]
    fn ctrl_s_with_name_queues_save_collection_mutation() {
        let mut app = form_app();
        type_str(&mut app, "Focus");
        app.handle_collection_form_key(ctrl(KeyCode::Char('s')));

        assert!(app.modals.collection_form.is_none());
        assert!(matches!(app.input_mode, InputMode::Normal));
        let mutation = app.take_next_mutation().expect("SaveCollection queued");
        match mutation {
            PendingMutation::SaveCollection(data) => {
                assert_eq!(data.name, "Focus");
                assert_eq!(data.match_logic, "all");
                assert_eq!(data.filter_rules, json!({"rules": []}));
                assert!(data.editing_id.is_none());
            }
            _ => panic!("expected SaveCollection"),
        }
    }

    #[test]
    fn full_keyboard_flow_builds_a_compact_rule() {
        let mut app = form_app();
        type_str(&mut app, "Flagged stuff");
        // Name → MatchLogic → toggle to "any".
        app.handle_collection_form_key(key(KeyCode::Tab));
        app.handle_collection_form_key(key(KeyCode::Char(' ')));
        // MatchLogic → AddRule (no rules yet) → open picker.
        app.handle_collection_form_key(key(KeyCode::Tab));
        assert_eq!(
            app.modals.collection_form.as_ref().unwrap().focus,
            CollectionFormFocus::AddRule
        );
        app.handle_collection_form_key(key(KeyCode::Enter));
        assert!(
            app.modals
                .collection_form
                .as_ref()
                .unwrap()
                .picker
                .is_some()
        );

        // Field list: move from tags (0) to flagged (9), select.
        for _ in 0..9 {
            app.handle_collection_form_key(key(KeyCode::Char('j')));
        }
        app.handle_collection_form_key(key(KeyCode::Enter));
        // Compact stage: pick option 1 ("is not flagged").
        app.handle_collection_form_key(key(KeyCode::Char('j')));
        app.handle_collection_form_key(key(KeyCode::Enter));

        let form = app.modals.collection_form.as_ref().unwrap();
        assert!(form.picker.is_none());
        assert_eq!(
            form.rules[0].to_json(),
            json!({"field": "flagged", "operator": "equals", "value": false})
        );

        app.handle_collection_form_key(ctrl(KeyCode::Char('s')));
        let mutation = app.take_next_mutation().expect("queued");
        match mutation {
            PendingMutation::SaveCollection(data) => {
                assert_eq!(data.match_logic, "any");
                assert_eq!(
                    data.filter_rules,
                    json!({"rules": [{"field": "flagged", "operator": "equals", "value": false}]})
                );
            }
            _ => panic!("expected SaveCollection"),
        }
    }

    #[test]
    fn backspace_on_rule_row_removes_rule() {
        let mut app = form_app();
        app.modals
            .collection_form
            .as_mut()
            .unwrap()
            .rules
            .push(crate::core::collection_rules::FilterRule::new_default());
        app.modals.collection_form.as_mut().unwrap().focus = CollectionFormFocus::Rule(0);
        app.handle_collection_form_key(key(KeyCode::Backspace));
        let form = app.modals.collection_form.as_ref().unwrap();
        assert!(form.rules.is_empty());
        assert_eq!(form.focus, CollectionFormFocus::AddRule);
    }

    #[test]
    fn picker_esc_abandons_draft_without_touching_rule() {
        let mut app = form_app();
        let form = app.modals.collection_form.as_mut().unwrap();
        form.rules
            .push(crate::core::collection_rules::FilterRule::new_default());
        form.focus = CollectionFormFocus::Rule(0);
        app.handle_collection_form_key(key(KeyCode::Enter)); // open picker
        app.handle_collection_form_key(key(KeyCode::Char('j'))); // move field
        app.handle_collection_form_key(key(KeyCode::Esc)); // abandon

        let form = app.modals.collection_form.as_ref().unwrap();
        assert!(form.picker.is_none());
        assert_eq!(
            form.rules[0].to_json(),
            json!({"field": "tags", "operator": "contains_any", "value": []})
        );
    }
}
