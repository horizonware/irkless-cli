//! The Logbook's logged-project row (web `LogbookView` project row): a filled
//! completion circle, the name, a fold marker with the project's task count,
//! and the area as trailing context. Enter opens the read-only task list
//! beneath it (`logged_project_manifest`).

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
    pub(in crate::app::rendering::tasks) fn logged_project_row(
        &self,
        p: &Project,
        ctx: &RowCtx<'_>,
        dim: Modifier,
    ) -> ListItem<'static> {
        let count = Self::logged_project_tasks(&self.data.tasks, &p.id).len();
        let folded = !self.task_list.open_logbook_manifests.contains(&p.id);
        let badge = if folded && count > 0 {
            format!(" \u{25B8} {count}")
        } else {
            format!(" {count}")
        };
        let area = p
            .area_id
            .as_deref()
            .and_then(|aid| self.data.areas.iter().find(|a| a.id == aid))
            .map(|a| format!("  · {}", normalize_emoji_for_display(&a.name)));
        let meta_width = badge.width() + area.as_deref().map_or(0, UnicodeWidthStr::width);
        // "  ● " + name; the badge and area are protected, the name gives way.
        let (max_name_width, _) = split_row_widths(ctx.available_width, 4, 0, meta_width);
        let name = truncate_title(&normalize_emoji_for_display(&p.name), max_name_width);
        let tertiary = Style::default()
            .fg(self.current_theme.text_tertiary)
            .add_modifier(dim);
        let mut parts = vec![
            Span::styled(
                "  \u{25CF} ",
                Style::default()
                    .fg(self.current_theme.success)
                    .add_modifier(dim),
            ),
            Span::styled(
                name,
                Style::default()
                    .fg(self.current_theme.text_primary)
                    .add_modifier(Modifier::BOLD | dim),
            ),
            Span::styled(badge, tertiary),
        ];
        if let Some(area) = area {
            parts.push(Span::styled(area, tertiary.add_modifier(Modifier::ITALIC)));
        }
        ListItem::new(Line::from(parts))
    }
}
