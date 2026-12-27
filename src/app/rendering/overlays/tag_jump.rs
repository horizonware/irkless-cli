//! The `g t` tag picker: a small dropdown under the focused task row listing
//! that task's tags (`Parent › Child`), the highlighted one opened on Enter.
//! Same placement and highlight as the inline tag picker; the highlight sits
//! on `accent_primary`, never a pane background, so it reverses under
//! `NO_COLOR`.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem},
};

use crate::app::nav::list_nav::scroll_offset;
use crate::app::{App, InputMode};

/// Rows shown before the list scrolls.
const MAX_ROWS: usize = 8;

impl App {
    /// Render the `g t` picker over the task list, if it is open.
    pub(crate) fn render_tag_jump(&self, f: &mut Frame) {
        let (InputMode::TagJump, Some(picker)) = (&self.input_mode, &self.modals.tag_jump) else {
            return;
        };
        let t = self.current_theme;
        let tasks = self.rects.tasks;
        let task_row = self.task_list.state.selected().map_or(tasks.y + 2, |sel| {
            let visible_row = sel.saturating_sub(self.task_list.state.offset());
            tasks.y + 1 + self.rects.tasks_header_height + visible_row as u16 + 1
        });

        let height = (picker.entries.len().min(MAX_ROWS) + 2) as u16;
        let width = (picker.entries.iter())
            .map(|e| e.label.chars().count() + 4)
            .max()
            .unwrap_or(0)
            .clamp(20, 40) as u16;
        let width = width.min(tasks.width.saturating_sub(2));
        let y = task_row.min((tasks.y + tasks.height).saturating_sub(height + 1));
        let popup = Rect::new(tasks.x + 1, y, width, height).intersection(f.area());

        f.render_widget(Clear, popup);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(t.accent_primary))
            .style(Style::default().bg(t.bg_app))
            .title(" Go to tag ")
            .title_style(
                Style::default()
                    .fg(t.accent_primary)
                    .add_modifier(Modifier::BOLD),
            )
            .title_bottom(Line::from(vec![
                Span::styled(" Enter", Style::default().fg(t.warning)),
                Span::styled(" go  ", Style::default().fg(t.text_secondary)),
                Span::styled("Esc", Style::default().fg(t.warning)),
                Span::styled(" cancel ", Style::default().fg(t.text_secondary)),
            ]));
        let inner = block.inner(popup);
        f.render_widget(block, popup);

        let visible = inner.height as usize;
        let rows: Vec<ListItem> = (picker.entries.iter().enumerate())
            .skip(scroll_offset(picker.selected, visible))
            .take(visible)
            .map(|(i, entry)| {
                let style = if i == picker.selected {
                    Style::default().fg(t.bg_app).bg(t.accent_primary)
                } else {
                    Style::default().fg(t.text_primary)
                };
                ListItem::new(format!(" {}", entry.label)).style(style)
            })
            .collect();
        f.render_widget(List::new(rows), inner);
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use crate::app::nav::tag_jump::{TagJumpEntry, TagJumpState};
    use crate::app::{App, InputMode};

    #[test]
    fn lists_the_entries_and_highlights_the_cursor() {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.rects.tasks = ratatui::layout::Rect::new(0, 0, 60, 20);
        app.modals.tag_jump = Some(TagJumpState {
            entries: vec![
                TagJumpEntry {
                    id: "a".to_string(),
                    label: "home".to_string(),
                },
                TagJumpEntry {
                    id: "b".to_string(),
                    label: "work › deep".to_string(),
                },
            ],
            selected: 1,
        });
        app.input_mode = InputMode::TagJump;
        let mut terminal = Terminal::new(TestBackend::new(60, 20)).expect("test backend");
        terminal
            .draw(|f| app.render_tag_jump(f))
            .expect("draw tag picker");
        let buf = terminal.backend().buffer();
        let text: String = (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Go to tag"), "{text}");
        assert!(text.contains("home"), "{text}");
        assert!(text.contains("work › deep"), "{text}");

        let row = (0..buf.area.height)
            .find(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, *y)].symbol())
                    .collect::<String>()
                    .contains("deep")
            })
            .expect("selected row");
        let t = app.current_theme;
        let x = (0..buf.area.width)
            .find(|x| buf[(*x, row)].symbol() == "d")
            .expect("label cell");
        assert_eq!(buf[(x, row)].bg, t.accent_primary, "highlighted row");
    }
}
