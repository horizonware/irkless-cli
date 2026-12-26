//! Help modal: three-column keyboard cheat-sheet shown on `?`.
//!
//! Every row comes from [`crate::core::keymap`]. The columns used to be
//! hardcoded `(&str, &str)` literals with nothing connecting them to the actual
//! `match key.code` arms, and they had drifted — the `z a` fold chord was never
//! listed, nor were `Ctrl+R`, `Ctrl+L`, `Alt+3` or `Ctrl+E`.

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::app::App;
use crate::core::keymap::{Binding, HELP_COLUMNS, Section, section_bindings};

/// Widest the key column gets before descriptions start to crowd.
const KEY_WIDTH: usize = 8;

impl App {
    pub(crate) fn render_help_modal(&self, f: &mut Frame) {
        let s = &HelpStyles {
            key: Style::default()
                .fg(self.current_theme.warning)
                .add_modifier(Modifier::BOLD),
            desc: Style::default().fg(self.current_theme.text_primary),
            header: Style::default()
                .fg(self.current_theme.accent_primary)
                .add_modifier(Modifier::BOLD),
            sep: Style::default().fg(self.current_theme.bg_selected),
        };

        let mut columns: Vec<Vec<Line>> = HELP_COLUMNS.iter().map(|c| column_lines(s, c)).collect();
        if let Some(last) = columns.last_mut() {
            last.push(Line::from(vec![
                Span::styled(
                    String::from(" \u{F087C} "),
                    Style::default().fg(self.current_theme.success),
                ),
                Span::styled(
                    String::from("Full mouse support"),
                    Style::default()
                        .fg(self.current_theme.success)
                        .add_modifier(Modifier::ITALIC),
                ),
            ]));
        }

        // Size to the tallest column rather than to a fixed percentage of the
        // screen: at 55% of a 40-row terminal the longest column was silently
        // clipped, which is how bindings went missing unnoticed in the first
        // place.
        let frame = f.area();
        let rows = columns.iter().map(Vec::len).max().unwrap_or(0);
        // The report lines only show when they fit under the tallest column:
        // first without their blank spacer line, then not at all.
        let mut footer = self.help_report_lines();
        let spare = usize::from(frame.height).saturating_sub(rows + 2);
        if spare < footer.len() {
            footer.remove(0);
        }
        if spare < footer.len() {
            footer.clear();
        }
        let footer_height = u16::try_from(footer.len()).unwrap_or(u16::MAX);
        let height = u16::try_from(rows)
            .unwrap_or(u16::MAX)
            .saturating_add(2)
            .saturating_add(footer_height)
            .min(frame.height);
        let width = u16::try_from(u32::from(frame.width) * 80 / 100).unwrap_or(frame.width);
        let area = Self::centered_rect_fixed(width, height, frame);
        f.render_widget(ratatui::widgets::Clear, area);

        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(self.current_theme.accent_primary))
            .title(Span::styled(
                " \u{F0493} Keyboard Shortcuts ",
                Style::default()
                    .fg(self.current_theme.warning)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_bottom(Line::from(" Press any key to close ").centered())
            .style(Style::default().bg(self.current_theme.bg_app));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let [inner, footer_rect] = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(0), Constraint::Length(footer_height)])
            .areas(inner);
        f.render_widget(Paragraph::new(footer).centered(), footer_rect);

        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(33),
                Constraint::Percentage(34),
                Constraint::Percentage(33),
            ])
            .split(inner);

        for (lines, rect) in columns.into_iter().zip(cols.iter()) {
            f.render_widget(Paragraph::new(lines).block(Block::default()), *rect);
        }
    }
}

impl App {
    /// A blank line, then where to report a problem, under the columns.
    fn help_report_lines(&self) -> Vec<Line<'static>> {
        let dim = Style::default().fg(self.current_theme.text_secondary);
        vec![
            Line::from(""),
            Line::from(vec![
                Span::styled(String::from("Report a problem: "), dim),
                Span::styled(
                    String::from(crate::healthcheck::REPORT_URL),
                    Style::default().fg(self.current_theme.accent_primary),
                ),
            ]),
            Line::styled(
                String::from("Include the output of `irkless healthcheck`"),
                dim,
            ),
        ]
    }
}

/// The four styles every help line is built from.
struct HelpStyles {
    key: Style,
    desc: Style,
    header: Style,
    sep: Style,
}

/// One `{key}  {description}` row, key right-aligned in [`KEY_WIDTH`] cells.
fn shortcut_line(s: &HelpStyles, b: &Binding) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{:>KEY_WIDTH$}", b.label()), s.key),
        Span::raw("  "),
        Span::styled(String::from(b.desc), s.desc),
    ])
}

/// One column: the first section supplies the column title, the rest become
/// dimmed in-column separators.
fn column_lines(s: &HelpStyles, sections: &[Section]) -> Vec<Line<'static>> {
    let mut lines: Vec<Line> = Vec::new();
    for (i, section) in sections.iter().enumerate() {
        if i == 0 {
            lines.push(Line::from(Span::styled(
                String::from(section.title()),
                s.header,
            )));
            lines.push(Line::from(""));
        } else {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!("── {} ──", section.title()),
                s.sep,
            )));
        }
        lines.extend(section_bindings(*section).map(|b| shortcut_line(s, b)));
    }
    lines
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use ratatui::{Terminal, backend::TestBackend};

    fn rendered(width: u16, height: u16) -> String {
        let app = App::new(vec![], vec![], vec![], vec![], None);
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|f| app.render_help_modal(f))
            .expect("draw help modal");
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

    /// The bindings the hardcoded columns had drifted away from. Each of these
    /// exists in the app and was undocumented.
    #[test]
    fn previously_undocumented_bindings_are_listed() {
        let screen = rendered(160, 60);
        for expected in [
            "Toggle fold on Area",
            "Force redraw",
            "Completed → Logbook",
            "Tag picker (alias for #)",
            "Emoji picker",
        ] {
            assert!(screen.contains(expected), "missing {expected}:\n{screen}");
        }
    }

    /// The three column headings and a sample row from each, so a column that
    /// silently stops rendering is caught.
    /// Rows that were duplicated per view, local to a modal, or plain motions
    /// stay out of the cheat-sheet.
    #[test]
    fn duplicates_modal_keys_and_motions_are_left_out() {
        let screen = rendered(160, 60);
        for gone in [
            "Move down / up",
            "Edit tag",
            "Navigate days",
            "Save the repeat",
            "Upload the file",
            "Restore (Trash view)",
        ] {
            assert!(!screen.contains(gone), "{gone} still listed:\n{screen}");
        }
        assert_eq!(screen.matches("Bksp").count(), 1, "{screen}");
    }

    #[test]
    fn all_three_columns_render() {
        let screen = rendered(160, 60);
        for expected in [
            "Navigation",
            "Leap: 2-char jump",
            "Tasks",
            "Capture task (one line)",
            "Filtering",
            "Actionable tasks",
        ] {
            assert!(screen.contains(expected), "missing {expected}:\n{screen}");
        }
    }

    #[test]
    fn help_says_where_to_report_a_problem() {
        let screen = rendered(160, 60);
        assert!(screen.contains(crate::healthcheck::REPORT_URL), "{screen}");
        assert!(screen.contains("irkless healthcheck"), "{screen}");
    }

    /// Sizing used to be a fixed 55% of the screen height, so even a 60-row
    /// terminal showed only 33 rows of a 38-row column and the last sections
    /// vanished. The modal now takes the rows it needs.
    ///
    /// (Terminals shorter than the longest column still clip — there is nowhere
    /// to put the rows. The modal is not scrollable.)
    #[test]
    fn the_longest_column_is_not_clipped_when_the_terminal_can_hold_it() {
        for height in [40u16, 50, 60] {
            let screen = rendered(160, height);
            assert!(
                screen.contains("Toggle fold on Area"),
                "column 1 clipped at height {height}:\n{screen}"
            );
        }
    }
}
