//! The emoji picker overlay: anchored to whichever task-form field asked for
//! it, or centred when there is no anchor.

use super::super::super::{App, InputMode, TaskFormField};

use ratatui::Frame;

impl App {
    /// Render the emoji picker, if one is open.
    pub(crate) fn render_emoji_picker_overlay(&mut self, f: &mut Frame) {
        if let Some(ref mut picker) = self.modals.emoji_picker {
            let t = self.current_theme;
            // Determine anchor rect based on which field triggered the picker
            let anchor = match self.modals.emoji_return_mode {
                Some(InputMode::CreateTask) => {
                    if let Some(ref form) = self.modals.task_form {
                        match form.active_field {
                            TaskFormField::Title => Some(self.modals.task_form_rects.title),
                            TaskFormField::Tags => Some(self.modals.task_form_rects.tags),
                            TaskFormField::Notes => Some(self.modals.task_form_rects.notes),
                            _ => None,
                        }
                    } else {
                        None
                    }
                }
                _ => None,
            };
            picker.render(
                f,
                f.area(),
                t.text_primary,
                t.bg_app,
                t.accent_primary,
                anchor,
            );
        }
    }
}
