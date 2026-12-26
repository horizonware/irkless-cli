//! Collection create/edit modal (`InputMode::CollectionForm`): name field,
//! match-logic toggle, the rule list with human-readable summaries, action
//! buttons, and the rule-picker overlay (field / operator / compact / value
//! stages) rendered on top while `form.picker` is `Some`.

use ratatui::{
    layout::{Constraint, Direction, Layout, Margin, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, Paragraph},
};
use serde_json::Value;

use crate::app::display::text_cursor::byte_cursor_to_char_index;
use crate::app::forms::collection_form::{COMPLETION_CHOICES, RulePicker};
use crate::app::{App, CollectionFormFocus, CollectionFormState, PickerStage};
use crate::core::collection_rules::{
    DATE_UNITS, FilterField, FilterRule, compact_options, operator_label,
};

impl App {
    pub(crate) fn render_collection_form_modal(&mut self, f: &mut ratatui::Frame) {
        let Some(form) = &self.modals.collection_form else {
            return;
        };
        let t = self.current_theme;
        let is_edit = form.editing_id.is_some();
        let modal_title = if is_edit {
            "  Edit Collection "
        } else {
            "  New Collection "
        };

        let popup_area = Self::centered_rect(60, 70, f.area());
        f.render_widget(Clear, popup_area);

        let footer = match &form.error {
            Some(error) => format!(" {error} "),
            None => {
                " Tab=next  Enter=open/toggle  d=remove rule  Ctrl+S=save  Esc=cancel ".to_string()
            }
        };
        let footer_style = if form.error.is_some() {
            Style::default().fg(t.error)
        } else {
            Style::default().fg(t.text_tertiary)
        };
        let main_block = Block::default()
            .borders(Borders::ALL)
            .title(modal_title)
            .title_bottom(Line::from(Span::styled(footer, footer_style)).centered())
            .border_style(Style::default().fg(t.accent_hover))
            .style(Style::default().bg(t.bg_app));
        f.render_widget(main_block, popup_area);

        let inner = popup_area.inner(Margin {
            horizontal: 1,
            vertical: 1,
        });
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Name + Match logic
                Constraint::Min(3),    // Rules
                Constraint::Length(1), // Buttons
            ])
            .split(inner);

        self.render_collection_top_row(f, form, chunks[0]);
        self.render_collection_rules(f, form, chunks[1]);
        self.render_collection_buttons(f, form, chunks[2], is_edit);

        // -- Picker overlay ---------------------------------------------------
        if form.picker.is_some() {
            self.render_collection_picker(f, popup_area);
        }
    }

    /// A bordered field block, highlighted while that field has focus.
    fn collection_field_block(&self, title: &str, active: bool) -> Block<'static> {
        let t = self.current_theme;
        let border_color = if active { t.warning } else { t.border_primary };
        let title_style = if active {
            Style::default().fg(t.warning).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(t.text_tertiary)
        };
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color))
            .title(Span::styled(title.to_string(), title_style))
    }

    /// Row 1 — the name field (with inline cursor) and the match-logic toggle.
    fn render_collection_top_row(
        &self,
        f: &mut ratatui::Frame,
        form: &CollectionFormState,
        rect: Rect,
    ) {
        let t = self.current_theme;
        let top = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(20), Constraint::Length(16)])
            .split(rect);

        let name_active = form.focus == CollectionFormFocus::Name;
        let name_line = if name_active {
            // Byte cursor → char index for the char walk.
            let cursor = byte_cursor_to_char_index(&form.name, form.name_cursor);
            let before: String = form.name.chars().take(cursor).collect();
            let cursor_ch: String = form
                .name
                .chars()
                .nth(cursor)
                .map_or(" ".to_string(), |c| c.to_string());
            let after: String = form.name.chars().skip(cursor + 1).collect();
            Line::from(vec![
                Span::styled(before, Style::default().fg(t.text_primary)),
                Span::styled(cursor_ch, Style::default().bg(t.warning).fg(t.bg_app)),
                Span::styled(after, Style::default().fg(t.text_primary)),
            ])
        } else {
            Line::from(Span::styled(
                form.name.clone(),
                Style::default().fg(t.text_primary),
            ))
        };
        f.render_widget(
            Paragraph::new(name_line).block(self.collection_field_block(" 󰏫 Name ", name_active)),
            top[0],
        );

        let match_active = form.focus == CollectionFormFocus::MatchLogic;
        let match_label = if form.match_all {
            "All rules"
        } else {
            "Any rule"
        };
        f.render_widget(
            Paragraph::new(Span::styled(
                match_label,
                Style::default().fg(t.text_primary),
            ))
            .block(self.collection_field_block(" Match ", match_active)),
            top[1],
        );
    }

    /// Row 2 — the rule list plus the "+ Add rule" row.
    fn render_collection_rules(
        &self,
        f: &mut ratatui::Frame,
        form: &CollectionFormState,
        rect: Rect,
    ) {
        let t = self.current_theme;
        let rules_focused = matches!(
            form.focus,
            CollectionFormFocus::Rule(_) | CollectionFormFocus::AddRule
        );
        let rules_block = self.collection_field_block(" Rules ", rules_focused);
        let rules_inner = rules_block.inner(rect);
        f.render_widget(rules_block, rect);

        let mut items: Vec<ListItem> = form
            .rules
            .iter()
            .enumerate()
            .map(|(i, rule)| {
                let focused = form.focus == CollectionFormFocus::Rule(i);
                let marker = if focused { "› " } else { "  " };
                let style = if focused {
                    Style::default().fg(t.bg_app).bg(t.accent_primary)
                } else {
                    Style::default().fg(t.text_primary)
                };
                ListItem::new(format!(
                    "{marker}{}. {}",
                    i + 1,
                    self.collection_rule_summary(rule)
                ))
                .style(style)
            })
            .collect();
        let add_focused = form.focus == CollectionFormFocus::AddRule;
        items.push(
            ListItem::new(if add_focused {
                "› [+ Add rule]"
            } else {
                "  [+ Add rule]"
            })
            .style(if add_focused {
                Style::default().fg(t.bg_app).bg(t.accent_primary)
            } else {
                Style::default().fg(t.text_secondary)
            }),
        );
        f.render_widget(List::new(items), rules_inner);
    }

    /// Row 3 — the Save/Update and Cancel buttons.
    fn render_collection_buttons(
        &self,
        f: &mut ratatui::Frame,
        form: &CollectionFormState,
        rect: Rect,
        is_edit: bool,
    ) {
        let t = self.current_theme;
        let save_label = if is_edit { "[ Update ]" } else { "[ Create ]" };
        let button = |label: &str, active: bool| {
            Span::styled(
                label.to_string(),
                if active {
                    Style::default()
                        .fg(t.bg_app)
                        .bg(t.accent_primary)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(t.text_secondary)
                },
            )
        };
        f.render_widget(
            Paragraph::new(Line::from(vec![
                button(save_label, form.focus == CollectionFormFocus::Save),
                Span::raw("  "),
                button("[ Cancel ]", form.focus == CollectionFormFocus::Cancel),
            ]))
            .centered(),
            rect,
        );
    }

    /// One-line human summary of a rule for the modal's rule list.
    fn collection_rule_summary(&self, rule: &FilterRule) -> String {
        let field = rule.field;
        // Compact fields: show the combined option label when it matches.
        if field.is_compact() {
            let matched = compact_options(field)
                .iter()
                .find(|o| o.operator == rule.operator && o.value.to_json() == rule.value)
                .map_or_else(
                    || format!("{} {}", operator_label(&rule.operator), rule.value),
                    |o| o.label.to_string(),
                );
            return format!("{} {}", field.label(), matched);
        }
        let op = operator_label(&rule.operator);
        let value = match rule.operator.as_str() {
            "is_null" | "is_not_null" => String::new(),
            _ => match field {
                FilterField::Tags => {
                    let names: Vec<String> = rule
                        .value
                        .as_array()
                        .map(|ids| {
                            ids.iter()
                                .filter_map(Value::as_str)
                                .map(|id| {
                                    self.data
                                        .tags
                                        .iter()
                                        .find(|t| t.id == id)
                                        .map_or_else(|| id.to_string(), |t| t.name.clone())
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    if names.is_empty() {
                        "(no tags)".to_string()
                    } else {
                        names.join(", ")
                    }
                }
                FilterField::Project => rule.value.as_str().map_or_else(
                    || "(none)".to_string(),
                    |id| {
                        self.data
                            .projects
                            .iter()
                            .find(|p| p.id == id)
                            .map_or_else(|| id.to_string(), |p| p.name.clone())
                    },
                ),
                FilterField::Area => rule.value.as_str().map_or_else(
                    || "(none)".to_string(),
                    |id| {
                        self.data
                            .areas
                            .iter()
                            .find(|a| a.id == id)
                            .map_or_else(|| id.to_string(), |a| a.name.clone())
                    },
                ),
                f if f.is_date() => match rule.operator.as_str() {
                    "before" | "after" => rule.value.as_str().unwrap_or("?").to_string(),
                    "between" => format!(
                        "{} and {}",
                        rule.value
                            .get("from")
                            .and_then(Value::as_str)
                            .unwrap_or("?"),
                        rule.value.get("to").and_then(Value::as_str).unwrap_or("?"),
                    ),
                    _ => format!(
                        "{} {}",
                        rule.value
                            .get("amount")
                            .and_then(Value::as_i64)
                            .unwrap_or(0),
                        rule.value
                            .get("unit")
                            .and_then(Value::as_str)
                            .unwrap_or("?"),
                    ),
                },
                FilterField::CompletionStatus => match rule.operator.as_str() {
                    "greater_than" | "less_than" => {
                        format!("{}%", rule.value.as_i64().unwrap_or(0))
                    }
                    _ => rule.value.as_str().unwrap_or("?").to_string(),
                },
                _ => rule.value.to_string(),
            },
        };
        if value.is_empty() {
            format!("{} {op}", field.label())
        } else {
            format!("{} {op} {value}", field.label())
        }
    }

    /// The picker overlay: a list stage or a small value-input form, centered
    /// over the modal.
    fn render_collection_picker(&self, f: &mut ratatui::Frame, modal_area: Rect) {
        let Some(form) = &self.modals.collection_form else {
            return;
        };
        let Some(picker) = &form.picker else {
            return;
        };
        let t = self.current_theme;
        let (_, entity_labels) = self.collection_picker_entities();
        let (tag_ids, tag_labels) = self.collection_picker_tags();

        let (title, body) = picker_body(picker, &entity_labels, &tag_ids, &tag_labels);
        let height = match &body {
            Body::List { items, .. } => (items.len() as u16 + 2).min(modal_area.height),
            Body::Text { lines } => lines.len() as u16 + 2,
        };
        let width = 40.min(modal_area.width.saturating_sub(4));
        let popup = Rect {
            x: modal_area.x + (modal_area.width.saturating_sub(width)) / 2,
            y: modal_area.y + (modal_area.height.saturating_sub(height)) / 2,
            width,
            height,
        };
        f.render_widget(Clear, popup);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(t.warning))
            .style(Style::default().bg(t.bg_app));
        let block_inner = block.inner(popup);
        f.render_widget(block, popup);

        match body {
            Body::List { items, index } => {
                let visible = block_inner.height as usize;
                let scroll = index.saturating_sub(visible.saturating_sub(1));
                let rows: Vec<ListItem> = items
                    .iter()
                    .enumerate()
                    .skip(scroll)
                    .take(visible)
                    .map(|(i, label)| {
                        let marker = if i == index { "› " } else { "  " };
                        let style = if i == index {
                            Style::default().fg(t.bg_app).bg(t.accent_primary)
                        } else {
                            Style::default().fg(t.text_primary)
                        };
                        ListItem::new(format!("{marker}{label}")).style(style)
                    })
                    .collect();
                f.render_widget(List::new(rows), block_inner);
            }
            Body::Text { lines } => {
                let text: Vec<Line> = lines
                    .into_iter()
                    .map(|l| Line::from(Span::styled(l, Style::default().fg(t.text_primary))))
                    .collect();
                f.render_widget(Paragraph::new(text), block_inner);
            }
        }
    }
}

/// A picker stage renders either as a highlighted list or as typed input.
enum Body {
    List { items: Vec<String>, index: usize },
    Text { lines: Vec<String> },
}

/// Title and body for the picker's current stage.
fn picker_body(
    picker: &RulePicker,
    entity_labels: &[String],
    tag_ids: &[String],
    tag_labels: &[String],
) -> (&'static str, Body) {
    match &picker.stage {
        PickerStage::Field { index } => (
            " Field ",
            Body::List {
                items: FilterField::ALL
                    .iter()
                    .map(|f| f.label().to_string())
                    .collect(),
                index: *index,
            },
        ),
        PickerStage::Operator { index } => (
            " Operator ",
            Body::List {
                items: picker
                    .draft
                    .field
                    .operators()
                    .iter()
                    .map(|o| operator_label(o).to_string())
                    .collect(),
                index: *index,
            },
        ),
        PickerStage::Compact { index } => (
            " Condition ",
            Body::List {
                items: compact_options(picker.draft.field)
                    .iter()
                    .map(|o| o.label.to_string())
                    .collect(),
                index: *index,
            },
        ),
        PickerStage::ValueTags { index, selected } => (
            " Tags (space=toggle) ",
            Body::List {
                items: tag_labels
                    .iter()
                    .zip(tag_ids)
                    .map(|(label, id)| {
                        let mark = if selected.contains(id) { "[x]" } else { "[ ]" };
                        format!("{mark} {label}")
                    })
                    .collect(),
                index: *index,
            },
        ),
        PickerStage::ValueEntity { index } => (
            if picker.draft.field == FilterField::Project {
                " Project "
            } else {
                " Area "
            },
            Body::List {
                items: entity_labels.to_vec(),
                index: *index,
            },
        ),
        PickerStage::ValueChoice { index } => (
            " Status ",
            Body::List {
                items: COMPLETION_CHOICES
                    .iter()
                    .map(|c| (*c).to_string())
                    .collect(),
                index: *index,
            },
        ),
        PickerStage::ValueRelative { amount, unit_index } => (
            " Amount (↑↓=unit) ",
            Body::Text {
                lines: vec![format!(
                    "{}_ {}",
                    amount,
                    DATE_UNITS[*unit_index % DATE_UNITS.len()]
                )],
            },
        ),
        PickerStage::ValueDate { text } => (
            " Date (YYYY-MM-DD) ",
            Body::Text {
                lines: vec![format!("{text}_")],
            },
        ),
        PickerStage::ValueDateRange {
            from,
            to,
            editing_to,
        } => (
            " Between (Tab=switch) ",
            Body::Text {
                lines: vec![
                    format!("From: {from}{}", if *editing_to { "" } else { "_" }),
                    format!("To:   {to}{}", if *editing_to { "_" } else { "" }),
                ],
            },
        ),
        PickerStage::ValueNumber { text } => (
            " Percent (0-100) ",
            Body::Text {
                lines: vec![format!("{text}_ %")],
            },
        ),
    }
}
