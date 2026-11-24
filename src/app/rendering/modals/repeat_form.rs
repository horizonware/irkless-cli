//! The Repeat editor modal (`add-cli-repeat-rules`). Keys:
//! `input/repeat_form.rs`; state and logic: `app/repeat/form.rs`.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};

use crate::app::App;
use crate::app::repeat::RepeatField;
use crate::app::repeat::form::{Existing, RepeatFormState};
use crate::core::recurrence::{Anchor, Frequency, Mode, MonthlyPattern};

const DAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

fn ordinal_week(week: i8) -> &'static str {
    match week {
        1 => "1st",
        2 => "2nd",
        3 => "3rd",
        4 => "4th",
        _ => "last",
    }
}

impl App {
    pub(crate) fn render_repeat_form(&self, f: &mut ratatui::Frame) {
        let Some(form) = self.repeat.form.as_ref() else {
            return;
        };
        let t = self.current_theme;
        let popup = Self::centered_rect_fixed(78, 20, f.area());
        f.render_widget(ratatui::widgets::Clear, popup);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                format!(" Repeat — {} ", clip(&form.title, 48)),
                Style::default()
                    .fg(t.accent_primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_bottom(Line::from(footer(form)).centered())
            .border_style(Style::default().fg(t.accent_primary))
            .style(Style::default().bg(t.bg_app));
        let inner = block.inner(popup);
        f.render_widget(block, popup);

        let today = chrono::Local::now().date_naive();
        let label = |field: RepeatField, text: &str| {
            let on = form.field == field;
            Span::styled(
                format!("{}{text:<11}", if on { "▸ " } else { "  " }),
                Style::default().fg(if on {
                    t.accent_primary
                } else {
                    t.text_secondary
                }),
            )
        };
        let value = |text: String| Span::styled(text, Style::default().fg(t.text_primary));
        let dim = |text: String| Span::styled(text, Style::default().fg(t.text_secondary));
        let mut lines: Vec<Line> = Vec::new();

        match &form.existing {
            Existing::Custom(raw) => {
                lines.push(Line::from(dim(format!(
                    "Custom rule {raw} — type below to replace it, Ctrl-X stops it"
                ))));
            }
            Existing::Rule(_) | Existing::None => lines.push(Line::from("")),
        }
        let caret = if form.field == RepeatField::Text {
            "\u{258F}"
        } else {
            ""
        };
        lines.push(Line::from(vec![
            label(RepeatField::Text, "Repeat"),
            value(format!("{}{caret}", form.text)),
        ]));
        lines.push(Line::from(match form.hint {
            Some(hint) => Span::styled(format!("    {hint}"), Style::default().fg(t.error)),
            None => dim(
                "    e.g. daily · every 2 weeks on mon, thu · monthly on the last fri".to_string(),
            ),
        }));
        lines.push(Line::from(""));

        lines.push(Line::from(vec![
            label(RepeatField::Mode, "Mode"),
            value(match form.cfg.mode {
                Mode::Schedule => "on a schedule".to_string(),
                Mode::AfterCompletion { .. } => "after completion".to_string(),
            }),
            dim("   ←/→ toggles".to_string()),
        ]));
        lines.push(every_line(form, &label, &value, &dim));
        if form.fields().contains(&RepeatField::Weekdays) {
            let mut spans = vec![label(RepeatField::Weekdays, "On")];
            for (i, (name, on)) in form.weekday_cells().into_iter().enumerate() {
                let cursor = form.field == RepeatField::Weekdays && i == form.weekday_cursor;
                let mut style = Style::default().fg(if on {
                    t.accent_primary
                } else {
                    t.text_secondary
                });
                if on {
                    style = style.add_modifier(Modifier::BOLD);
                }
                if cursor {
                    style = style.add_modifier(Modifier::REVERSED);
                }
                spans.push(Span::styled(format!("{name} "), style));
            }
            spans.push(dim("  ←/→ move · Space toggles".to_string()));
            lines.push(Line::from(spans));
        }
        if form.fields().contains(&RepeatField::Monthly) {
            let text = match form.cfg.monthly {
                MonthlyPattern::DayOfMonth(d) => format!("day {d} of the month"),
                MonthlyPattern::NthWeekday { week, weekday } => format!(
                    "the {} {}",
                    ordinal_week(week),
                    DAY_NAMES[usize::from(weekday % 7)]
                ),
            };
            lines.push(Line::from(vec![
                label(RepeatField::Monthly, "On"),
                value(text),
                dim("   Space: day ↔ nth weekday · ←/→ · [ ] weekday".to_string()),
            ]));
        }
        lines.push(Line::from(vec![
            label(RepeatField::Ends, "Ends"),
            value(form.end_label()),
            dim("   ←/→ never · after N · on date; type the value".to_string()),
        ]));
        lines.push(Line::from(vec![
            label(RepeatField::ShowOn, "Show on"),
            value(match form.cfg.anchor {
                Anchor::Due => "due date".to_string(),
                Anchor::Start => "start date".to_string(),
            }),
        ]));
        lines.push(Line::from(vec![
            label(RepeatField::Early, "Days early"),
            value(form.early_buf.clone()),
        ]));
        lines.push(Line::from(""));
        match form.summary_line(today) {
            Some(summary) => {
                lines.push(Line::from(Span::styled(
                    format!("↻ {summary}"),
                    Style::default().fg(t.accent_primary),
                )));
                if let Some(preview) = form.preview_line(today) {
                    lines.push(Line::from(dim(preview)));
                }
            }
            None => lines.push(Line::from("")),
        }
        if form.confirm_stop {
            lines.push(Line::from(Span::styled(
                "Stop repeating? The open instances stay as ordinary tasks. y = stop · any key = back",
                Style::default().fg(t.error).add_modifier(Modifier::BOLD),
            )));
        } else if let Some(error) = &form.error {
            lines.push(Line::from(Span::styled(
                error.clone(),
                Style::default().fg(t.error),
            )));
        }
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
    }
}

fn every_line<'a>(
    form: &RepeatFormState,
    label: &impl Fn(RepeatField, &str) -> Span<'a>,
    value: &impl Fn(String) -> Span<'a>,
    dim: &impl Fn(String) -> Span<'a>,
) -> Line<'a> {
    let unit = match form.cfg.mode {
        Mode::AfterCompletion { .. } => "days after each completion",
        Mode::Schedule => match form.cfg.frequency {
            Frequency::Daily => "day(s)",
            Frequency::Weekly => "week(s)",
            Frequency::Monthly => "month(s)",
            Frequency::Yearly => "year(s)",
        },
    };
    Line::from(vec![
        label(RepeatField::Every, "Every"),
        value(format!("{} {unit}", form.every_buf)),
        dim("   digits = number · ←/→ unit".to_string()),
    ])
}

fn footer(form: &RepeatFormState) -> String {
    let stop = if form.repeats() {
        " · Ctrl-X stop repeating"
    } else {
        ""
    };
    format!(" Enter save · Tab next field{stop} · Esc cancel · not undoable ")
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let head: String = text.chars().take(max.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use crate::app::{App, InputMode};
    use crate::models::Task;

    fn screen(app: &App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|f| app.render_repeat_form(f))
            .expect("draw the repeat editor");
        terminal
            .backend()
            .buffer()
            .content()
            .chunks(width as usize)
            .map(|row| {
                row.iter()
                    .map(ratatui::buffer::Cell::symbol)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn open(app: &mut App, task: &Task) {
        app.data.tasks = vec![task.clone()];
        app.show_repeat_form(task, task, false);
        assert!(matches!(app.input_mode, InputMode::RepeatForm));
    }

    #[test]
    fn the_editor_draws_words_summary_and_preview_without_panicking() {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        let task = Task {
            id: "t".into(),
            title: "Water plants".into(),
            ..Task::default()
        };
        open(&mut app, &task);
        let today = chrono::Local::now().date_naive();
        if let Some(form) = app.repeat.form.as_mut() {
            form.set_text("every 2 weeks on mon and thu".into(), today);
        }
        let out = screen(&app, 100, 30);
        assert!(out.contains("Water plants"), "{out}");
        assert!(out.contains("Every 2 weeks on Mon, Thu"), "{out}");
        assert!(out.contains("Next:"), "{out}");
        assert!(out.contains("Mo"), "weekday cells: {out}");

        // A hint instead of a summary for words it can't read; tiny frame ok.
        if let Some(form) = app.repeat.form.as_mut() {
            form.set_text("whenever".into(), today);
        }
        assert!(screen(&app, 100, 30).contains("Try:"));
        let _ = screen(&app, 30, 8);
    }

    #[test]
    fn a_custom_rule_is_shown_raw() {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        let task: Task = serde_json::from_value(serde_json::json!({
            "id": "tpl", "title": "Odd", "isTemplate": true,
            "recurrence": {"repeatMode": "schedule", "rruleString": "FREQ=HOURLY;INTERVAL=5"}
        }))
        .unwrap();
        open(&mut app, &task);
        assert!(screen(&app, 100, 30).contains("FREQ=HOURLY;INTERVAL=5"));
    }
}
