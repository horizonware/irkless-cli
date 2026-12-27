//! The real screen, and the keyboard while an upload or download runs.

use std::io;

use log::warn;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::mutations::{Foreground, Wish};
use crate::app::App;

pub(super) fn draw(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    no_color: bool,
) -> io::Result<()> {
    terminal.draw(|f| {
        if no_color {
            crate::theme::no_color::draw_without_colour(app, f);
        } else {
            app.ui(f);
        }
    })?;
    Ok(())
}

/// The real screen and keyboard while an upload or download runs.
pub(super) struct TransferUi<'a> {
    pub(super) terminal: &'a mut Terminal<CrosstermBackend<io::Stdout>>,
    pub(super) no_color: bool,
}

impl Foreground for TransferUi<'_> {
    fn tick(&mut self, app: &mut App) -> Wish {
        let ticked = draw(self.terminal, app, self.no_color).and_then(|()| {
            while event::poll(std::time::Duration::ZERO)? {
                if let Event::Key(key) = event::read()? {
                    let wish = transfer_wish(key);
                    if wish != Wish::Continue {
                        return Ok(wish);
                    }
                }
            }
            Ok(Wish::Continue)
        });
        // The event loop meets the same terminal error next and reports it.
        ticked.unwrap_or_else(|e| {
            warn!("[event-loop] Terminal failed during a transfer: {e}");
            Wish::Cancel
        })
    }
}

/// `Esc` and `Ctrl-C` cancel a running transfer; `q` cancels it and quits.
fn transfer_wish(key: KeyEvent) -> Wish {
    if key.kind == KeyEventKind::Release {
        return Wish::Continue;
    }
    match key.code {
        KeyCode::Esc => Wish::Cancel,
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => Wish::Cancel,
        KeyCode::Char('q') if key.modifiers.is_empty() => Wish::Quit,
        _ => Wish::Continue,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_esc_ctrl_c_and_q_end_a_transfer() {
        let press = |code, modifiers| transfer_wish(KeyEvent::new(code, modifiers));
        assert_eq!(press(KeyCode::Esc, KeyModifiers::NONE), Wish::Cancel);
        let c = KeyCode::Char('c');
        assert_eq!(press(c, KeyModifiers::CONTROL), Wish::Cancel);
        assert_eq!(press(c, KeyModifiers::NONE), Wish::Continue);
        let q = KeyCode::Char('q');
        assert_eq!(press(q, KeyModifiers::NONE), Wish::Quit);
        assert_eq!(press(q, KeyModifiers::CONTROL), Wish::Continue);
        let mut released = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        released.kind = KeyEventKind::Release;
        assert_eq!(transfer_wish(released), Wish::Continue);
    }
}
