//! A projected repeat (`cli-forecast-ghosts`): the occurrence a series will
//! create, drawn faded with `↻` in place of the completion circle. Dim and
//! italic both, so it stays apart from real rows under `NO_COLOR`, which
//! keeps modifiers and strips colour. Display-only: the row has no flag,
//! tags or progress, and the due block lines up with real rows'.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::ListItem,
};

use super::rows::{RowCtx, truncate_title};
use crate::app::App;
use crate::models::Task;

/// Flag column (2) + glyph and its gap (2), as a task row's prefix.
const PREFIX: &str = "  \u{21BB} ";
const PREFIX_WIDTH: usize = 4;

impl App {
    /// The style every span of a ghost row carries.
    fn ghost_style(&self, dim: Modifier) -> Style {
        Style::default()
            .fg(self.current_theme.text_tertiary)
            .add_modifier(Modifier::DIM | Modifier::ITALIC | dim)
    }

    pub(super) fn ghost_row(&self, t: &Task, ctx: &RowCtx<'_>, dim: Modifier) -> ListItem<'static> {
        let style = self.ghost_style(dim);
        let due_text = t
            .due_date
            .as_deref()
            .map(|due| format!("\u{F11E} {}", self.format_due_label(due)));
        // Byte lengths, as the task row measures its due block.
        let due_width = due_text.as_ref().map_or(0, |text| text.len() + 1);
        let max_title = ctx.available_width.saturating_sub(PREFIX_WIDTH + due_width);
        let title = truncate_title(&t.title, max_title);
        let left_width = PREFIX_WIDTH + title.len();
        let mut spans = vec![Span::styled(PREFIX, style), Span::styled(title, style)];
        if let Some(text) = due_text {
            let gap = ctx
                .available_width
                .checked_sub(left_width + text.len())
                .filter(|n| *n > 0)
                .unwrap_or(1);
            spans.push(Span::raw(" ".repeat(gap)));
            spans.push(Span::styled(text, style));
        }
        ListItem::new(Line::from(spans))
    }
}
