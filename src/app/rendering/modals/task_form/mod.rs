//! Create / edit task modal.
//!
//! Layout: title + location across the top, tags + defer-until in the middle,
//! notes (vim-style editor) + due-by + options stacked on the right. Calendar
//! and tag-autocomplete are floated overlays. Module-private helpers build one
//! field each so `render_create_task_modal` stays a thin compositor.

mod popups;

use chrono::Local;
use edtui::{EditorTheme, EditorView};
use ratatui::{
    layout::{Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::app::display::text_cursor::byte_cursor_to_char_index;
use crate::app::{App, SidebarItem, TaskFormField, TaskFormState, hex_to_color};
use crate::core::nl_date::{self, DateInput};
use crate::emoji::normalize_emoji_for_display;
use crate::theme;

/// Layout rects produced by `create_task_modal_layout`. Stored on `App` for
/// mouse hit detection via `store_create_task_modal_rects`.
#[derive(Clone, Copy)]
struct CreateTaskModalLayout {
    popup: Rect,
    title: Rect,
    location: Rect,
    tags: Rect,
    defer_until: Rect,
    notes: Rect,
    due_by: Rect,
    options: Rect,
}

/// Build the styled spans that render a single-line text input with a
/// highlighted cursor cell. Shared between Title, Tags, Defer Until, and Due
/// By so each field renders the caret consistently. `char_cursor` is a
/// character index (convert from bytes with `byte_cursor_to_char_index`).
///
/// When the cursor sits past the end of the text (e.g. an empty field), the
/// helper still emits a single styled space so the caret is visible.
///
/// `fg` colours the text either side of the caret — normally
/// `theme.text_primary`, but the date fields switch it to the error colour
/// while their text doesn't resolve to a date.
pub(super) fn input_cursor_spans(
    text: &str,
    char_cursor: usize,
    theme: &theme::Theme,
    fg: Color,
) -> Vec<Span<'static>> {
    let before: String = text.chars().take(char_cursor).collect();
    let cursor_ch: String = text
        .chars()
        .nth(char_cursor)
        .map_or_else(|| " ".to_string(), |c| c.to_string());
    let after: String = text.chars().skip(char_cursor + 1).collect();
    vec![
        Span::styled(before, Style::default().fg(fg)),
        Span::styled(
            cursor_ch,
            Style::default().bg(theme.warning).fg(theme.bg_app),
        ),
        Span::styled(after, Style::default().fg(fg)),
    ]
}

impl App {
    fn create_task_modal_layout(area: Rect) -> CreateTaskModalLayout {
        let popup = Self::centered_rect(78, 40, area);
        let inner = popup.inner(Margin {
            horizontal: 1,
            vertical: 1,
        });

        let top_row = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
            .split(Rect::new(inner.x, inner.y, inner.width, 3));

        let mid_row = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
            .split(Rect::new(inner.x, inner.y + 3, inner.width, 3));

        let bottom_height = inner.height.saturating_sub(6);
        let bottom_row = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
            .split(Rect::new(inner.x, inner.y + 6, inner.width, bottom_height));

        let right_stack = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Length(7),
                Constraint::Min(0),
            ])
            .split(bottom_row[1]);

        CreateTaskModalLayout {
            popup,
            title: top_row[0],
            location: top_row[1],
            tags: mid_row[0],
            defer_until: mid_row[1],
            notes: bottom_row[0],
            due_by: right_stack[0],
            options: right_stack[1],
        }
    }

    const fn store_create_task_modal_rects(&mut self, layout: CreateTaskModalLayout) {
        self.modals.task_form_rects.popup = layout.popup;
        self.modals.task_form_rects.title = layout.title;
        self.modals.task_form_rects.location = layout.location;
        self.modals.task_form_rects.tags = layout.tags;
        self.modals.task_form_rects.defer = layout.defer_until;
        self.modals.task_form_rects.notes = layout.notes;
        self.modals.task_form_rects.due = layout.due_by;
        self.modals.task_form_rects.options = layout.options;
    }

    pub(super) fn task_form_field_block(&self, title: &str, active: bool) -> Block<'static> {
        let border_color = if active {
            self.current_theme.warning
        } else {
            self.current_theme.border_primary
        };
        let title_style = if active {
            Style::default()
                .fg(self.current_theme.warning)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(self.current_theme.text_tertiary)
        };
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color))
            .title(Span::styled(title.to_string(), title_style))
    }

    fn render_task_form_title(&self, f: &mut ratatui::Frame, form: &TaskFormState, rect: Rect) {
        let active = form.active_field == TaskFormField::Title;
        let inner_width = rect.width.saturating_sub(2) as usize;
        // Cursor position is a character index so multi-byte titles scroll by
        // visible columns instead of byte offsets.
        let cursor_pos = byte_cursor_to_char_index(&form.title, form.title_cursor);
        let scroll_offset = (cursor_pos + 1).saturating_sub(inner_width);
        let visible_title: String = form.title.chars().skip(scroll_offset).collect();
        let title_line = if active {
            let cursor_in_visible = cursor_pos.saturating_sub(scroll_offset);
            Line::from(input_cursor_spans(
                &visible_title,
                cursor_in_visible,
                self.current_theme,
                self.current_theme.text_primary,
            ))
        } else {
            Line::from(Span::styled(
                visible_title,
                Style::default().fg(self.current_theme.text_primary),
            ))
        };
        f.render_widget(
            Paragraph::new(title_line)
                .block(self.task_form_field_block(" \u{F0BC4} Title ", active)),
            rect,
        );
    }

    fn render_task_form_location(&self, f: &mut ratatui::Frame, form: &TaskFormState, rect: Rect) {
        let active = form.active_field == TaskFormField::Location;
        let location_text = match &form.location {
            Some(SidebarItem::Inbox) => "\u{F01FC} Inbox".to_string(),
            Some(SidebarItem::Today) => "\u{F04CE} Today".to_string(),
            Some(SidebarItem::Plan(id)) => {
                self.data.plans.iter().find(|p| p.id == *id).map_or_else(
                    || "\u{F04CE} Today".to_string(),
                    crate::app::task_logic::plan_view::plan_label,
                )
            }
            Some(SidebarItem::SomedayMaybe) => "\u{F0766} Someday/Maybe".to_string(),
            Some(SidebarItem::WaitingFor) => "\u{F0553} Waiting For".to_string(),
            Some(SidebarItem::Delegated) => "\u{F0004} Delegated".to_string(),
            Some(SidebarItem::Project(id)) => {
                self.data.projects.iter().find(|p| &p.id == id).map_or_else(
                    || "\u{F0927} Project".to_string(),
                    |p| format!("\u{F0927} {}", normalize_emoji_for_display(&p.name)),
                )
            }
            Some(SidebarItem::Area(id)) => {
                self.data.areas.iter().find(|a| &a.id == id).map_or_else(
                    || "\u{F0927} Area".to_string(),
                    |a| format!("\u{F0927} {}", normalize_emoji_for_display(&a.name)),
                )
            }
            _ => "\u{F01FC} Inbox".to_string(),
        };
        let loc_fg = if matches!(form.location, Some(SidebarItem::Inbox)) {
            self.current_theme.task_ring_default
        } else {
            self.current_theme.text_primary
        };
        f.render_widget(
            Paragraph::new(location_text)
                .style(Style::default().fg(loc_fg))
                .block(self.task_form_field_block(" \u{F0927} Location ", active)),
            rect,
        );
    }

    fn render_task_form_tags(&self, f: &mut ratatui::Frame, form: &TaskFormState, rect: Rect) {
        let active = form.active_field == TaskFormField::Tags;
        let mut tag_spans: Vec<Span> = Vec::new();
        for tag in &form.selected_tags {
            let bg = hex_to_color(tag.display_color().unwrap_or("#6b7280"))
                .unwrap_or(self.current_theme.text_tertiary);
            let fg = hex_to_color(tag.text_color.as_deref().unwrap_or("#ffffff"))
                .unwrap_or(self.current_theme.text_primary);
            tag_spans.push(Span::styled(
                format!(" {} ", tag.name),
                Style::default().bg(bg).fg(fg),
            ));
            tag_spans.push(Span::raw(" "));
        }
        let input_spans = if active {
            let cursor = byte_cursor_to_char_index(&form.tag_input, form.tag_input_cursor);
            input_cursor_spans(
                &form.tag_input,
                cursor,
                self.current_theme,
                self.current_theme.text_primary,
            )
        } else {
            vec![Span::styled(
                form.tag_input.clone(),
                Style::default().fg(self.current_theme.text_primary),
            )]
        };
        tag_spans.extend(input_spans);
        f.render_widget(
            Paragraph::new(Line::from(tag_spans))
                .block(self.task_form_field_block(" \u{F02B} Tags ", active)),
            rect,
        );
    }

    /// One date field's line: the raw text as typed, plus a dim `→ Tue 4 Aug`
    /// hint of what it resolves to.
    ///
    /// The field holds free text (`next tuesday`, `in 3 days`, `2026-08-04`)
    /// for as long as the modal is open — see [`crate::core::nl_date`]. Text
    /// that resolves to nothing is painted in the error colour, which is the
    /// same condition that refuses the save. The hint is suppressed while the
    /// calendar overlay covers the field, and when the text is already the ISO
    /// date it resolves to (nothing to add).
    fn task_form_date_line(
        &self,
        value: &str,
        cursor: usize,
        active: bool,
        show_calendar: bool,
    ) -> Line<'static> {
        let today = Local::now().date_naive();
        let interpreted = nl_date::interpret(value, today);
        let value_fg = if matches!(interpreted, DateInput::Unparsed) {
            self.current_theme.error
        } else {
            self.current_theme.text_primary
        };

        let mut spans = if active && !show_calendar {
            let cursor = byte_cursor_to_char_index(value, cursor);
            input_cursor_spans(value, cursor, self.current_theme, value_fg)
        } else if value.is_empty() {
            if active {
                vec![Span::styled(
                    " ",
                    Style::default()
                        .bg(self.current_theme.warning)
                        .fg(self.current_theme.bg_app),
                )]
            } else {
                vec![Span::styled(
                    "next tuesday  (Enter=cal)",
                    Style::default().fg(self.current_theme.accent_subtle),
                )]
            }
        } else {
            vec![Span::styled(
                value.to_string(),
                Style::default().fg(value_fg),
            )]
        };

        if !show_calendar
            && let DateInput::Resolved(date) = interpreted
            && value.trim() != nl_date::to_iso(date)
        {
            spans.push(Span::styled(
                format!("  \u{2192} {}", nl_date::hint_label(date, today)),
                Style::default().fg(self.current_theme.accent_subtle),
            ));
        }
        Line::from(spans)
    }

    fn render_task_form_dates(
        &self,
        f: &mut ratatui::Frame,
        form: &TaskFormState,
        layout: CreateTaskModalLayout,
    ) {
        let defer_active = form.active_field == TaskFormField::DeferUntil;
        let defer_line = self.task_form_date_line(
            &form.defer_until,
            form.defer_cursor,
            defer_active,
            form.show_calendar,
        );
        f.render_widget(
            Paragraph::new(defer_line)
                .block(self.task_form_field_block(" \u{F00ED} Defer Until ", defer_active)),
            layout.defer_until,
        );

        let due_active = form.active_field == TaskFormField::DueBy;
        let due_line = self.task_form_date_line(
            &form.due_by,
            form.due_cursor,
            due_active,
            form.show_calendar,
        );
        f.render_widget(
            Paragraph::new(due_line)
                .block(self.task_form_field_block(" \u{F00ED} Due By ", due_active)),
            layout.due_by,
        );
    }

    fn render_task_form_notes(&self, f: &mut ratatui::Frame, form: &mut TaskFormState, rect: Rect) {
        let active = form.active_field == TaskFormField::Notes;
        let vim_mode = match form.notes_state.mode {
            edtui::EditorMode::Normal => "NORMAL",
            edtui::EditorMode::Insert => "INSERT",
            edtui::EditorMode::Visual => "VISUAL",
            edtui::EditorMode::Search => "SEARCH",
        };
        let notes_title = if active {
            format!(" \u{F09A8} Notes [{vim_mode}] ")
        } else {
            " \u{F09A8} Notes ".to_string()
        };
        let notes_block = self.task_form_field_block(&notes_title, active);
        let notes_inner = notes_block.inner(rect);
        f.render_widget(notes_block, rect);
        let theme = EditorTheme::default()
            .base(
                Style::default()
                    .bg(self.current_theme.bg_app)
                    .fg(self.current_theme.text_primary),
            )
            .cursor_style(
                Style::default()
                    .bg(self.current_theme.warning)
                    .fg(self.current_theme.bg_app),
            )
            .selection_style(
                Style::default()
                    .bg(self.current_theme.bg_selected)
                    .fg(self.current_theme.text_primary),
            )
            .hide_status_line();
        let editor = EditorView::new(&mut form.notes_state)
            .theme(theme)
            .wrap(true);
        f.render_widget(editor, notes_inner);
    }

    fn render_task_form_options(&self, f: &mut ratatui::Frame, form: &TaskFormState, rect: Rect) {
        let flagged_active = form.active_field == TaskFormField::Flagged;
        let today_active = form.active_field == TaskFormField::Today;
        let independent_active = form.active_field == TaskFormField::Independent;
        let follow_up_active = form.active_field == TaskFormField::FollowUp;
        let repeat_active = form.active_field == TaskFormField::Repeat;
        let opt_active = flagged_active
            || today_active
            || independent_active
            || follow_up_active
            || repeat_active;
        let opt_border = if opt_active {
            self.current_theme.warning
        } else {
            self.current_theme.border_primary
        };
        let opt_title_clr = if opt_active {
            self.current_theme.warning
        } else {
            self.current_theme.text_tertiary
        };
        let options_block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(opt_border))
            .title(Span::styled(
                " Options ",
                Style::default().fg(opt_title_clr),
            ));
        let options_inner = options_block.inner(rect);
        f.render_widget(options_block, rect);

        let flag_icon = if form.is_flagged {
            "\u{F0E4E}"
        } else {
            "\u{F0130}"
        };
        let flag_line = format!(" \u{F0240} Flagged   {flag_icon}");
        let flag_style = if flagged_active {
            Style::default()
                .fg(self.current_theme.task_ring_flagged)
                .add_modifier(Modifier::BOLD)
        } else if form.is_flagged {
            Style::default().fg(self.current_theme.task_ring_flagged)
        } else {
            Style::default().fg(self.current_theme.text_tertiary)
        };
        if options_inner.height >= 1 {
            f.render_widget(
                Paragraph::new(flag_line).style(flag_style),
                Rect::new(options_inner.x, options_inner.y, options_inner.width, 1),
            );
        }

        let today_icon = if form.is_today {
            "\u{F0E4E}"
        } else {
            "\u{F0130}"
        };
        let today_line = format!(" \u{F04CE} Today     {today_icon}");
        let today_st = if today_active {
            Style::default()
                .fg(self.current_theme.warning)
                .add_modifier(Modifier::BOLD)
        } else if form.is_today {
            Style::default().fg(self.current_theme.warning)
        } else {
            Style::default().fg(self.current_theme.text_tertiary)
        };
        if options_inner.height >= 2 {
            f.render_widget(
                Paragraph::new(today_line).style(today_st),
                Rect::new(options_inner.x, options_inner.y + 1, options_inner.width, 1),
            );
        }

        // "Subtasks complete parent": top-level tasks being edited only.
        if let Some(independent) = form.completion_independent
            && options_inner.height >= 3
        {
            let mode = if independent { "Independent" } else { "Mirror" };
            let line = format!(" \u{21B3} Subtasks complete parent: {mode}");
            let style = if independent_active {
                Style::default()
                    .fg(self.current_theme.warning)
                    .add_modifier(Modifier::BOLD)
            } else if independent {
                Style::default().fg(self.current_theme.text_primary)
            } else {
                Style::default().fg(self.current_theme.text_tertiary)
            };
            f.render_widget(
                Paragraph::new(line).style(style),
                Rect::new(options_inner.x, options_inner.y + 2, options_inner.width, 1),
            );
        }

        // "Follow-up": non-header tasks in the full form.
        let row = form.follow_up_row();
        if let Some(state) = &form.follow_up
            && options_inner.height > row
        {
            let line = format!(" \u{21AA} Follow-up: {}", state.summary());
            let style = if follow_up_active {
                Style::default()
                    .fg(self.current_theme.warning)
                    .add_modifier(Modifier::BOLD)
            } else if state.enabled {
                Style::default().fg(self.current_theme.text_primary)
            } else {
                Style::default().fg(self.current_theme.text_tertiary)
            };
            f.render_widget(
                Paragraph::new(line).style(style),
                Rect::new(
                    options_inner.x,
                    options_inner.y + row,
                    options_inner.width,
                    1,
                ),
            );
        }
    }

    /// The Repeat row under the follow-up line: the task's rule summary, or
    /// `none`; Enter opens the Repeat editor.
    fn render_task_form_repeat_row(
        &self,
        f: &mut ratatui::Frame,
        form: &TaskFormState,
        rect: Rect,
    ) {
        let inner = Block::default().borders(Borders::ALL).inner(rect);
        let row = form.repeat_row_index();
        if !form.repeat_row.offered || inner.height <= row {
            return;
        }
        let summary = form
            .editing_task_id
            .as_ref()
            .and_then(|id| self.data.tasks.iter().find(|t| &t.id == id))
            .and_then(|task| self.repeat_summary_of(task));
        let active = form.active_field == TaskFormField::Repeat;
        let line = format!(" \u{21BB} Repeat: {}", summary.as_deref().unwrap_or("none"));
        let style = if active {
            Style::default()
                .fg(self.current_theme.warning)
                .add_modifier(Modifier::BOLD)
        } else if summary.is_some() {
            Style::default().fg(self.current_theme.text_primary)
        } else {
            Style::default().fg(self.current_theme.text_tertiary)
        };
        f.render_widget(
            Paragraph::new(line).style(style),
            Rect::new(inner.x, inner.y + row, inner.width, 1),
        );
    }

    pub(crate) fn render_create_task_modal(&mut self, f: &mut ratatui::Frame) {
        let Some(mut form) = self.modals.task_form.take() else {
            return;
        };
        let is_editing = form.editing_task_id.is_some();
        let modal_title = if is_editing {
            " \u{F0BC4} Edit Task "
        } else if matches!(form.location, Some(SidebarItem::Inbox)) {
            " \u{F0BC4} New Task "
        } else {
            " \u{F0BC4} New Task Here "
        };

        let layout = Self::create_task_modal_layout(f.area());
        let popup_area = layout.popup;
        self.store_create_task_modal_rects(layout);
        f.render_widget(ratatui::widgets::Clear, popup_area);

        let main_block = Block::default()
            .borders(Borders::ALL)
            .title(modal_title)
            .title_bottom(Line::from(" Tab=next  Ctrl+S=save  Esc=cancel ").centered())
            .border_style(Style::default().fg(self.current_theme.accent_hover))
            .style(Style::default().bg(self.current_theme.bg_app));
        f.render_widget(main_block, popup_area);

        self.render_task_form_title(f, &form, layout.title);
        self.render_task_form_location(f, &form, layout.location);
        self.render_task_form_tags(f, &form, layout.tags);
        self.render_task_form_dates(f, &form, layout);
        self.render_task_form_notes(f, &mut form, layout.notes);
        self.render_task_form_options(f, &form, layout.options);
        self.render_task_form_repeat_row(f, &form, layout.options);

        // Overlays, drawn over the fields they belong to.
        self.render_task_form_tag_dropdown(f, &form, layout);
        self.render_task_form_calendar(f, &form, layout);
        self.render_task_form_location_picker(f, &form, layout);
        self.render_follow_up_editor(f, &form);

        self.modals.task_form = Some(form);
    }
}
