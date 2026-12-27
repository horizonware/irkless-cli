//! The Info pane for a project focused in the sidebar (Lists or Review):
//! area, flag, dates, review interval and notes — what the project form edits
//! (openspec `add-cli-project-area-edit`).

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};

use crate::app::{App, RowHit, SidebarItem};
use crate::core::commands::project_date_part;
use crate::models::{Area, Project};

impl App {
    /// Draws the project pane when the sidebar focuses a project; `false`
    /// leaves the pane to the task view.
    pub(super) fn render_project_info(&mut self, f: &mut Frame, area: Rect) -> bool {
        let id = if let Some(id) = self.project_info_focus() {
            id.to_string()
        } else if self.selected_column == 0
            && let Some(SidebarItem::Project(id) | SidebarItem::ReviewProject(id)) =
                self.sidebar.items.get(self.sidebar.index)
        {
            id.clone()
        } else {
            return false;
        };
        let Some(project) = self.data.projects.iter().find(|p| p.id == id).cloned() else {
            return false;
        };

        let t = self.current_theme;
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Line::from(vec![
                Span::styled(
                    " Info ",
                    Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
                ),
                Span::styled("── ", Style::default().fg(t.text_tertiary)),
                Span::styled("Project ", Style::default().fg(t.accent_primary)),
            ]))
            .border_style(self.info_border_style());
        let inner = block.inner(area);
        f.render_widget(block, area);
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(0),
                Constraint::Length(self.status_bar_rows(inner.width)),
            ])
            .split(inner);
        self.render_profile_status_bar(f, chunks[1]);

        let width = usize::from(chunks[0].width);
        let mut lines = self.project_info_lines(&project);
        let notes = self.info_notes_lines(project.notes.as_ref(), width);
        if !notes.is_empty() {
            lines.push(Line::from(Span::styled(
                "─".repeat(width),
                Style::default().fg(t.text_tertiary),
            )));
            lines.extend(notes.into_iter().map(owned_line));
        }
        lines.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(t.text_tertiary),
        )));
        let block_start = lines.len();
        lines.extend(self.attachment_block_lines(&project.attachments));
        self.rects.info_attachments =
            attachment_hit(&lines, block_start, chunks[0], self.info.notes_scroll);
        self.rects.info_attachments_project = Some(project.id.clone());
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((self.info.notes_scroll, 0)),
            chunks[0],
        );
        true
    }

    /// Draws the area pane when the sidebar cursor is on an area (`area-notes`):
    /// its name and notes, laid out like the project pane. `false` leaves the
    /// pane to the task view.
    pub(super) fn render_area_info(&mut self, f: &mut Frame, area: Rect) -> bool {
        if self.selected_column != 0 {
            return false;
        }
        let Some(SidebarItem::Area(id)) = self.sidebar.items.get(self.sidebar.index) else {
            return false;
        };
        let Some(entity) = self.data.areas.iter().find(|a| a.id == *id).cloned() else {
            return false;
        };
        let t = self.current_theme;
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Line::from(vec![
                Span::styled(
                    " Info ",
                    Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
                ),
                Span::styled("── ", Style::default().fg(t.text_tertiary)),
                Span::styled("Area ", Style::default().fg(t.accent_primary)),
            ]))
            .border_style(self.info_border_style());
        let inner = block.inner(area);
        f.render_widget(block, area);
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(0),
                Constraint::Length(self.status_bar_rows(inner.width)),
            ])
            .split(inner);
        self.render_profile_status_bar(f, chunks[1]);

        let width = usize::from(chunks[0].width);
        let lines = self.area_info_lines(&entity, width);
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((self.info.notes_scroll, 0)),
            chunks[0],
        );
        true
    }

    fn area_info_lines(&self, a: &Area, width: usize) -> Vec<Line<'static>> {
        let t = self.current_theme;
        let mut lines = vec![Line::from(Span::styled(
            a.name.clone(),
            Style::default()
                .fg(t.text_primary)
                .add_modifier(Modifier::BOLD),
        ))];
        let notes = self.info_notes_lines(a.notes.as_ref(), width);
        if !notes.is_empty() {
            lines.push(Line::from(Span::styled(
                "─".repeat(width),
                Style::default().fg(t.text_tertiary),
            )));
            lines.extend(notes.into_iter().map(owned_line));
        }
        lines
    }

    fn project_info_lines(&self, p: &Project) -> Vec<Line<'static>> {
        let t = self.current_theme;
        let label =
            |text: &str| Span::styled(format!("{text:<14}"), Style::default().fg(t.text_tertiary));
        let value = |text: String| Span::styled(text, Style::default().fg(t.text_primary));
        let area = p
            .area_id
            .as_deref()
            .and_then(|id| self.data.areas.iter().find(|a| a.id == id))
            .map_or_else(|| "No area".to_string(), |a| a.name.clone());
        let mut lines = vec![
            Line::from(Span::styled(
                p.name.clone(),
                Style::default()
                    .fg(t.text_primary)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::default(),
            Line::from(vec![label("Area"), value(area)]),
        ];
        if p.is_flagged {
            lines.push(Line::from(vec![
                label("Flag"),
                Span::styled("\u{F0240} Flagged", Style::default().fg(t.warning)),
            ]));
        }
        for (name, date) in [
            ("Start", p.start_date.as_deref()),
            ("Due", p.due_date.as_deref()),
        ] {
            if let Some(date) = project_date_part(date) {
                lines.push(Line::from(vec![label(name), value(date)]));
            }
        }
        let interval = p.review_interval.unwrap_or(14);
        let next = p
            .next_review_date
            .as_deref()
            .map(|d| format!(" · next {}", d.get(..10).unwrap_or(d)))
            .unwrap_or_default();
        lines.push(Line::from(vec![
            label("Review every"),
            value(format!("{interval} days{next}")),
        ]));
        lines
    }
}

/// Where the attachment block (from line `block_start`) lands in `area`
/// under `scroll`. The pane wraps, so rows only map to lines when no line
/// is wider than the pane; otherwise nothing is clickable.
fn attachment_hit(lines: &[Line<'_>], block_start: usize, area: Rect, scroll: u16) -> RowHit {
    if lines.iter().any(|l| l.width() > usize::from(area.width)) {
        return RowHit::default();
    }
    let scroll = usize::from(scroll);
    let (skip, first) = if block_start >= scroll {
        (block_start - scroll, 0)
    } else {
        (0, scroll - block_start)
    };
    let Ok(skip) = u16::try_from(skip) else {
        return RowHit::default();
    };
    if skip >= area.height {
        return RowHit::default();
    }
    RowHit {
        area: Rect {
            y: area.y + skip,
            height: area.height - skip,
            ..area
        },
        first,
    }
}

fn owned_line(line: Line<'_>) -> Line<'static> {
    Line::from(
        line.spans
            .into_iter()
            .map(|s| Span::styled(s.content.into_owned(), s.style))
            .collect::<Vec<_>>(),
    )
}

#[cfg(test)]
mod tests {
    use ratatui::{layout::Rect, text::Line};

    use super::attachment_hit;
    use crate::app::{App, RowHit};
    use crate::models::{Area, Project};

    fn lines(n: usize) -> Vec<Line<'static>> {
        (0..n).map(|i| Line::from(format!("line {i}"))).collect()
    }

    #[test]
    fn the_attachment_block_follows_the_lines_above_it_and_the_scroll() {
        let area = Rect::new(10, 5, 30, 8);
        // Block starts at line 4: drawn on row 4 unscrolled, row 2 at scroll 2.
        assert_eq!(
            attachment_hit(&lines(7), 4, area, 0),
            RowHit {
                area: Rect::new(10, 9, 30, 4),
                first: 0
            }
        );
        assert_eq!(attachment_hit(&lines(7), 4, area, 2).area.y, 7);
        // Scrolled past its start: the top row shows block line 1.
        assert_eq!(
            attachment_hit(&lines(7), 4, area, 5),
            RowHit { area, first: 1 }
        );
        // Below the pane: nothing to click.
        assert_eq!(attachment_hit(&lines(20), 12, area, 0), RowHit::default());
    }

    #[test]
    fn a_wrapping_line_disables_attachment_hits() {
        let mut ls = lines(3);
        ls[0] = Line::from("x".repeat(31));
        assert_eq!(
            attachment_hit(&ls, 1, Rect::new(0, 0, 30, 8), 0),
            RowHit::default()
        );
    }

    #[test]
    fn lines_show_what_the_form_edits() {
        let app = App::new(vec![], vec![], vec![], vec![], None);
        let lines = app.project_info_lines(&Project {
            name: "Website".to_string(),
            is_flagged: true,
            due_date: Some("2026-11-07T00:00:00+00:00".to_string()),
            review_interval: Some(7),
            ..Project::default()
        });
        let text: Vec<String> = lines.iter().map(ToString::to_string).collect();
        assert!(text.iter().any(|l| l.contains("No area")));
        assert!(text.iter().any(|l| l.contains("Flagged")));
        assert!(text.iter().any(|l| l.contains("2026-11-07")));
        assert!(text.iter().any(|l| l.contains("7 days")));
        assert!(!text.iter().any(|l| l.starts_with("Start")));
    }

    #[test]
    fn area_pane_shows_name_and_notes_and_nothing_extra_when_empty() {
        let app = App::new(vec![], vec![], vec![], vec![], None);
        let text = |lines: Vec<Line<'_>>| -> Vec<String> {
            lines
                .iter()
                .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
                .collect()
        };
        let mut area = Area {
            id: "a1".to_string(),
            name: "Work".to_string(),
            notes: Some("# Goals\nship it".to_string()),
            ..Area::default()
        };
        let with = text(app.area_info_lines(&area, 20));
        assert_eq!(with[0], "Work");
        assert!(with.iter().any(|l| l.contains("Goals")));
        assert!(with.iter().any(|l| l.contains("ship it")));
        area.notes = Some("  ".to_string());
        assert_eq!(text(app.area_info_lines(&area, 20)), vec!["Work"]);
    }
}
