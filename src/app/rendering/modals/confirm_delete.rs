//! Confirm-delete modal. For a live Project / Area three options: move
//! contents, trash (project) or delete (area) everything, cancel. The "move"
//! option re-enters the Move modal as a picker (see `move_modal_for_delete_*`
//! flags on `App`). For the permanent targets inside Trash (row, Empty Trash)
//! two options: delete permanently, cancel.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::app::App;
use crate::app::DeleteTarget;
use crate::emoji::normalize_emoji_for_display;

impl App {
    pub(crate) fn render_confirm_delete_modal(&mut self, f: &mut ratatui::Frame) {
        let st = match &self.modals.confirm_delete {
            Some(s) => s.clone(),
            None => return,
        };
        let t = self.current_theme;

        let (kind, name) = match &st.target {
            DeleteTarget::Project(id) => (
                "Project",
                self.data
                    .projects
                    .iter()
                    .find(|p| &p.id == id)
                    .map_or_else(|| id.clone(), |p| normalize_emoji_for_display(&p.name)),
            ),
            DeleteTarget::Area(id) => (
                "Area",
                self.data
                    .areas
                    .iter()
                    .find(|a| &a.id == id)
                    .map_or_else(|| id.clone(), |a| normalize_emoji_for_display(&a.name)),
            ),
            DeleteTarget::TrashedTask(id) => (
                "Task",
                self.data
                    .trashed_tasks
                    .iter()
                    .find(|t| &t.id == id)
                    .map_or_else(|| id.clone(), |t| normalize_emoji_for_display(&t.title)),
            ),
            DeleteTarget::TrashedProject(id) => (
                "Project",
                self.data
                    .trashed_projects
                    .iter()
                    .find(|p| &p.id == id)
                    .map_or_else(|| id.clone(), |p| normalize_emoji_for_display(&p.name)),
            ),
            DeleteTarget::EmptyTrash(ids) => (
                "Trash",
                format!(
                    "{} item{}",
                    ids.len(),
                    if ids.len() == 1 { "" } else { "s" }
                ),
            ),
            DeleteTarget::Attachment { name, .. } => ("Attachment", name.clone()),
            DeleteTarget::Tag(id) => (
                "Tag",
                self.data
                    .tags
                    .iter()
                    .find(|t| &t.id == id)
                    .map_or_else(|| id.clone(), |t| normalize_emoji_for_display(&t.name)),
            ),
        };

        let title = if matches!(st.target, DeleteTarget::Tag(_)) {
            "  Delete Tag ".to_string()
        } else if st.target.is_permanent() {
            "  Delete permanently ".to_string()
        } else if matches!(st.target, DeleteTarget::Project(_)) {
            format!("  Move {kind} to Trash ")
        } else {
            format!("  Delete {kind} ")
        };

        let popup_area = Self::centered_rect_fixed(
            72,
            if matches!(st.target, DeleteTarget::Tag(_)) {
                14
            } else {
                10
            },
            f.area(),
        );
        f.render_widget(ratatui::widgets::Clear, popup_area);

        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                title,
                Style::default().fg(t.error).add_modifier(Modifier::BOLD),
            ))
            .title_bottom(Line::from(" ↑↓=select  Enter=confirm  Esc=cancel ").centered())
            .border_style(Style::default().fg(t.error))
            .style(Style::default().bg(t.bg_app));
        let inner = block.inner(popup_area);
        f.render_widget(block, popup_area);

        let mut lines: Vec<Line> = Vec::new();
        lines.push(Line::from(vec![
            Span::styled(format!("{kind}: "), Style::default().fg(t.text_secondary)),
            Span::styled(
                name,
                Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
            ),
        ]));
        lines.push(Line::from(""));

        let option = |key: &str, label: &str, idx: usize| -> Line<'static> {
            let marker = if idx == st.selected { "› " } else { "  " };
            let style = if idx == st.selected {
                Style::default()
                    .bg(t.bg_surface)
                    .fg(t.text_primary)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(t.text_primary)
            };
            Line::from(vec![
                Span::styled(marker.to_string(), style),
                Span::styled(
                    format!("[{key}] "),
                    Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
                ),
                Span::styled(label.to_string(), style),
            ])
        };

        match &st.target {
            DeleteTarget::Project(_) => {
                lines.push(option(
                    "M",
                    "Move tasks elsewhere, then trash the project…",
                    0,
                ));
                lines.push(option("D", "Move project AND all its tasks to Trash", 1));
                lines.push(option("C", "Cancel", 2));
            }
            DeleteTarget::Area(_) => {
                lines.push(option("M", "Move contents to another area…", 0));
                lines.push(option("D", "Delete area, all projects, all tasks", 1));
                lines.push(option("C", "Cancel", 2));
            }
            DeleteTarget::TrashedTask(_) | DeleteTarget::TrashedProject(_) => {
                lines.push(option("D", "Delete permanently — this cannot be undone", 0));
                lines.push(option("C", "Cancel", 1));
            }
            DeleteTarget::Tag(_) => {
                for text in [
                    "This will permanently delete this tag and remove it from all tasks that use it.",
                    "Your tasks will not be deleted \u{2014} only the tag association will be removed.",
                    "Child tags move to the top level.",
                    "Mirrors of this tag are removed too.",
                ] {
                    lines.push(Line::from(Span::styled(
                        text,
                        Style::default().fg(t.text_secondary),
                    )));
                }
                lines.push(Line::from(""));
                lines.push(option("D", "Delete tag (Undo brings it back)", 0));
                lines.push(option("C", "Cancel", 1));
            }
            DeleteTarget::Attachment { .. } => {
                lines.push(option(
                    "D",
                    "Delete the file from the server — cannot be undone",
                    0,
                ));
                lines.push(option("C", "Cancel", 1));
            }
            DeleteTarget::EmptyTrash(_) => {
                lines.push(option(
                    "D",
                    "Empty Trash — deletes everything in it, cannot be undone",
                    0,
                ));
                lines.push(option("C", "Cancel", 1));
            }
        }

        // Wrap: the tag variant's explanation lines are wider than the popup.
        let paragraph = Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: false });
        f.render_widget(paragraph, inner);
    }
}
