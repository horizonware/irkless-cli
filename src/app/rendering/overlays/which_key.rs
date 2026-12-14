//! The which-key hint panel: a small bottom-left popup listing what can be
//! pressed next.
//!
//! Two things drive it, both read straight from [`crate::core::keymap`]:
//!
//! * a **pending chord prefix** (`g`, `m`, `z`, `C`) — shown after a short
//!   delay so a fluent `m t` never flashes a popup at anyone;
//! * a **modifier** — while Ctrl is held on terminals that report modifier
//!   key events, or pinned with `Ctrl+K` anywhere else.
//!
//! It floats over the bottom-left corner rather than claiming a row: the two
//! "bottom bars" either side of it are text baked into border characters and
//! have no spare height to give.

use std::time::Duration;

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

use crate::app::App;
use crate::core::keymap::{Binding, chord_bindings, modifier_bindings};

/// How long a chord prefix must sit unresolved before the panel appears.
/// Matches the spirit of nvim's `which-key` reveal delay.
const REVEAL_DELAY: Duration = Duration::from_millis(300);

/// Gap between the key column and the description column.
const KEY_GAP: usize = 2;
/// One cell of padding inside each border.
const PADDING: u16 = 1;

impl App {
    /// Draw the hint panel, if anything currently wants hinting.
    pub(crate) fn render_which_key_panel(&self, f: &mut Frame) {
        let Some((title, rows)) = self.which_key_content() else {
            return;
        };
        if rows.is_empty() {
            return;
        }

        let frame = f.area();
        let key_width = rows
            .iter()
            .map(|(k, _)| k.chars().count())
            .max()
            .unwrap_or(0);
        let desc_width = rows
            .iter()
            .map(|(_, d)| d.chars().count())
            .max()
            .unwrap_or(0);
        let content_width = key_width + KEY_GAP + desc_width;
        // Borders (2) + a padding cell each side, and never wider than the
        // frame or narrower than the title it carries.
        let width = u16::try_from(content_width)
            .unwrap_or(u16::MAX)
            .saturating_add(2 + PADDING * 2)
            .max(u16::try_from(title.chars().count()).unwrap_or(u16::MAX) + 2)
            .min(frame.width);
        let height = u16::try_from(rows.len())
            .unwrap_or(u16::MAX)
            .saturating_add(2)
            .min(frame.height);
        let area = Rect {
            x: frame.x,
            y: frame.y + frame.height.saturating_sub(height),
            width,
            height,
        };

        let t = self.current_theme;
        let lines: Vec<Line> = rows
            .iter()
            .map(|(key, desc)| {
                Line::from(vec![
                    Span::raw(" ".repeat(PADDING as usize)),
                    Span::styled(
                        format!("{key:>key_width$}"),
                        Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(" ".repeat(KEY_GAP)),
                    Span::styled(desc.clone(), Style::default().fg(t.text_primary)),
                ])
            })
            .collect();

        f.render_widget(Clear, area);
        f.render_widget(
            Paragraph::new(lines).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(t.accent_primary))
                    .title(Span::styled(
                        title,
                        Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
                    ))
                    .style(Style::default().bg(t.bg_app)),
            ),
            area,
        );
    }

    /// The panel's title and `(key, description)` rows, or `None` when nothing
    /// should be shown. Modifier hints win: they are explicit, chords are not.
    fn which_key_content(&self) -> Option<(String, Vec<(String, String)>)> {
        if let Some(modifier) = self.which_key.modifier {
            let rows = rows_from(modifier_bindings(modifier, self.keymap_mode()));
            return Some((format!(" {} ", modifier.label()), rows));
        }

        let prefix = self.chord.armed_prefix()?;
        // Wait out the reveal delay. A chord armed with no timestamp (only
        // reachable if state was set outside `handle_key`) shows immediately
        // rather than never.
        if self
            .which_key
            .chord_armed_at
            .is_some_and(|armed| armed.elapsed() < REVEAL_DELAY)
        {
            return None;
        }
        Some((format!(" {prefix} "), rows_from(chord_bindings(prefix))))
    }
}

/// Registry bindings → display rows. Chord rows drop the prefix (the panel
/// title already carries it); everything else uses its full label.
fn rows_from<'a>(bindings: impl Iterator<Item = &'a Binding>) -> Vec<(String, String)> {
    bindings
        .map(|b| {
            let label = b.label();
            let key = match b.trigger {
                crate::core::keymap::Trigger::Chord { key, .. } => key.to_string(),
                _ => label,
            };
            (key, b.desc.to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use crate::core::keymap::Mod as KeyMod;
    use ratatui::{Terminal, backend::TestBackend};
    use std::time::{Duration, Instant};

    fn app() -> App {
        App::new(vec![], vec![], vec![], vec![], None)
    }

    fn rendered(app: &App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|f| app.render_which_key_panel(f))
            .expect("draw which-key panel");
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

    /// Nothing armed, nothing held: the panel must not exist.
    #[test]
    fn nothing_pending_draws_nothing() {
        let screen = rendered(&app(), 60, 12);
        assert!(
            screen.chars().all(char::is_whitespace),
            "expected a blank frame:\n{screen}"
        );
    }

    #[test]
    fn an_armed_chord_lists_its_second_keys() {
        let mut app = app();
        app.chord.m = true;
        app.which_key.chord_armed_at = Some(Instant::now() - Duration::from_secs(1));

        let screen = rendered(&app, 60, 12);
        for expected in [
            "Mark today",
            "Move to inbox",
            "Move to anytime",
            "Mark someday/maybe",
            "Mark waiting for",
            "Mark delegated",
        ] {
            assert!(screen.contains(expected), "missing {expected}:\n{screen}");
        }
    }

    /// The delay is the whole point — a fluent `m t` must not flash a popup.
    #[test]
    fn a_freshly_armed_chord_waits_out_the_reveal_delay() {
        let mut app = app();
        app.chord.c = true;
        app.which_key.chord_armed_at = Some(Instant::now());

        let screen = rendered(&app, 60, 12);
        assert!(
            !screen.contains("New Area"),
            "panel appeared before the delay elapsed:\n{screen}"
        );
    }

    /// Bottom-left, and no taller than its contents (6 rows + 2 borders here).
    #[test]
    fn the_panel_sits_in_the_bottom_left_corner() {
        let mut app = app();
        app.chord.m = true;
        app.which_key.chord_armed_at = Some(Instant::now() - Duration::from_secs(1));

        let screen = rendered(&app, 60, 12);
        let rows: Vec<&str> = screen.lines().collect();
        assert!(
            rows[11].starts_with('└'),
            "bottom border not on the last row:\n{screen}"
        );
        assert!(
            rows[3].starts_with(' ') && rows[4].starts_with('┌'),
            "panel is not 8 rows tall against the bottom:\n{screen}"
        );
    }

    /// Ctrl in Normal offers undo/redo; in the notes editor it offers save.
    /// One panel, built from whichever mode is live.
    #[test]
    fn the_modifier_panel_follows_the_current_mode() {
        let mut app = app();
        app.which_key.modifier = Some(KeyMod::Ctrl);

        let normal = rendered(&app, 60, 14);
        assert!(normal.contains("Undo"), "no Undo in Normal:\n{normal}");
        assert!(
            !normal.contains("Emoji picker"),
            "Normal must not offer the form-only emoji picker:\n{normal}"
        );

        app.input_mode = crate::app::InputMode::EditingNotes;
        let notes = rendered(&app, 60, 14);
        assert!(notes.contains("Emoji picker"), "no emoji picker:\n{notes}");
        assert!(
            !notes.contains("Undo"),
            "notes mode must not offer Normal-only undo:\n{notes}"
        );
    }

    /// The modifier panel is explicit; a chord armed underneath it must not
    /// take the panel over.
    #[test]
    fn a_held_modifier_outranks_a_pending_chord() {
        let mut app = app();
        app.chord.m = true;
        app.which_key.chord_armed_at = Some(Instant::now() - Duration::from_secs(1));
        app.which_key.modifier = Some(KeyMod::Ctrl);

        let screen = rendered(&app, 60, 14);
        assert!(screen.contains("Undo"), "modifier hints missing:\n{screen}");
        assert!(
            !screen.contains("Mark today"),
            "chord hints leaked into the modifier panel:\n{screen}"
        );
    }
}
