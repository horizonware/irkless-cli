//! Info pane item tracking and navigation.

use crate::app::{App, DisplayItem, InfoItem};
use crate::core::attachments::AttachParent;

impl App {
    pub(crate) fn update_info_items(&mut self) {
        self.info.items.clear();
        self.image_preview.visible = false;
        self.info.notes_scroll = 0;
        // The project pane is only the info pane's subject while it has focus.
        if self.selected_column != 2 {
            self.attach.project_focus = None;
        }

        if self.project_info_focus().is_some() {
            // Project: its attachments and the attach row (notes are read-only
            // in this pane).
            if let Some(AttachParent::Project(id)) = self.info_parent() {
                let count = self.attachments_of(&AttachParent::Project(id)).len();
                self.fill_attachment_items(count);
            }
        } else if let Some(i) = self.task_list.state.selected() {
            let items = self.get_grouped_tasks();
            if let Some(DisplayItem::Task(task)) = items.get(i) {
                if task.notes.as_ref().is_some_and(|n| !n.trim().is_empty()) {
                    self.info.items.push(InfoItem::Notes);
                }
                let count = task.attachments.len();
                self.fill_attachment_items(count);
            }
        }

        // Keep the cursor on a row that exists.
        match self.info.state.selected() {
            _ if self.info.items.is_empty() => self.info.state.select(None),
            None => self.info.state.select(Some(0)),
            Some(i) if i >= self.info.items.len() => {
                self.info.state.select(Some(self.info.items.len() - 1));
            }
            Some(_) => {}
        }
    }

    /// One row per attachment, then the *Attach file…* row.
    fn fill_attachment_items(&mut self, count: usize) {
        self.info.items.extend((0..count).map(InfoItem::Attachment));
        self.info.items.push(InfoItem::AttachFile);
    }

    pub(crate) fn move_info_selection(&mut self, delta: i32) {
        if self.info.items.is_empty() {
            if delta > 0 {
                self.info.notes_scroll = self.info.notes_scroll.saturating_add(1);
            } else {
                self.info.notes_scroll = self.info.notes_scroll.saturating_sub(1);
            }
            return;
        }

        let current = self.info.state.selected().unwrap_or(0);

        // Notes scroll first; once scrolled to an end, the cursor moves on to
        // the attachment rows below (and back).
        if matches!(self.info.items.get(current), Some(InfoItem::Notes)) {
            if delta > 0 {
                if self
                    .info
                    .notes_max_scroll
                    .is_none_or(|max| self.info.notes_scroll < max)
                {
                    self.info.notes_scroll = self.info.notes_scroll.saturating_add(1);
                    return;
                }
            } else if self.info.notes_scroll > 0 {
                self.info.notes_scroll = self.info.notes_scroll.saturating_sub(1);
                return;
            }
        }

        let mut i = current;
        if delta > 0 {
            i = (i + 1).min(self.info.items.len() - 1);
        } else {
            i = i.saturating_sub(1);
        }
        self.info.state.select(Some(i));
    }
}

#[cfg(test)]
mod tests {
    use crate::app::{App, InfoItem};
    use crate::models::Task;

    fn task(id: &str, notes: Option<&str>) -> Task {
        Task {
            id: id.to_string(),
            title: id.to_string(),
            is_in_inbox: true,
            notes: notes.map(str::to_string),
            ..Task::default()
        }
    }

    #[test]
    fn update_info_items_lists_notes_when_present_and_non_empty() {
        let mut app = App::new(
            vec![],
            vec![],
            vec![task("t1", Some("hello"))],
            vec![],
            None,
        );
        app.task_list.state.select(Some(0));

        app.update_info_items();

        assert_eq!(app.info.items.len(), 2);
        assert!(matches!(app.info.items[0], InfoItem::Notes));
        assert!(matches!(app.info.items[1], InfoItem::AttachFile));
    }

    #[test]
    fn update_info_items_skips_empty_or_whitespace_notes() {
        let mut app = App::new(vec![], vec![], vec![task("t1", Some("   "))], vec![], None);
        app.task_list.state.select(Some(0));
        app.update_info_items();
        assert_eq!(app.info.items, vec![InfoItem::AttachFile]);
    }

    #[test]
    fn move_info_selection_scrolls_notes_when_notes_item_active() {
        let mut app = App::new(vec![], vec![], vec![task("t1", Some("body"))], vec![], None);
        app.task_list.state.select(Some(0));
        app.update_info_items();

        app.move_info_selection(1);
        assert_eq!(app.info.notes_scroll, 1);
        app.move_info_selection(1);
        assert_eq!(app.info.notes_scroll, 2);
        app.move_info_selection(-1);
        assert_eq!(app.info.notes_scroll, 1);
        // Scroll never underflows past zero.
        app.move_info_selection(-1);
        app.move_info_selection(-1);
        assert_eq!(app.info.notes_scroll, 0);
    }

    #[test]
    fn move_info_selection_with_no_selected_task_scrolls_notes_directly() {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.update_info_items();
        assert!(app.info.items.is_empty());

        app.move_info_selection(1);
        assert_eq!(app.info.notes_scroll, 1);
    }
}
