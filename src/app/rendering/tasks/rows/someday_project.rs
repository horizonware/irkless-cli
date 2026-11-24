//! A Someday project's row in the Someday view's Projects group: the project
//! glyph and name, with the area as trailing context. Enter opens the
//! project's own view.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::ListItem,
};
use unicode_width::UnicodeWidthStr;

use super::{RowCtx, split_row_widths, truncate_title};
use crate::app::App;
use crate::emoji::normalize_emoji_for_display;
use crate::models::Project;

impl App {
    pub(in crate::app::rendering::tasks) fn someday_project_row(
        &self,
        p: &Project,
        ctx: &RowCtx<'_>,
        dim: Modifier,
    ) -> ListItem<'static> {
        let area = p
            .area_id
            .as_deref()
            .and_then(|aid| self.data.areas.iter().find(|a| a.id == aid))
            .map(|a| format!("  \u{00B7} {}", normalize_emoji_for_display(&a.name)));
        let meta_width = area.as_deref().map_or(0, UnicodeWidthStr::width);
        // "  ☾ " + name; the area is protected, the name gives way.
        let (max_name_width, _) = split_row_widths(ctx.available_width, 4, 0, meta_width);
        let name = truncate_title(&normalize_emoji_for_display(&p.name), max_name_width);
        let mut parts = vec![
            Span::styled(
                "  \u{263E} ",
                Style::default()
                    .fg(self.current_theme.text_tertiary)
                    .add_modifier(dim),
            ),
            Span::styled(
                name,
                Style::default()
                    .fg(self.current_theme.text_primary)
                    .add_modifier(Modifier::BOLD | dim),
            ),
        ];
        if let Some(area) = area {
            parts.push(Span::styled(
                area,
                Style::default()
                    .fg(self.current_theme.text_tertiary)
                    .add_modifier(Modifier::ITALIC | dim),
            ));
        }
        ListItem::new(Line::from(parts))
    }
}
