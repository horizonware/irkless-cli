//! Right-pane info view for the currently-selected task.
//!
//! This file resolves the selection, asks each section for its lines, then
//! lays them out and draws. The sections themselves live next door:
//!
//! - `sections` — title-bar status, title/tag block, location, dates, attachments
//! - `notes`    — the markdown notes body
//! - `debug`    — the LexoRank debug dump (debug builds only)
//! - `gtd`      — which GTD boxes a task is in, and their badge column
//!
//! The profile status bar is pinned along the bottom in every case, including
//! the two empty states.

mod debug;
mod gtd;
mod notes;
mod project;
mod sections;

use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use super::super::{App, DisplayItem, RowHit};
use crate::models::Task;

/// The most rows notes take, their fixed header included; longer ones scroll.
const NOTES_DISPLAY_HEIGHT: u16 = 20;

/// Everything the pane draws, built before any layout decisions are made.
struct InfoSections<'a> {
    status_label: &'static str,
    status_style: Style,
    title_lines: Vec<Line<'a>>,
    title_height: u16,
    location_left: Vec<Line<'a>>,
    location_right: Vec<Line<'a>>,
    location_height: u16,
    date_lines: Vec<Line<'a>>,
    debug_lines: Vec<Line<'a>>,
    notes_lines: Vec<Line<'a>>,
    /// Rows for the notes body, without its header.
    notes_rows: u16,
    attachment_lines: Vec<Line<'a>>,
}

impl InfoSections<'_> {
    fn has_debug(&self) -> bool {
        !self.debug_lines.is_empty()
    }
    fn has_notes(&self) -> bool {
        !self.notes_lines.is_empty()
    }
    fn has_attachments(&self) -> bool {
        !self.attachment_lines.is_empty()
    }
}

impl App {
    /// `items`: the rows of the task list, as drawn beside it.
    pub(crate) fn render_info(&mut self, f: &mut Frame, area: Rect, items: &[DisplayItem]) {
        self.rects.info_attachments = RowHit::default();
        self.rects.info_attachments_project = None;
        if self.render_project_info(f, area) || self.render_area_info(f, area) {
            return;
        }
        let Some(task_idx) = self.task_list.state.selected() else {
            self.render_empty_info(f, area);
            return;
        };

        let Some(DisplayItem::Task(task)) = items.get(task_idx) else {
            self.render_empty_info(f, area);
            return;
        };

        // Ensure info items are up to date
        if self.info.items.is_empty()
            && (task.notes.as_ref().is_some_and(|n| !n.trim().is_empty())
                || !task.attachments.is_empty())
        {
            self.update_info_items();
        }

        let available_width = area.width.saturating_sub(4) as usize;
        let sections = self.build_info_sections(task, available_width);
        self.draw_info_pane(f, area, available_width, sections);
    }

    /// The pane with nothing selected (or a selection that is not a task):
    /// just the border and the status bar.
    fn render_empty_info(&mut self, f: &mut Frame, area: Rect) {
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                "Info",
                Style::default()
                    .fg(self.current_theme.warning)
                    .add_modifier(Modifier::BOLD),
            ))
            .border_style(self.info_border_style());
        let inner = block.inner(area);
        f.render_widget(block, area);
        let status_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(0),
                Constraint::Length(self.status_bar_rows(inner)),
            ])
            .split(inner);
        self.render_profile_status_bar(f, status_chunks[1]);
    }

    fn info_border_style(&self) -> Style {
        if self.selected_column == 2 {
            Style::default().fg(self.current_theme.border_focus)
        } else {
            Style::default().fg(self.current_theme.border_primary)
        }
    }

    /// Ask every section for its lines.
    fn build_info_sections<'a>(
        &mut self,
        task: &'a Task,
        available_width: usize,
    ) -> InfoSections<'a> {
        let (status_label, status_style) = self.info_status_label(task);
        let (title_lines, title_height) = self.info_title_block(task, available_width);
        let (location_left, location_right, location_height) = self.info_location_block(task);
        let date_lines = self.info_date_lines(task);
        let debug_lines = self.info_debug_lines(task, available_width);
        let notes_lines = self.info_notes_lines(task.notes.as_ref(), available_width);
        let attachment_lines = self.info_attachment_lines(task);

        // Short notes leave room for the attachments and an image. Each line is
        // one row: they are wrapped already.
        let most = NOTES_DISPLAY_HEIGHT.saturating_sub(1);
        let notes_rows = if task.attachments.is_empty() {
            most
        } else {
            u16::try_from(notes_lines.len()).map_or(most, |rows| rows.min(most))
        };

        InfoSections {
            status_label,
            status_style,
            title_lines,
            title_height,
            location_left,
            location_right,
            location_height,
            date_lines,
            debug_lines,
            notes_lines,
            notes_rows,
            attachment_lines,
        }
    }

    /// Stack the sections vertically, dividers between, and draw them.
    fn draw_info_pane(
        &mut self,
        f: &mut Frame,
        area: Rect,
        available_width: usize,
        sections: InfoSections<'_>,
    ) {
        let divider_line = Line::from(Span::styled(
            "─".repeat(available_width),
            Style::default().fg(self.current_theme.text_tertiary),
        ));

        let title_bar = Line::from(vec![
            Span::styled(
                " Info ",
                Style::default()
                    .fg(self.current_theme.warning)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("── ", Style::default().fg(self.current_theme.text_tertiary)),
            Span::styled(sections.status_label, sections.status_style),
            Span::raw(" "),
        ]);

        let block = Block::default()
            .borders(Borders::ALL)
            .title(title_bar)
            .border_style(self.info_border_style());

        let inner = block.inner(area);
        f.render_widget(block, area);
        let info_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(0),
                Constraint::Length(self.status_bar_rows(inner)),
            ])
            .split(inner);
        let inner = info_chunks[0];
        self.render_profile_status_bar(f, info_chunks[1]);

        // Read the presence flags up front: the draw pass consumes the line
        // vectors, so `sections` is only whole until the first render_widget.
        let (has_debug, has_notes, has_attachments) = (
            sections.has_debug(),
            sections.has_notes(),
            sections.has_attachments(),
        );

        let mut constraints = vec![
            Constraint::Length(sections.title_height),
            Constraint::Length(1),
            Constraint::Length(sections.location_height),
            Constraint::Length(1),
            Constraint::Length(sections.date_lines.len().max(2) as u16),
        ];
        if has_debug {
            constraints.push(Constraint::Length(1));
            constraints.push(Constraint::Length(sections.debug_lines.len() as u16));
        }
        if has_notes {
            constraints.push(Constraint::Length(1));
            constraints.push(Constraint::Length(1)); // Notes header (fixed, never scrolls)
            constraints.push(Constraint::Length(sections.notes_rows));
        }
        if has_attachments {
            constraints.push(Constraint::Length(1));
            constraints.push(Constraint::Min(0)); // Attachments (remaining space)
        } else {
            constraints.push(Constraint::Min(0)); // Fill remaining
        }

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
            .split(inner);

        let mut chunk_idx = 0;
        let next = |idx: &mut usize| {
            let rect = chunks[*idx];
            *idx += 1;
            rect
        };

        f.render_widget(Paragraph::new(sections.title_lines), next(&mut chunk_idx));
        f.render_widget(Paragraph::new(divider_line.clone()), next(&mut chunk_idx));
        self.draw_location_block(
            f,
            next(&mut chunk_idx),
            sections.location_left,
            sections.location_right,
        );
        f.render_widget(Paragraph::new(divider_line.clone()), next(&mut chunk_idx));
        f.render_widget(Paragraph::new(sections.date_lines), next(&mut chunk_idx));

        if has_debug {
            f.render_widget(Paragraph::new(divider_line.clone()), next(&mut chunk_idx));
            f.render_widget(Paragraph::new(sections.debug_lines), next(&mut chunk_idx));
        }

        if has_notes {
            f.render_widget(Paragraph::new(divider_line.clone()), next(&mut chunk_idx));
            let header_rect = next(&mut chunk_idx);
            let body_rect = next(&mut chunk_idx);
            self.draw_notes_block(f, header_rect, body_rect, sections.notes_lines);
        } else {
            self.limit_notes_scroll(0, 0);
        }

        if has_attachments {
            f.render_widget(Paragraph::new(divider_line.clone()), next(&mut chunk_idx));
            let rect = next(&mut chunk_idx);
            // Unwrapped and unscrolled: line i is drawn on row i.
            self.rects.info_attachments = RowHit {
                area: rect,
                first: 0,
            };
            f.render_widget(Paragraph::new(sections.attachment_lines), rect);
        }
    }

    /// Location block — split horizontally into left (area/project) and right
    /// (stacked GTD badges, right-aligned). The right column gets exactly
    /// enough width for the widest badge plus a small margin.
    fn draw_location_block(
        &self,
        f: &mut Frame,
        rect: Rect,
        left: Vec<Line<'_>>,
        right: Vec<Line<'_>>,
    ) {
        let right_col_width: u16 = right.iter().map(|l| l.width() as u16).max().unwrap_or(0);
        if right_col_width == 0 {
            // No GTD badges → render the left column at full width as before.
            f.render_widget(Paragraph::new(left), rect);
            return;
        }

        // Reserve a 2-cell gap between columns + a 2-cell margin on the right
        // edge so badges don't sit flush against the section rule.
        const COL_GAP: u16 = 2;
        const RIGHT_MARGIN: u16 = 2;
        let right_w = (right_col_width + COL_GAP + RIGHT_MARGIN).min(rect.width);
        let left_w = rect.width.saturating_sub(right_w);
        let split = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(left_w), Constraint::Length(right_w)])
            .split(rect);
        // Carve the right margin off the badge column so Right-alignment pads
        // against the inner edge, not the pane border.
        let right_inner = Rect {
            x: split[1].x,
            y: split[1].y,
            width: split[1].width.saturating_sub(RIGHT_MARGIN),
            height: split[1].height,
        };
        f.render_widget(Paragraph::new(left), split[0]);
        f.render_widget(
            Paragraph::new(right).alignment(Alignment::Right),
            right_inner,
        );
    }

    /// Keep the notes scroll to the lines that do not fit the rows drawn. With
    /// no rows there is nothing to scroll.
    fn limit_notes_scroll(&mut self, lines: usize, rows: u16) {
        let hidden = if rows == 0 {
            0
        } else {
            lines.saturating_sub(usize::from(rows))
        };
        let max = u16::try_from(hidden).unwrap_or(u16::MAX);
        self.info.notes_max_scroll = Some(max);
        self.info.notes_scroll = self.info.notes_scroll.min(max);
    }

    /// Notes: a fixed header carrying the scroll affordance, over a scrollable
    /// body.
    fn draw_notes_block(
        &mut self,
        f: &mut Frame,
        header_rect: Rect,
        body_rect: Rect,
        notes_lines: Vec<Line<'_>>,
    ) {
        self.limit_notes_scroll(notes_lines.len(), body_rect.height);
        let can_scroll_up = self.info.notes_scroll > 0;
        let can_scroll_down = self
            .info
            .notes_max_scroll
            .is_some_and(|max| self.info.notes_scroll < max);
        let scroll_hint = if can_scroll_up && can_scroll_down {
            " ▲▼"
        } else if can_scroll_down {
            " ▼ more"
        } else if can_scroll_up {
            " ▲"
        } else {
            ""
        };
        let header = Paragraph::new(Line::from(vec![
            Span::styled(
                "Notes",
                Style::default()
                    .add_modifier(Modifier::UNDERLINED)
                    .fg(self.current_theme.text_tertiary),
            ),
            Span::styled(
                scroll_hint,
                Style::default().fg(self.current_theme.accent_primary),
            ),
        ]));
        f.render_widget(header, header_rect);
        f.render_widget(
            Paragraph::new(notes_lines).scroll((self.info.notes_scroll, 0)),
            body_rect,
        );
    }
}
