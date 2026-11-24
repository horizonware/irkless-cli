//! The single-line capture overlay (`InputMode::Capture`): the input line, a
//! live summary of what will be created, and the `#`/`@` suggestion list.
//!
//! The summary is the whole point of the feature. Control syntax is terse and
//! easy to get subtly wrong — a `fri` that didn't take, an `@` that matched
//! nothing — so the overlay always shows the resolved task underneath the raw
//! text, before Enter commits anything. Matched spans are highlighted in the
//! input line itself so it is obvious *which* words were claimed.

use super::super::super::{App, CaptureState};
use crate::core::capture::{Piece, TagRef};
use crate::core::nl_date;
use crate::emoji::normalize_emoji_for_display;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, Paragraph},
};

/// Rows the input block occupies (text plus its borders).
const INPUT_ROWS: u16 = 3;
/// Rows the summary block occupies (title, details, borders).
const SUMMARY_ROWS: u16 = 4;

impl App {
    /// Draw the capture line, its summary, and any open suggestion list.
    pub(crate) fn render_capture_overlay(&self, f: &mut Frame) {
        let Some(state) = self.modals.capture.as_ref() else {
            return;
        };
        let theme = self.current_theme;
        let frame = f.area();
        let suggestion_rows = state.picker.as_ref().map_or(0, |picker| {
            u16::try_from(picker.matches.len()).unwrap_or(0) + 2
        });
        let height = (INPUT_ROWS + SUMMARY_ROWS + suggestion_rows).min(frame.height);
        let width = u16::try_from(u32::from(frame.width) * 70 / 100).unwrap_or(frame.width);
        let area = Self::centered_rect_fixed(width, height, frame);
        f.render_widget(Clear, area);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(INPUT_ROWS),
                Constraint::Length(SUMMARY_ROWS),
                Constraint::Min(0),
            ])
            .split(area);

        let input = Paragraph::new(self.capture_input_line(state)).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(theme.accent_primary))
                .title(Span::styled(
                    " Capture (Enter add, Esc cancel) ",
                    Style::default()
                        .fg(theme.warning)
                        .add_modifier(Modifier::BOLD),
                ))
                .style(Style::default().bg(theme.bg_app)),
        );
        f.render_widget(input, chunks[0]);

        let summary = Paragraph::new(self.capture_summary(state)).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(theme.border_primary))
                .style(Style::default().bg(theme.bg_app)),
        );
        f.render_widget(summary, chunks[1]);

        if let Some(picker) = state.picker.as_ref() {
            let items: Vec<ListItem> = picker
                .matches
                .iter()
                .enumerate()
                .map(|(index, label)| {
                    let style = if index == picker.selected {
                        Style::default().bg(theme.bg_surface).fg(theme.text_primary)
                    } else {
                        Style::default().fg(theme.text_secondary)
                    };
                    ListItem::new(Line::from(Span::styled(format!(" {label} "), style)))
                })
                .collect();
            let list = List::new(items).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(theme.border_primary))
                    .style(Style::default().bg(theme.bg_app)),
            );
            f.render_widget(list, chunks[2]);
        }
    }

    /// The raw line, with every matched span tinted and a block cursor.
    fn capture_input_line(&self, state: &CaptureState) -> Line<'static> {
        let theme = self.current_theme;
        let mut spans = Vec::new();
        for (index, ch) in state.line.char_indices() {
            let colour = state
                .parsed
                .spans
                .iter()
                .find(|(span, _)| index >= span.start && index < span.end)
                .map_or(theme.text_primary, |(_, piece)| match piece {
                    Piece::Note => theme.text_tertiary,
                    Piece::Tag => theme.accent_primary,
                    Piece::Target => theme.info,
                    Piece::Date => theme.warning,
                });
            let style = if index == state.cursor {
                Style::default().bg(theme.warning).fg(theme.bg_app)
            } else {
                Style::default().fg(colour)
            };
            spans.push(Span::styled(ch.to_string(), style));
        }
        if state.cursor >= state.line.len() {
            spans.push(Span::styled(
                " ".to_string(),
                Style::default().bg(theme.warning).fg(theme.bg_app),
            ));
        }
        Line::from(spans)
    }

    /// Two lines: the resulting title, then everything attached to it.
    fn capture_summary(&self, state: &CaptureState) -> Vec<Line<'static>> {
        let theme = self.current_theme;
        let parsed = &state.parsed;
        let title = if parsed.has_title() {
            Span::styled(
                parsed.title.clone(),
                Style::default()
                    .fg(theme.text_primary)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(
                "(nothing to add yet)".to_string(),
                Style::default().fg(theme.text_tertiary),
            )
        };

        let today = chrono::Utc::now().date_naive();
        let mut details: Vec<Span> = Vec::new();
        for tag in &parsed.tags {
            let (label, colour) = match tag {
                TagRef::Existing(index) => (
                    state
                        .tag_names
                        .get(*index)
                        .cloned()
                        .unwrap_or_else(|| "tag".to_string()),
                    theme.accent_primary,
                ),
                TagRef::New(name) => (format!("{name} (new)"), theme.success),
            };
            push_detail(
                &mut details,
                format!("#{label}"),
                colour,
                theme.text_tertiary,
            );
        }
        // The destination the task will actually land in, whether it was named
        // on the line, beside the focused subtask (`↳ parent`), or inherited
        // from the current view.
        let sibling = state
            .sibling_of
            .as_ref()
            .filter(|_| parsed.location.is_none() && parsed.gtd.is_none())
            .map(|(_, parent)| format!("\u{21B3} {}", normalize_emoji_for_display(parent)));
        let location = parsed
            .location
            .and_then(|index| state.targets.get(index))
            .map(|target| target.label.clone())
            .or(sibling)
            .or_else(|| {
                state
                    .default_location
                    .as_ref()
                    .map(|_| self.get_current_context_name())
            })
            .filter(|label| !label.is_empty());
        if let Some(label) = location {
            push_detail(&mut details, label, theme.info, theme.text_tertiary);
        }
        if let Some(target) = parsed.gtd.and_then(|index| state.targets.get(index)) {
            push_detail(
                &mut details,
                target.label.clone(),
                theme.info,
                theme.text_tertiary,
            );
        }
        if let Some(defer) = parsed.defer {
            push_detail(
                &mut details,
                format!("defer {}", nl_date::hint_label(defer, today)),
                theme.warning,
                theme.text_tertiary,
            );
        }
        if let Some(due) = parsed.due {
            push_detail(
                &mut details,
                format!("due {}", nl_date::hint_label(due, today)),
                theme.warning,
                theme.text_tertiary,
            );
        }
        if parsed.note.is_some() {
            push_detail(
                &mut details,
                "note".to_string(),
                theme.text_secondary,
                theme.text_tertiary,
            );
        }
        if !parsed.superseded.is_empty() {
            push_detail(
                &mut details,
                format!("{} superseded", parsed.superseded.len()),
                theme.error,
                theme.text_tertiary,
            );
        }
        if details.is_empty() {
            details.push(Span::styled(
                "no tags, dates or note".to_string(),
                Style::default().fg(theme.text_tertiary),
            ));
        }
        vec![Line::from(title), Line::from(details)]
    }
}

/// Append one detail chip, separated from the previous by a middot.
fn push_detail(
    details: &mut Vec<Span<'static>>,
    text: String,
    colour: ratatui::style::Color,
    separator: ratatui::style::Color,
) {
    if !details.is_empty() {
        details.push(Span::styled(
            " · ".to_string(),
            Style::default().fg(separator),
        ));
    }
    details.push(Span::styled(text, Style::default().fg(colour)));
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use ratatui::crossterm::event::{KeyCode, KeyEvent};
    use ratatui::{Terminal, backend::TestBackend};

    fn app() -> App {
        App::new(vec![], vec![], vec![], vec![], None)
    }

    fn rendered(app: &App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|f| app.render_capture_overlay(f))
            .expect("draw capture overlay");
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

    /// Drive the real key path — `n` to open, then the line — so these render
    /// tests also cover the dispatch wiring rather than poking state directly.
    fn with_line(line: &str) -> App {
        let mut app = app();
        app.handle_key(KeyEvent::from(KeyCode::Char('n')));
        for ch in line.chars() {
            app.handle_key(KeyEvent::from(KeyCode::Char(ch)));
        }
        app
    }

    #[test]
    fn nothing_is_drawn_when_capture_is_closed() {
        let screen = rendered(&app(), 80, 16);
        assert!(
            screen.chars().all(char::is_whitespace),
            "expected a blank frame:\n{screen}"
        );
    }

    #[test]
    fn an_open_capture_shows_its_frame() {
        let app = with_line("");
        let screen = rendered(&app, 80, 16);
        assert!(screen.contains("Capture"), "{screen}");
        assert!(screen.contains("nothing to add yet"), "{screen}");
    }

    #[test]
    fn the_summary_shows_the_stripped_title_and_its_parts() {
        let app = with_line("fix boiler #roofing tomorrow (call first)");
        let screen = rendered(&app, 80, 16);
        assert!(screen.contains("#roofing (new)"), "{screen}");
        assert!(screen.contains("due"), "{screen}");
        assert!(screen.contains("note"), "{screen}");
        // Twice: once as raw text in the input line, once as the stripped
        // title in the summary. Anything else means stripping went wrong.
        assert_eq!(
            screen.matches("fix boiler").count(),
            2,
            "expected the raw line and the stripped title:\n{screen}"
        );
        assert_eq!(
            screen.matches("#roofing").count(),
            2,
            "the tag belongs in the input line and the summary chips:\n{screen}"
        );
    }

    /// With nothing on the line, the summary still has to answer "where is
    /// this going?" — the destination inherited from the current view.
    #[test]
    fn a_plain_line_still_shows_its_inherited_destination() {
        let app = with_line("call the plumber");
        let screen = rendered(&app, 80, 16);
        assert_eq!(screen.matches("call the plumber").count(), 2, "{screen}");
        assert!(screen.contains("Inbox"), "{screen}");
    }

    #[test]
    fn a_gtd_box_is_named_in_the_summary() {
        let app = with_line("re-tile @someday");
        let screen = rendered(&app, 80, 16);
        assert!(screen.contains("Someday/Maybe"), "{screen}");
        assert!(screen.contains("re-tile"), "{screen}");
    }
}
