//! Project edit form (`InputMode::ProjectForm`): name, notes (vim-style
//! editor), start + due, flag + review interval, area. Field blocks and the
//! caret come from the task form so both forms look alike.

use chrono::Local;
use edtui::{EditorTheme, EditorView};
use ratatui::{
    layout::{Constraint, Direction, Layout, Margin, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use super::task_form::input_cursor_spans;
use crate::app::display::text_cursor::byte_cursor_to_char_index;
use crate::app::forms::project_form::{LineField, parse_review_interval};
use crate::app::{App, ProjectFormField, ProjectFormState};
use crate::core::nl_date::{self, DateInput};

impl App {
    pub(crate) fn render_project_form_modal(&mut self, f: &mut ratatui::Frame) {
        let Some(mut form) = self.modals.project_form.take() else {
            return;
        };
        let t = self.current_theme;
        let popup = Self::centered_rect_fixed(72, 22, f.area());
        f.render_widget(ratatui::widgets::Clear, popup);
        f.render_widget(
            Block::default()
                .borders(Borders::ALL)
                .title(" \u{F0645} Edit Project ")
                .title_bottom(
                    Line::from(" Tab=next  Enter/Ctrl+S=save  Space=toggle  j/k=area  Esc=cancel ")
                        .centered(),
                )
                .border_style(Style::default().fg(t.accent_hover))
                .style(Style::default().bg(t.bg_app)),
            popup,
        );
        let inner = popup.inner(Margin {
            horizontal: 1,
            vertical: 1,
        });
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Min(4),
                Constraint::Length(3),
                Constraint::Length(3),
                Constraint::Length(3),
            ])
            .split(inner);
        let halves = |r: Rect| {
            Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(r)
        };

        let name = self.project_line(&form, ProjectFormField::Name, &form.name, None);
        self.project_field(f, &form, ProjectFormField::Name, " Name ", name, rows[0]);
        self.render_project_form_notes(f, &mut form, rows[1]);

        let dates = halves(rows[2]);
        for (field, title, value, rect) in [
            (
                ProjectFormField::Start,
                " \u{F00ED} Start ",
                &form.start,
                dates[0],
            ),
            (
                ProjectFormField::Due,
                " \u{F00ED} Due ",
                &form.due,
                dates[1],
            ),
        ] {
            let line = self.project_line(&form, field, value, Some(date_hint(&value.text)));
            self.project_field(f, &form, field, title, line, rect);
        }

        let flag_review = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(30),
                Constraint::Percentage(30),
                Constraint::Percentage(40),
            ])
            .split(rows[3]);
        let flag = Line::from(Span::styled(
            if form.flagged {
                "\u{F023B} Flagged"
            } else {
                "\u{F023A} Not flagged"
            },
            Style::default().fg(if form.flagged {
                t.task_ring_flagged
            } else {
                t.text_tertiary
            }),
        ));
        self.project_field(
            f,
            &form,
            ProjectFormField::Flagged,
            " Flag ",
            flag,
            flag_review[0],
        );
        let someday = Line::from(Span::styled(
            if form.someday {
                "\u{263E} Someday"
            } else {
                "Not Someday"
            },
            Style::default().fg(if form.someday {
                t.accent_hover
            } else {
                t.text_tertiary
            }),
        ));
        self.project_field(
            f,
            &form,
            ProjectFormField::Someday,
            " Someday ",
            someday,
            flag_review[1],
        );
        let review_hint = match parse_review_interval(&form.review.text) {
            Some(days) => format!("  \u{2192} {days} days"),
            None => "  14, 2w, 1m".to_string(),
        };
        let review = self.project_line(
            &form,
            ProjectFormField::Review,
            &form.review,
            Some(review_hint),
        );
        self.project_field(
            f,
            &form,
            ProjectFormField::Review,
            " Review every ",
            review,
            flag_review[2],
        );

        let area_label = form
            .areas
            .get(form.area_index)
            .map_or("No area", |(_, label)| label.as_str());
        let area = Line::from(vec![
            Span::styled("\u{2039} ", Style::default().fg(t.text_tertiary)),
            Span::styled(area_label.to_string(), Style::default().fg(t.text_primary)),
            Span::styled(" \u{203A}", Style::default().fg(t.text_tertiary)),
        ]);
        self.project_field(f, &form, ProjectFormField::Area, " Area ", area, rows[4]);

        self.modals.project_form = Some(form);
    }

    /// One bordered field; a field a refused save pointed at gets the error
    /// colour.
    fn project_field(
        &self,
        f: &mut ratatui::Frame,
        form: &ProjectFormState,
        field: ProjectFormField,
        title: &str,
        line: Line<'static>,
        rect: Rect,
    ) {
        let mut block = self.task_form_field_block(title, form.field == field);
        if form.error.as_ref().is_some_and(|(bad, _)| *bad == field) {
            block = block.border_style(Style::default().fg(self.current_theme.error));
        }
        f.render_widget(Paragraph::new(line).block(block), rect);
    }

    /// A single-line value, with the caret when focused and a dim hint after.
    fn project_line(
        &self,
        form: &ProjectFormState,
        field: ProjectFormField,
        value: &LineField,
        hint: Option<String>,
    ) -> Line<'static> {
        let t = self.current_theme;
        let fg = if hint.as_deref() == Some(UNREADABLE) {
            t.error
        } else {
            t.text_primary
        };
        let mut spans = if form.field == field {
            let cursor = byte_cursor_to_char_index(&value.text, value.cursor);
            input_cursor_spans(&value.text, cursor, t, fg)
        } else {
            vec![Span::styled(value.text.clone(), Style::default().fg(fg))]
        };
        if let Some(hint) = hint.filter(|h| !h.is_empty()) {
            spans.push(Span::styled(hint, Style::default().fg(t.accent_subtle)));
        }
        Line::from(spans)
    }

    fn render_project_form_notes(
        &self,
        f: &mut ratatui::Frame,
        form: &mut ProjectFormState,
        rect: Rect,
    ) {
        let active = form.field == ProjectFormField::Notes;
        let title = if active {
            let mode = match form.notes_state.mode {
                edtui::EditorMode::Normal => "NORMAL",
                edtui::EditorMode::Insert => "INSERT",
                edtui::EditorMode::Visual => "VISUAL",
                edtui::EditorMode::Search => "SEARCH",
            };
            format!(" \u{F09A8} Notes [{mode}] ")
        } else {
            " \u{F09A8} Notes ".to_string()
        };
        let block = self.task_form_field_block(&title, active);
        let inner = block.inner(rect);
        f.render_widget(block, rect);
        let t = self.current_theme;
        let theme = EditorTheme::default()
            .base(Style::default().bg(t.bg_app).fg(t.text_primary))
            .cursor_style(Style::default().bg(t.warning).fg(t.bg_app))
            .selection_style(Style::default().bg(t.bg_selected).fg(t.text_primary))
            .hide_status_line();
        f.render_widget(
            EditorView::new(&mut form.notes_state)
                .theme(theme)
                .wrap(true),
            inner,
        );
    }
}

const UNREADABLE: &str = "  can't read";

/// `→ Fri 7 Nov` for natural-language text, nothing for blank or an ISO date
/// already, `can't read` otherwise.
fn date_hint(text: &str) -> String {
    let today = Local::now().date_naive();
    match nl_date::interpret(text, today) {
        DateInput::Empty => String::new(),
        DateInput::Resolved(date) if text.trim() == nl_date::to_iso(date) => String::new(),
        DateInput::Resolved(date) => format!("  \u{2192} {}", nl_date::hint_label(date, today)),
        DateInput::Unparsed => UNREADABLE.to_string(),
    }
}
