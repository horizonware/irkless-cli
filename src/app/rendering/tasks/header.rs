//! The area/project context header drawn above the task list.
//!
//! Which lines appear depends entirely on what the sidebar has selected: an
//! Area gets its name and a rule, a Project adds its parent area and a
//! completion circle, a Review project adds the inline "Mark Reviewed" pill
//! (whose hit-test rect is recorded here), and a Collection gets a wrapped
//! natural-language summary of its filter rules. Anything else gets nothing.
//! The closing rule takes the area's cue colour for an area or a project
//! (via its area); a collection's rule never does.
//!
//! Note the asymmetry in `review_button`: only the Collection and fallback arms
//! clear it, which is the pre-existing behaviour and is left alone here.

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::app::{App, SidebarItem, completion_to_circle, hex_to_color};
use crate::core::area_cue::{area_cue, project_cue};
use crate::emoji::normalize_emoji_for_display;

impl App {
    /// Build the context header lines for the current sidebar selection, and
    /// (re)record the "Mark Reviewed" button rect as a side effect.
    pub(super) fn context_header_lines(
        &mut self,
        area: Rect,
        available_w: usize,
    ) -> Vec<Line<'static>> {
        match &self.get_current_sidebar_item().cloned() {
            Some(SidebarItem::Area(id)) => self.area_context_header(id, available_w),
            Some(SidebarItem::Project(id)) => self.project_context_header(id, available_w),
            Some(SidebarItem::ReviewProject(id)) => {
                self.review_project_context_header(id, area, available_w)
            }
            Some(SidebarItem::Collection(id)) => {
                self.rects.review_button = Rect::default();
                self.collection_context_header(id, available_w)
            }
            _ => {
                self.rects.review_button = Rect::default();
                Vec::new()
            }
        }
    }

    /// The horizontal rule closing every context header, in the area's cue
    /// colour when there is one (see [`crate::core::area_cue`]).
    fn header_rule(&self, available_w: usize, cue: Option<&str>) -> Line<'static> {
        let fg = cue
            .and_then(hex_to_color)
            .unwrap_or(self.current_theme.text_tertiary);
        Line::from(Span::styled(
            "─".repeat(available_w),
            Style::default().fg(fg),
        ))
    }

    /// The parent-area breadcrumb shown above a project's own line.
    fn area_breadcrumb(&self, area_name: &str) -> Line<'static> {
        Line::from(vec![
            Span::styled(
                "\u{F03D7} ",
                Style::default().fg(self.current_theme.text_tertiary),
            ),
            Span::styled(
                normalize_emoji_for_display(area_name),
                Style::default().fg(self.current_theme.text_tertiary),
            ),
        ])
    }

    /// A project's own line: optional tree prefix, completion circle, name.
    fn project_name_spans(&self, project_id: &str, name: &str, nested: bool) -> Vec<Span<'static>> {
        let circle = completion_to_circle(self.get_project_completion(project_id));
        let prefix = if nested { "└─ " } else { "" };
        vec![
            Span::styled(
                prefix.to_string(),
                Style::default().fg(self.current_theme.text_tertiary),
            ),
            Span::styled(
                format!("{circle} "),
                Style::default().fg(self.current_theme.info),
            ),
            Span::styled(
                normalize_emoji_for_display(name),
                Style::default()
                    .fg(self.current_theme.info)
                    .add_modifier(Modifier::BOLD),
            ),
        ]
    }

    fn area_context_header(&self, id: &str, available_w: usize) -> Vec<Line<'static>> {
        let Some(a) = self.data.areas.iter().find(|a| a.id == id) else {
            return Vec::new();
        };
        vec![
            Line::from(vec![
                Span::styled("\u{F03D7} ", Style::default().fg(self.current_theme.info)),
                Span::styled(
                    normalize_emoji_for_display(&a.name),
                    Style::default()
                        .fg(self.current_theme.info)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            self.header_rule(available_w, area_cue(id, &self.data.areas)),
        ]
    }

    fn project_context_header(&self, id: &str, available_w: usize) -> Vec<Line<'static>> {
        let Some(p) = self.data.projects.iter().find(|p| p.id == id).cloned() else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        if let Some(area_name) = &p.area_name {
            lines.push(self.area_breadcrumb(area_name));
        }
        lines.push(Line::from(self.project_name_spans(
            id,
            &p.name,
            p.area_name.is_some(),
        )));
        lines.push(self.header_rule(
            available_w,
            project_cue(id, &self.data.projects, &self.data.areas),
        ));
        lines
    }

    /// As [`Self::project_context_header`], plus the inline "Mark Reviewed"
    /// pill right-aligned on the project's own line. The pill's screen rect is
    /// stored for click detection.
    fn review_project_context_header(
        &mut self,
        id: &str,
        area: Rect,
        available_w: usize,
    ) -> Vec<Line<'static>> {
        let Some(p) = self.data.projects.iter().find(|p| p.id == id).cloned() else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        if let Some(area_name) = &p.area_name {
            lines.push(self.area_breadcrumb(area_name));
        }

        let project_spans = self.project_name_spans(id, &p.name, p.area_name.is_some());
        let project_text_width: usize = project_spans
            .iter()
            .map(ratatui::prelude::Span::width)
            .sum();

        // "Mark Reviewed" pill button with semi-circle caps.
        let btn_label = " Mark Reviewed "; // inner text with padding
        let btn_total_width = 1 + btn_label.len() + 1; // left_cap + text + right_cap
        let gap = available_w.saturating_sub(project_text_width + btn_total_width);
        let btn_bg = self.current_theme.accent_primary;
        let btn_fg = self.current_theme.bg_app;

        let mut line_spans = project_spans;
        line_spans.push(Span::raw(" ".repeat(gap)));
        // Left semi-circle: foreground = button bg, no background
        line_spans.push(Span::styled("\u{E0B6}", Style::default().fg(btn_bg)));
        line_spans.push(Span::styled(
            " Mark ",
            Style::default().bg(btn_bg).fg(btn_fg),
        ));
        // "R" — bold, highlighted as the shortcut key
        line_spans.push(Span::styled(
            "R",
            Style::default()
                .bg(btn_bg)
                .fg(self.current_theme.warning)
                .add_modifier(Modifier::BOLD),
        ));
        line_spans.push(Span::styled(
            "eviewed ",
            Style::default().bg(btn_bg).fg(btn_fg),
        ));
        // Right semi-circle: foreground = button bg, no background
        line_spans.push(Span::styled("\u{E0B4}", Style::default().fg(btn_bg)));

        let btn_x = area.x + 1 + project_text_width as u16 + gap as u16;
        let btn_y = area.y + 1 + u16::from(p.area_name.is_some());
        self.rects.review_button = Rect::new(btn_x, btn_y, btn_total_width as u16, 1);

        lines.push(Line::from(line_spans));
        lines.push(self.header_rule(
            available_w,
            project_cue(id, &self.data.projects, &self.data.areas),
        ));
        lines
    }

    /// NL summary of the collection's filter rules, in a quote box above the
    /// task list.
    fn collection_context_header(&self, id: &str, available_w: usize) -> Vec<Line<'static>> {
        let Some(c) = self.data.collections.iter().find(|c| c.id == id).cloned() else {
            return Vec::new();
        };
        let summary = crate::core::collection_summary::summarize_collection(&c, self);
        let wrap_w = available_w.saturating_sub(2).max(1);
        let mut lines: Vec<Line> = crate::query::format::wrap_text(&summary, wrap_w)
            .into_iter()
            .map(|text| {
                Line::from(vec![
                    Span::styled("▌ ", Style::default().fg(self.current_theme.accent_primary)),
                    Span::styled(text, Style::default().fg(self.current_theme.text_secondary)),
                ])
            })
            .collect();
        lines.push(self.header_rule(available_w, None));
        lines
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{layout::Rect, style::Color};

    use crate::app::{App, SidebarItem};
    use crate::models::{Area, Collection, Project};

    fn app() -> App {
        let area = |id: &str, cue: Option<&str>| Area {
            id: id.to_string(),
            name: id.to_string(),
            cue_color: cue.map(str::to_string),
            ..Default::default()
        };
        let project = |id: &str, area_id: &str| Project {
            id: id.to_string(),
            name: id.to_string(),
            area_id: Some(area_id.to_string()),
            area_name: Some(area_id.to_string()),
            ..Default::default()
        };
        let mut app = App::new(
            vec![area("cued", Some("#0F766E")), area("plain", None)],
            vec![project("in-cued", "cued"), project("in-plain", "plain")],
            vec![],
            vec![],
            None,
        );
        app.data.collections = vec![Collection {
            id: "col".to_string(),
            name: "col".to_string(),
            ..Default::default()
        }];
        app
    }

    /// Colour of the rule that closes the header for `item`.
    fn rule_colour(app: &mut App, item: SidebarItem) -> Option<Color> {
        app.sidebar.items = vec![item];
        app.sidebar.index = 0;
        let lines = app.context_header_lines(Rect::new(0, 0, 40, 10), 20);
        let rule = lines.last().expect("header has a rule");
        assert_eq!(rule.spans[0].content, "─".repeat(20));
        rule.spans[0].style.fg
    }

    #[test]
    fn rule_takes_the_area_cue_for_areas_and_their_projects() {
        let mut app = app();
        let cue = Some(Color::Rgb(0x0F, 0x76, 0x6E));
        let plain = Some(app.current_theme.text_tertiary);

        assert_eq!(rule_colour(&mut app, SidebarItem::Area("cued".into())), cue);
        assert_eq!(
            rule_colour(&mut app, SidebarItem::Project("in-cued".into())),
            cue
        );
        assert_eq!(
            rule_colour(&mut app, SidebarItem::ReviewProject("in-cued".into())),
            cue
        );

        assert_eq!(
            rule_colour(&mut app, SidebarItem::Area("plain".into())),
            plain
        );
        assert_eq!(
            rule_colour(&mut app, SidebarItem::Project("in-plain".into())),
            plain
        );
        assert_eq!(
            rule_colour(&mut app, SidebarItem::ReviewProject("in-plain".into())),
            plain
        );
        assert_eq!(
            rule_colour(&mut app, SidebarItem::Collection("col".into())),
            plain
        );
    }
}
