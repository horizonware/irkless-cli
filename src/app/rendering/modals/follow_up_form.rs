//! Follow-up editor overlay (`cli-task-options` design D6), drawn over the
//! task form while `TaskFormState::follow_up.editor` is open: the switches,
//! list, title / notes / due fields and a live preview of the expanded
//! title against the task being edited.

use chrono::Local;
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

use super::task_form::input_cursor_spans;
use crate::app::display::text_cursor::byte_cursor_to_char_index;
use crate::app::forms::follow_up::{FollowUpEditor, FollowUpField};
use crate::app::{App, SidebarItem, TaskFormState};
use crate::core::task_options::{TITLE_MAX, TokenSource, UNTITLED, expand_tokens};

const LABEL_WIDTH: usize = 17;

impl App {
    pub(super) fn render_follow_up_editor(&self, f: &mut ratatui::Frame, form: &TaskFormState) {
        let Some(editor) = form.follow_up.as_ref().and_then(|s| s.editor.as_ref()) else {
            return;
        };
        let t = self.current_theme;
        let area = Self::centered_rect_fixed(64, 16, f.area());
        f.render_widget(Clear, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(" Follow-up on completion ")
            .title_bottom(
                Line::from(" Tab=next  Space=toggle  ←→=list  Enter=done  Esc=cancel ").centered(),
            )
            .border_style(Style::default().fg(t.accent_hover))
            .style(Style::default().bg(t.bg_app));
        let inner = block.inner(area);
        f.render_widget(block, area);

        let mut lines: Vec<Line<'static>> = FollowUpField::ALL
            .iter()
            .map(|field| self.follow_up_field_line(editor, *field))
            .collect();
        lines.push(Line::from(""));
        let preview = follow_up_preview(self, form, &editor.title);
        lines.push(Line::from(vec![
            Span::styled(
                format!(" {:<LABEL_WIDTH$}", "Preview"),
                Style::default().fg(t.text_tertiary),
            ),
            Span::styled(preview, Style::default().fg(t.text_secondary)),
        ]));
        if let Some(message) = editor.error {
            lines.push(Line::from(Span::styled(
                format!(" {message}"),
                Style::default().fg(t.error),
            )));
        }
        f.render_widget(
            Paragraph::new(lines),
            Rect::new(inner.x, inner.y, inner.width, inner.height),
        );
    }

    fn follow_up_field_line(&self, editor: &FollowUpEditor, field: FollowUpField) -> Line<'static> {
        let t = self.current_theme;
        let active = editor.field == field;
        let dimmed = !editor.enabled && field != FollowUpField::Enabled;
        let label_style = if active {
            Style::default().fg(t.warning).add_modifier(Modifier::BOLD)
        } else if dimmed {
            Style::default().fg(t.text_tertiary)
        } else {
            Style::default().fg(t.text_secondary)
        };
        let value_style = if dimmed {
            Style::default().fg(t.text_tertiary)
        } else {
            Style::default().fg(t.text_primary)
        };
        let check = |on: bool| if on { "[x]" } else { "[ ]" }.to_string();
        let action = &editor.action;
        let (label, value) = match field {
            FollowUpField::Enabled => ("Follow-up", check(editor.enabled)),
            FollowUpField::List => ("List", format!("◂ {} ▸", action.gtd.label())),
            FollowUpField::Title => ("Title", editor.title.clone()),
            FollowUpField::Notes => ("Notes", editor.notes.clone()),
            FollowUpField::InheritProject => ("Inherit project", check(action.inherit.project)),
            FollowUpField::InheritArea => ("Inherit area", check(action.inherit.area)),
            FollowUpField::InheritTags => ("Inherit tags", check(action.inherit.tags)),
            FollowUpField::Flag => ("Flag", check(action.flagged)),
            FollowUpField::DueIn => ("Due in (days)", editor.due.clone()),
        };
        let mut spans = vec![Span::styled(format!(" {label:<LABEL_WIDTH$}"), label_style)];
        if active && field.is_text() {
            let cursor = byte_cursor_to_char_index(&value, editor.cursor);
            spans.extend(input_cursor_spans(&value, cursor, t, t.text_primary));
        } else {
            spans.push(Span::styled(value, value_style));
        }
        Line::from(spans)
    }
}

/// The title template expanded against the form's own task (today as the
/// completion date), as the follow-up would be titled if it completed now.
fn follow_up_preview(app: &App, form: &TaskFormState, template: &str) -> String {
    let notes: String = form.notes_state.lines.flatten(&Some('\n')).iter().collect();
    let (project, area) = match &form.location {
        Some(SidebarItem::Project(id)) => {
            let project = app.data.projects.iter().find(|p| &p.id == id);
            let area = project
                .and_then(|p| p.area_id.as_ref())
                .and_then(|aid| app.data.areas.iter().find(|a| &a.id == aid));
            (
                project.map(|p| p.name.clone()),
                area.map(|a| a.name.clone()),
            )
        }
        Some(SidebarItem::Area(id)) => (
            None,
            app.data
                .areas
                .iter()
                .find(|a| &a.id == id)
                .map(|a| a.name.clone()),
        ),
        _ => (None, None),
    };
    let today = Local::now().date_naive().format("%Y-%m-%d").to_string();
    let due = (!form.due_by.is_empty()).then(|| form.due_by.clone());
    let expanded = expand_tokens(
        template,
        &TokenSource {
            title: &form.title,
            notes: (!notes.is_empty()).then_some(notes.as_str()),
            project: project.as_deref(),
            area: area.as_deref(),
            due: due.as_deref(),
            completed_at: Some(&today),
        },
    );
    if expanded.is_empty() {
        UNTITLED.to_string()
    } else {
        expanded.chars().take(TITLE_MAX).collect()
    }
}
