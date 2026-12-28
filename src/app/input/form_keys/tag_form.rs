//! Tag form keys (`InputMode::TagForm`; openspec `add-cli-tag-management`).
//! Opened with `e` on a Tags-view tag row, or `C T` for a new tag.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::forms::sent::SentForm;
use crate::app::{
    App, ConfirmDeleteState, DeleteTarget, InputMode, PendingMutation, SidebarItem, SidebarView,
    TagFormField, TagFormState,
};
use crate::core::commands::FormEdit;

impl App {
    /// Opens the form for an existing tag.
    pub(crate) fn open_tag_form(&mut self, tag_id: &str) {
        let Some(tag) = self.data.tags.iter().find(|t| t.id == tag_id) else {
            return;
        };
        self.modals.tag_form = Some(TagFormState::from_tag(tag, &self.data.tags));
        self.input_mode = InputMode::TagForm;
    }

    /// `C T`: the empty form, parented to the selected tag in the Tags view.
    pub(crate) fn open_create_tag_form(&mut self) {
        let parent = match self.sidebar.items.get(self.sidebar.index) {
            Some(SidebarItem::Tag(id)) if self.sidebar.view == SidebarView::Tags => {
                Some(id.clone())
            }
            _ => None,
        };
        self.modals.tag_form = Some(TagFormState::new_tag(parent.as_deref(), &self.data.tags));
        self.input_mode = InputMode::TagForm;
    }

    /// `Bksp` on a Tags-view tag row: the confirm.
    pub(crate) fn open_tag_delete_confirm(&mut self, tag_id: String) {
        self.modals.confirm_delete = Some(ConfirmDeleteState {
            target: DeleteTarget::Tag(tag_id),
            selected: 0,
        });
        self.input_mode = InputMode::ConfirmDelete;
    }

    pub(in crate::app::input) fn handle_tag_form_key(&mut self, key: KeyEvent) {
        let Some(form) = self.modals.tag_form.as_mut() else {
            self.input_mode = InputMode::Normal;
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('s') {
            self.save_tag_form();
            return;
        }
        match key.code {
            KeyCode::Tab => return form.next_field(),
            KeyCode::BackTab => return form.prev_field(),
            KeyCode::Esc => return self.close_tag_form(),
            KeyCode::Enter => return self.save_tag_form(),
            _ => {}
        }
        match (form.field, key.code) {
            (TagFormField::Swatch, KeyCode::Left | KeyCode::Char('h')) => form.step_swatch(false),
            (TagFormField::Swatch, KeyCode::Right | KeyCode::Char('l')) => form.step_swatch(true),
            (TagFormField::Parent, KeyCode::Up | KeyCode::Char('k')) => form.select_parent(false),
            (TagFormField::Parent, KeyCode::Down | KeyCode::Char('j')) => form.select_parent(true),
            (_, code) => {
                if let Some(field) = form.line_field() {
                    match code {
                        KeyCode::Char(c) => field.insert(c),
                        KeyCode::Backspace => field.backspace(),
                        KeyCode::Left => field.left(),
                        KeyCode::Right => field.right(),
                        KeyCode::Home => field.home(),
                        KeyCode::End => field.end(),
                        _ => {}
                    }
                }
            }
        }
    }

    fn close_tag_form(&mut self) {
        self.modals.tag_form = None;
        self.input_mode = InputMode::Normal;
    }

    /// Saves, or keeps the form open on the field to fix with the reason on
    /// the status line.
    fn save_tag_form(&mut self) {
        let Some(form) = self.modals.tag_form.as_mut() else {
            return;
        };
        match form.to_patch(&self.data.tags) {
            Ok(saved) => {
                let id = form.tag_id.clone();
                let sent = SentForm::Tag(Box::new(form.clone()));
                let opened = form.opened.take();
                self.keep_sent_form(sent);
                self.close_tag_form();
                self.enqueue_mutation(PendingMutation::SaveTag(id, FormEdit { saved, opened }));
            }
            Err((field, reason)) => {
                form.field = field;
                form.error = Some((field, reason.clone()));
                self.undo.feedback = Some(reason);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{
        App, ConfirmDeleteState, DeleteTarget, InputMode, PendingMutation, SidebarItem,
        SidebarView, TagFormField,
    };
    use crate::models::Tag;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn shift(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT)
    }

    fn app() -> App {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.data.tags = vec![
            Tag {
                id: "home".to_string(),
                name: "Home".to_string(),
                ..Tag::default()
            },
            Tag {
                id: "work".to_string(),
                name: "Work".to_string(),
                ..Tag::default()
            },
        ];
        app.sidebar.view = SidebarView::Tags;
        app.sidebar.items = vec![
            SidebarItem::Tag("home".to_string()),
            SidebarItem::Tag("work".to_string()),
        ];
        app.sidebar.index = 0;
        app.selected_column = 0;
        app
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
    }

    #[test]
    fn e_on_a_tag_row_opens_the_form_through_handle_key() {
        let mut app = app();
        app.handle_key(key(KeyCode::Char('e')));
        assert!(matches!(app.input_mode, InputMode::TagForm));
        let form = app.modals.tag_form.as_ref().unwrap();
        assert_eq!(form.tag_id.as_deref(), Some("home"));
        assert_eq!(form.name.text, "Home");
    }

    #[test]
    fn rename_then_enter_enqueues_one_save() {
        let mut app = app();
        app.handle_key(key(KeyCode::Char('e')));
        for _ in 0..4 {
            app.handle_key(key(KeyCode::Backspace));
        }
        type_text(&mut app, "Casa");
        app.handle_key(key(KeyCode::Enter));
        assert!(matches!(app.input_mode, InputMode::Normal));
        let Some(PendingMutation::SaveTag(Some(id), edit)) = app.take_next_mutation() else {
            panic!("one SaveTag");
        };
        let patch = edit.saved;
        assert!(!app.has_pending_mutations());
        assert_eq!((id.as_str(), patch.name.as_str()), ("home", "Casa"));
    }

    #[test]
    fn colour_and_parent_pickers_set_the_patch() {
        let mut app = app();
        app.handle_key(key(KeyCode::Char('e')));
        app.handle_key(key(KeyCode::Tab)); // swatch
        for _ in 0..10 {
            app.handle_key(key(KeyCode::Right));
        }
        app.handle_key(key(KeyCode::Tab)); // hex
        app.handle_key(key(KeyCode::Tab)); // parent
        app.handle_key(key(KeyCode::Char('j')));
        app.handle_key(key(KeyCode::Enter));
        let Some(PendingMutation::SaveTag(_, edit)) = app.take_next_mutation() else {
            panic!("one SaveTag");
        };
        let patch = edit.saved;
        assert_eq!(patch.custom_color.as_deref(), Some("#3B82F6"));
        assert_eq!(patch.parent_id.as_deref(), Some("work"));
    }

    #[test]
    fn a_duplicate_name_keeps_the_form_open_on_name() {
        let mut app = app();
        app.handle_key(key(KeyCode::Char('e')));
        for _ in 0..4 {
            app.handle_key(key(KeyCode::Backspace));
        }
        type_text(&mut app, "WORK");
        app.handle_key(key(KeyCode::Enter));
        assert!(matches!(app.input_mode, InputMode::TagForm));
        let form = app.modals.tag_form.as_ref().unwrap();
        assert_eq!(form.field, TagFormField::Name);
        assert!(form.error.is_some());
        assert!(
            app.undo
                .feedback
                .as_deref()
                .unwrap()
                .contains("already exists")
        );
        assert!(!app.has_pending_mutations());
    }

    #[test]
    fn esc_discards() {
        let mut app = app();
        app.handle_key(key(KeyCode::Char('e')));
        type_text(&mut app, "zzz");
        app.handle_key(key(KeyCode::Esc));
        assert!(app.modals.tag_form.is_none());
        assert!(!app.has_pending_mutations());
    }

    #[test]
    fn c_then_shift_t_opens_the_empty_form_under_the_selected_tag() {
        let mut app = app();
        app.handle_key(shift('C'));
        app.handle_key(shift('T'));
        assert!(
            !app.theme_picker.visible,
            "T after C is the chord, not the theme picker"
        );
        assert!(matches!(app.input_mode, InputMode::TagForm));
        assert!(!app.chord.c, "chord consumed");
        let form = app.modals.tag_form.as_ref().unwrap();
        assert_eq!(form.tag_id, None);
        assert_eq!(form.parents[form.parent_index].0.as_deref(), Some("home"));
        type_text(&mut app, "Kitchen");
        app.handle_key(key(KeyCode::Enter));
        let Some(PendingMutation::SaveTag(None, edit)) = app.take_next_mutation() else {
            panic!("one create");
        };
        let patch = edit.saved;
        assert_eq!(patch.name, "Kitchen");
        assert_eq!(patch.parent_id.as_deref(), Some("home"));
    }

    #[test]
    fn c_t_outside_the_tags_view_creates_a_top_level_tag() {
        let mut app = app();
        app.sidebar.view = SidebarView::Lists;
        app.handle_key(shift('C'));
        app.handle_key(shift('T'));
        let form = app.modals.tag_form.as_ref().unwrap();
        assert_eq!(form.parent_index, 0);
    }

    #[test]
    fn a_lone_shift_t_still_opens_the_theme_picker() {
        let mut app = app();
        app.handle_key(shift('T'));
        assert!(app.theme_picker.visible);
    }

    #[test]
    fn bksp_on_a_tag_row_asks_to_confirm_and_confirming_enqueues_delete() {
        let mut app = app();
        app.handle_key(key(KeyCode::Backspace));
        assert!(matches!(app.input_mode, InputMode::ConfirmDelete));
        assert!(matches!(
            app.modals.confirm_delete,
            Some(ConfirmDeleteState {
                target: DeleteTarget::Tag(ref id),
                ..
            }) if id == "home"
        ));
        app.handle_key(key(KeyCode::Enter));
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(matches!(
            app.take_next_mutation(),
            Some(PendingMutation::DeleteTag(ref id)) if id == "home"
        ));
    }

    #[test]
    fn cancelling_the_delete_confirm_keeps_the_tag() {
        let mut app = app();
        app.handle_key(key(KeyCode::Backspace));
        app.handle_key(key(KeyCode::Char('j')));
        app.handle_key(key(KeyCode::Enter));
        assert!(!app.has_pending_mutations());
    }
}
