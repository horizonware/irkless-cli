//! Rendering: top-level layout glue + a few in-file helpers shared by sibling
//! submodules.
//!
//! Structure (one submodule per pane / modal / overlay):
//! - `ui()` (this file)  — main `App::ui` layout, plus `centered_rect*` and
//!   `render_move_target_item` helpers used by multiple modals
//! - `info`              — right pane (selected-task detail)
//! - `modals`            — task form, move, confirm-delete, create-entity, quick add
//! - `overlays`          — leap labels, help, theme picker
//! - `sidebar`           — left pane (lists / tags / review / forecast / logbook)
//! - `status_bar`        — profile + sync status row pinned to the bottom
//! - `tasks`             — centre pane (task list + headers + forecast strip)
//!
//! `leap_hint_line` and `drag_hint_line` live here because both the sidebar
//! and the task pane render them, so they share a single source of truth.

mod info;
mod modals;
mod on_screen;
mod overlays;
mod sidebar;
mod status_bar;
mod tasks;
#[cfg(test)]
mod tiny_window_tests;

use super::{App, InputMode, MoveTarget, completion_to_circle};
use crate::core::sanitize::strip_bidi_overrides;
use crate::emoji::normalize_emoji_for_display;
use crate::theme;

use ratatui::{
    Frame,
    buffer::Buffer,
    layout::{Constraint, Direction, Layout, Margin, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, ListItem, Paragraph},
};

/// Take bidi embeddings, overrides and isolates out of a drawn frame. Titles
/// and notes can carry them, and they would reorder the text after them, even
/// in other panes. Letters and the marks right-to-left text uses stay.
fn strip_bidi_controls(buf: &mut Buffer) {
    for cell in &mut buf.content {
        if let Some(symbol) = strip_bidi_overrides(cell.symbol()) {
            cell.set_symbol(if symbol.is_empty() { " " } else { &symbol });
        }
    }
}

/// Leap-mode footer hint shown in place of the normal shortcut list while
/// `;`-leap is active. Displays the typed prefix padded to 2 with `_`.
fn leap_hint_line(theme: &theme::Theme, typed: &str) -> Line<'static> {
    let key = Style::default().fg(theme.warning);
    let label = Style::default().fg(theme.text_secondary);
    let typed_chars: String = typed.chars().take(2).collect();
    let pad = "_".repeat(2usize.saturating_sub(typed_chars.chars().count()));
    let buf = format!(" Leap: {typed_chars}{pad}  ");
    Line::from(vec![
        Span::styled(buf, key),
        Span::styled("Esc", key),
        Span::styled(" Cancel ", label),
    ])
}

/// Drag-mode footer hints shown in place of the normal shortcut list while a
/// reorder drag is active.
fn drag_hint_line(theme: &theme::Theme) -> Line<'static> {
    let key = Style::default().fg(theme.warning);
    let label = Style::default().fg(theme.text_secondary);
    Line::from(vec![
        Span::styled(" j/k", key),
        Span::styled(" Move  ", label),
        Span::styled("l/h", key),
        Span::styled(" Nest  ", label),
        Span::styled("\u{21B5}", key),
        Span::styled(" Drop  ", label),
        Span::styled("Esc", key),
        Span::styled(" Cancel ", label),
    ])
}

impl App {
    /// Like `centered_rect`, but sizes in absolute cells (width, height) rather
    /// than percentages — used for compact popups such as the header-create modal.
    pub(crate) fn centered_rect_fixed(width: u16, height: u16, r: Rect) -> Rect {
        let w = width.min(r.width);
        let h = height.min(r.height);
        let x = r.x + r.width.saturating_sub(w) / 2;
        let y = r.y + r.height.saturating_sub(h) / 2;
        Rect {
            x,
            y,
            width: w,
            height: h,
        }
    }

    pub(crate) fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
        let popup_layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Percentage((100 - percent_y) / 2),
                Constraint::Percentage(percent_y),
                Constraint::Percentage((100 - percent_y) / 2),
            ])
            .split(r);

        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage((100 - percent_x) / 2),
                Constraint::Percentage(percent_x),
                Constraint::Percentage((100 - percent_x) / 2),
            ])
            .split(popup_layout[1])[1]
    }

    pub(crate) fn render_move_target_item(
        &self,
        item_i: usize,
        item: &MoveTarget,
        is_selected: bool,
        selected_style: Style,
    ) -> ListItem<'static> {
        match item {
            MoveTarget::Inbox => {
                let style = if is_selected {
                    selected_style
                } else {
                    Style::default().fg(self.current_theme.accent_primary)
                };
                ListItem::new(Line::from(vec![
                    Span::styled("  \u{F01C} ", style),
                    Span::styled("Inbox", style),
                ]))
            }
            MoveTarget::NoProject => {
                let style = if is_selected {
                    selected_style
                } else {
                    Style::default().fg(self.current_theme.text_tertiary)
                };
                ListItem::new(Line::from(vec![
                    Span::styled("  ○ ", style),
                    Span::styled("No Project / Area", style),
                ]))
            }
            MoveTarget::Area(_, name) => {
                let style = if is_selected {
                    selected_style
                } else {
                    Style::default()
                        .fg(self.current_theme.info)
                        .add_modifier(Modifier::BOLD)
                };
                ListItem::new(Line::from(vec![
                    Span::styled("  \u{F03D7} ", style),
                    Span::styled(normalize_emoji_for_display(name), style),
                ]))
            }
            MoveTarget::Project(id, name, area_name) => {
                let is_last = self.is_last_project_in_area(item_i);
                let connector = if is_last { "└ " } else { "├ " };
                let style = if is_selected {
                    selected_style
                } else {
                    Style::default().fg(self.current_theme.warning)
                };
                let completion = self.get_project_completion(id);
                let circle = completion_to_circle(completion);
                let mut spans = vec![
                    Span::styled(
                        format!("   {connector}"),
                        Style::default().fg(self.current_theme.text_tertiary),
                    ),
                    Span::styled(format!("{circle} "), style),
                    Span::styled(normalize_emoji_for_display(name), style),
                ];
                if let Some(area) = area_name {
                    spans.push(Span::styled(
                        format!("  ({})", normalize_emoji_for_display(area)),
                        Style::default().fg(self.current_theme.text_tertiary),
                    ));
                }
                ListItem::new(Line::from(spans))
            }
        }
    }

    pub(crate) fn ui(&mut self, f: &mut Frame) {
        // Paint entire frame with theme background
        f.render_widget(
            Block::default().style(Style::default().bg(self.current_theme.bg_app)),
            f.area(),
        );
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(0),
                Constraint::Length(if self.filters.input.is_empty() { 0 } else { 3 }),
            ])
            .split(f.area());

        let layout = self.column_layout;
        let main_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(u16::from(layout.sidebar_pct)),
                Constraint::Percentage(u16::from(layout.tasks_pct())),
                Constraint::Percentage(u16::from(layout.info_pct)),
            ])
            .split(chunks[0]);

        // Store pane rects for mouse hit-testing
        self.rects.sidebar = main_chunks[0];
        self.rects.tasks = main_chunks[1];
        self.rects.info = main_chunks[2];

        self.render_sidebar(f, main_chunks[0]);
        let rows = self.render_tasks(f, main_chunks[1]);
        self.render_info(f, main_chunks[2], &rows);
        // Inside the border, above the pane's status bar.
        let mut inner = main_chunks[2].inner(Margin::new(1, 1));
        inner.height = inner.height.saturating_sub(1);
        self.find_image_space(f, inner);

        // Leap overlay (vim-sneak): highlight 2-char matches + label chars.
        // Drawn after the three panes so it sits on top of the rendered list
        // cells but below any modal popups further down in this function.
        if matches!(self.input_mode, InputMode::Leap) {
            self.render_leap_overlay(f);
        }

        self.render_mode_overlay(f);
        self.render_inline_tag_picker(f);

        if !self.filters.input.is_empty() {
            let input = Paragraph::new(format!("Filter: {}", self.filters.input))
                .style(Style::default().fg(self.current_theme.info))
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title("Filter Active"),
                );
            f.render_widget(input, chunks[1]);
        }

        // Which-key hints: above the panes and modals (a chord can be pending
        // while a modal is open), below the help and theme overlays, which are
        // themselves keyboard guidance and would only be talking over it.
        self.render_which_key_panel(f);

        // Help overlay (topmost layer)
        if self.show_help {
            self.render_help_modal(f);
        }

        // Theme picker overlay (topmost layer)
        if self.theme_picker.visible {
            self.render_theme_picker(f);
        }

        self.render_emoji_picker_overlay(f);

        strip_bidi_controls(f.buffer_mut());
        self.settle_image(f.buffer_mut());
    }

    /// The one-at-a-time overlay for the current input mode: the notes and
    /// search popups, then each modal. Order matches the old if/else chain.
    fn render_mode_overlay(&mut self, f: &mut Frame) {
        if matches!(self.input_mode, InputMode::EditingNotes) {
            self.render_notes_popup(f);
        } else if matches!(self.input_mode, InputMode::Search) {
            self.render_search_popup(f);
        } else if matches!(self.input_mode, InputMode::CreateTask)
            || (matches!(self.input_mode, InputMode::EmojiPicker)
                && matches!(self.modals.emoji_return_mode, Some(InputMode::CreateTask)))
        {
            self.render_create_task_modal(f);
        } else if matches!(self.input_mode, InputMode::Capture) {
            self.render_capture_overlay(f);
        } else if matches!(self.input_mode, InputMode::MoveTask) {
            self.render_move_modal(f);
        } else if matches!(self.input_mode, InputMode::QuickAdd) {
            self.render_quick_add_modal(f);
        } else if matches!(
            self.input_mode,
            InputMode::CreateArea | InputMode::CreateProject | InputMode::CreateHeader
        ) {
            self.render_create_entity_modal(f);
        } else if matches!(self.input_mode, InputMode::AreaForm) {
            self.render_area_form_modal(f);
        } else if matches!(self.input_mode, InputMode::ProjectForm) {
            self.render_project_form_modal(f);
        } else if matches!(self.input_mode, InputMode::TagForm) {
            self.render_tag_form_modal(f);
        } else if matches!(self.input_mode, InputMode::CollectionForm) {
            self.render_collection_form_modal(f);
        } else if matches!(self.input_mode, InputMode::ConfirmDelete) {
            self.render_confirm_delete_modal(f);
        } else if matches!(self.input_mode, InputMode::CompleteProject) {
            self.render_complete_project_modal(f);
        } else if matches!(self.input_mode, InputMode::CompleteParent) {
            self.render_complete_parent_modal(f);
        } else if matches!(self.input_mode, InputMode::DeferPrompt) {
            self.render_defer_prompt(f);
        } else if matches!(self.input_mode, InputMode::RepeatForm) {
            self.render_repeat_form(f);
        } else if matches!(self.input_mode, InputMode::AttachPrompt) {
            self.render_attach_prompt(f);
        } else if matches!(self.input_mode, InputMode::AttachmentViewer) {
            self.render_attachment_viewer(f);
        } else if matches!(self.input_mode, InputMode::PlanPicker) {
            self.render_plan_picker(f);
        } else if matches!(self.input_mode, InputMode::PlanCreate) {
            self.render_plan_create(f);
        } else if matches!(self.input_mode, InputMode::TagJump) {
            self.render_tag_jump(f);
        }
    }
}
