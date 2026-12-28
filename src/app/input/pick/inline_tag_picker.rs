//! Inline tag-picker key handler (`InputMode::InlineTagPicker`). Typeahead
//! filter over tags; Enter toggles a tag on/off the current task; Esc commits.

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::nav::list_nav::next_row;
use crate::app::{App, InputMode, PendingMutation};
use crate::core::commands::same_changes;
use crate::models::Tag;

/// The tags whose name contains `search`, case-insensitively: the picker's
/// list for a typed (or pasted) filter.
pub(in crate::app::input) fn filter_tags(tags: &[Tag], search: &str) -> Vec<Tag> {
    let query = search.to_lowercase();
    tags.iter()
        .filter(|t| t.name.to_lowercase().contains(&query))
        .cloned()
        .collect()
}

impl App {
    /// Esc (or Backspace on an empty search): write the picked tags and close.
    /// Marked rows get one bulk change toggling every tag whose membership
    /// changed against what they all carried.
    fn commit_inline_tag_picker(&mut self) {
        let Some(picker) = self.modals.inline_tag_picker.take() else {
            return;
        };
        self.input_mode = InputMode::Normal;
        match picker.bulk {
            Some((ids, initial)) => {
                let has = |list: &[crate::models::Tag], id: &str| list.iter().any(|t| t.id == id);
                let changed: Vec<crate::models::Tag> = initial
                    .iter()
                    .filter(|t| !has(&picker.current_tags, &t.id))
                    .chain(picker.current_tags.iter().filter(|t| !has(&initial, &t.id)))
                    .cloned()
                    .collect();
                if !changed.is_empty() {
                    self.enqueue_mutation(PendingMutation::Bulk(
                        crate::core::commands::BulkAction::ToggleTags(changed),
                        ids,
                    ));
                }
            }
            None => {
                // The task may have been given other tags meanwhile.
                let task = self.data.tasks.iter().find(|t| t.id == picker.task_id);
                let now = task.map_or(&picker.opened_tags, |task| &task.tags);
                let id = |tag: &crate::models::Tag| tag.id.clone();
                let tags = same_changes(&picker.opened_tags, &picker.current_tags, now, id);
                let tags = tags.unwrap_or_else(|| now.clone());
                self.enqueue_mutation(PendingMutation::UpdateTaskTags(picker.task_id, tags));
            }
        }
    }

    pub(in crate::app::input) fn handle_inline_tag_picker_key(&mut self, key: KeyEvent) {
        if let Some(ref mut picker) = self.modals.inline_tag_picker {
            match key.code {
                KeyCode::Esc => {
                    self.commit_inline_tag_picker();
                }
                KeyCode::Enter => {
                    // Toggle selected tag on/off the task
                    if !picker.filtered_tags.is_empty()
                        && picker.selected_index < picker.filtered_tags.len()
                    {
                        let tag = picker.filtered_tags[picker.selected_index].clone();
                        if let Some(pos) = picker.current_tags.iter().position(|t| t.id == tag.id) {
                            picker.current_tags.remove(pos);
                        } else {
                            picker.current_tags.push(tag);
                        }
                    }
                }
                KeyCode::Down | KeyCode::Char('\t') => {
                    picker.selected_index =
                        next_row(picker.selected_index, picker.filtered_tags.len());
                }
                KeyCode::Up | KeyCode::BackTab => {
                    picker.selected_index = picker.selected_index.saturating_sub(1);
                }
                KeyCode::Char(c) => {
                    picker.search.push(c);
                    picker.filtered_tags = filter_tags(&self.data.tags, &picker.search);
                    picker.selected_index = 0;
                }
                KeyCode::Backspace => {
                    if picker.search.is_empty() {
                        self.commit_inline_tag_picker();
                    } else {
                        picker.search.pop();
                        let query = picker.search.to_lowercase();
                        picker.filtered_tags = if query.is_empty() {
                            self.data.tags.clone()
                        } else {
                            self.data
                                .tags
                                .iter()
                                .filter(|t| t.name.to_lowercase().contains(&query))
                                .cloned()
                                .collect()
                        };
                        picker.selected_index = 0;
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, InlineTagPickerState, InputMode, PendingMutation};
    use crate::models::Tag;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn tag(id: &str, name: &str) -> Tag {
        Tag {
            id: id.to_string(),
            name: name.to_string(),
            ..Tag::default()
        }
    }

    fn picker_app() -> App {
        let mut app = App::new(
            vec![],
            vec![],
            vec![],
            vec![tag("t1", "work"), tag("t2", "home"), tag("t3", "wishlist")],
            None,
        );
        app.input_mode = InputMode::InlineTagPicker;
        app.modals.inline_tag_picker = Some(InlineTagPickerState {
            bulk: None,
            task_id: "task-1".to_string(),
            search: String::new(),
            filtered_tags: app.data.tags.clone(),
            selected_index: 0,
            current_tags: vec![],
            opened_tags: Vec::new(),
        });
        app
    }

    #[test]
    fn esc_commits_current_tags_and_closes_picker() {
        let mut app = picker_app();
        // Pre-toggle one tag on.
        app.modals.inline_tag_picker.as_mut().unwrap().current_tags = vec![tag("t1", "work")];

        app.handle_inline_tag_picker_key(key(KeyCode::Esc));

        assert!(app.modals.inline_tag_picker.is_none());
        assert!(matches!(app.input_mode, InputMode::Normal));
        // Mutation was enqueued.
        let m = app
            .take_next_mutation()
            .expect("update-tags mutation queued");
        match m {
            PendingMutation::UpdateTaskTags(id, tags) => {
                assert_eq!(id, "task-1");
                assert_eq!(tags.len(), 1);
                assert_eq!(tags[0].id, "t1");
            }
            _ => panic!("wrong mutation"),
        }
    }

    #[test]
    fn typing_filters_tags_case_insensitively() {
        let mut app = picker_app();
        app.handle_inline_tag_picker_key(key(KeyCode::Char('w')));
        let p = app.modals.inline_tag_picker.as_ref().unwrap();
        // "work" and "wishlist" contain 'w'.
        assert_eq!(p.filtered_tags.len(), 2);
        assert_eq!(p.selected_index, 0);
    }

    #[test]
    fn down_and_up_navigate_within_bounds() {
        let mut app = picker_app();
        app.handle_inline_tag_picker_key(key(KeyCode::Down));
        assert_eq!(
            app.modals
                .inline_tag_picker
                .as_ref()
                .unwrap()
                .selected_index,
            1
        );
        app.handle_inline_tag_picker_key(key(KeyCode::Down));
        assert_eq!(
            app.modals
                .inline_tag_picker
                .as_ref()
                .unwrap()
                .selected_index,
            2
        );
        // Already at last — clamps, no overflow.
        app.handle_inline_tag_picker_key(key(KeyCode::Down));
        assert_eq!(
            app.modals
                .inline_tag_picker
                .as_ref()
                .unwrap()
                .selected_index,
            2
        );
        app.handle_inline_tag_picker_key(key(KeyCode::Up));
        assert_eq!(
            app.modals
                .inline_tag_picker
                .as_ref()
                .unwrap()
                .selected_index,
            1
        );
    }

    #[test]
    fn enter_toggles_selected_tag_on_then_off() {
        let mut app = picker_app();
        app.handle_inline_tag_picker_key(key(KeyCode::Enter));
        let p = app.modals.inline_tag_picker.as_ref().unwrap();
        assert_eq!(p.current_tags.len(), 1);
        assert_eq!(p.current_tags[0].id, "t1");

        // Toggling again removes it.
        app.handle_inline_tag_picker_key(key(KeyCode::Enter));
        let p = app.modals.inline_tag_picker.as_ref().unwrap();
        assert!(p.current_tags.is_empty());
    }

    #[test]
    fn backspace_with_empty_search_commits_and_closes() {
        let mut app = picker_app();
        app.handle_inline_tag_picker_key(key(KeyCode::Backspace));
        assert!(app.modals.inline_tag_picker.is_none());
        assert!(matches!(app.input_mode, InputMode::Normal));
    }

    #[test]
    fn backspace_with_search_pops_one_char_and_re_filters() {
        let mut app = picker_app();
        app.handle_inline_tag_picker_key(key(KeyCode::Char('w')));
        app.handle_inline_tag_picker_key(key(KeyCode::Char('o')));
        assert_eq!(app.modals.inline_tag_picker.as_ref().unwrap().search, "wo");

        app.handle_inline_tag_picker_key(key(KeyCode::Backspace));
        let p = app.modals.inline_tag_picker.as_ref().unwrap();
        assert_eq!(p.search, "w");
        // Reverts to 'w'-filtered list (2 tags).
        assert_eq!(p.filtered_tags.len(), 2);
    }
}
