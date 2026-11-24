//! Parent completion choice modal: `"<title>" has N open subtasks` and the
//! four keys (complete all, move open to the view's list, move open to
//! Trash, cancel). Keys are handled in `input/complete_parent.rs`.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::app::App;
use crate::core::commands::needs_completion_choice;
use crate::core::gtd::GtdStatus;
use crate::core::subtasks::live_subtasks;
use crate::emoji::normalize_emoji_for_display;

/// The list a moved-out subtask lands in, as the modal names it.
const fn list_label(status: GtdStatus) -> &'static str {
    match status {
        GtdStatus::Inbox => "Inbox",
        GtdStatus::Today => "Today",
        GtdStatus::Anytime => "Anytime",
        GtdStatus::Someday => "Someday",
        GtdStatus::Waiting => "Waiting For",
        GtdStatus::Delegated => "Delegated",
    }
}

impl App {
    pub(crate) fn render_complete_parent_modal(&self, f: &mut ratatui::Frame) {
        let Some(parent_id) = self.modals.complete_parent.as_deref() else {
            return;
        };
        let t = self.current_theme;
        let title = self
            .data
            .tasks
            .iter()
            .find(|task| task.id == parent_id)
            .map_or_else(String::new, |task| normalize_emoji_for_display(&task.title));
        let open = live_subtasks(&self.data.tasks, parent_id)
            .filter(|task| !task.is_completed)
            .count();
        // A marked batch (`add-cli-multi-select`) asks once for all its parents.
        let (title, open_label) = match &self.marks.pending_completion {
            Some(ids) => {
                let parents = ids
                    .iter()
                    .filter(|id| needs_completion_choice(&self.data.tasks, id))
                    .count();
                (
                    format!("{} selected tasks", ids.len()),
                    format!(" — {parents} with open subtasks"),
                )
            }
            None => (
                format!("\"{title}\""),
                format!(
                    " has {open} open subtask{}",
                    if open == 1 { "" } else { "s" }
                ),
            ),
        };

        let popup_area = Self::centered_rect_fixed(64, 9, f.area());
        f.render_widget(ratatui::widgets::Clear, popup_area);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                "  Complete task ",
                Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
            ))
            .title_bottom(Line::from(" c / m / t = choose  Esc = cancel ").centered())
            .border_style(Style::default().fg(t.warning))
            .style(Style::default().bg(t.bg_app));
        let inner = block.inner(popup_area);
        f.render_widget(block, popup_area);

        let option = |key: &'static str, label: String| -> Line<'static> {
            Line::from(vec![
                Span::styled(
                    format!("  [{key}] "),
                    Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
                ),
                Span::styled(label, Style::default().fg(t.text_primary)),
            ])
        };
        let lines = vec![
            Line::from(vec![
                Span::styled(
                    title,
                    Style::default()
                        .fg(t.text_primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(open_label, Style::default().fg(t.text_secondary)),
            ]),
            Line::from(""),
            option("c", "Complete all".to_string()),
            option(
                "m",
                format!("Move open to {}", list_label(self.move_out_status())),
            ),
            option("t", "Move open to Trash".to_string()),
            option("Esc", "Cancel".to_string()),
        ];
        f.render_widget(Paragraph::new(lines), inner);
    }
}
