//! Drawing, and the keyboard while an upload or download runs.

use std::io;
use std::time::{Duration, Instant};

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

/// The next input that has already arrived.
pub(super) fn next_event() -> io::Result<Option<Event>> {
    if event::poll(Duration::ZERO)? {
        event::read().map(Some)
    } else {
        Ok(None)
    }
}

/// How long the keyboard must rest after typing during a transfer before
/// keys are commands again.
const TYPING_PAUSE: Duration = Duration::from_secs(1);

/// Tells a `q` meant as "quit" from one inside text typed ahead, such as the
/// title of a task the user thinks is already open.
///
/// Keys that mean nothing to a transfer are dropped, and after the first of
/// them so is every `q`, until `Esc` or the end of the transfer. What is still
/// being typed when the transfer ends is dropped as well, up to the first
/// pause: the rest of a title must not run as commands.
#[derive(Default)]
pub(super) struct TypedAhead {
    last: Option<Instant>,
}

impl TypedAhead {
    /// What `key` means to a running transfer.
    fn transfer_wish(&mut self, key: &KeyEvent, now: Instant) -> Wish {
        if ends_typing(key) {
            self.last = None;
            return Wish::Cancel;
        }
        // Holding `q` down is one wish, not two.
        let plain_q = key.code == KeyCode::Char('q') && key.modifiers.is_empty();
        if is_no_typing(key) || (plain_q && key.kind == KeyEventKind::Repeat) {
            return Wish::Continue;
        }
        if plain_q && self.last.is_none() {
            return Wish::Quit;
        }
        self.last = Some(now);
        Wish::Continue
    }

    /// Whether `key`, pressed with no transfer running, is still part of what
    /// was being typed during one.
    pub(super) fn swallows(&mut self, key: &KeyEvent, now: Instant) -> bool {
        self.forget_after_pause(now);
        if ends_typing(key) {
            self.last = None;
        }
        if self.last.is_some() && !is_no_typing(key) {
            self.last = Some(now);
        }
        self.last.is_some()
    }

    fn forget_after_pause(&mut self, now: Instant) {
        if self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) >= TYPING_PAUSE)
        {
            self.last = None;
        }
    }
}

/// `Esc` or `Ctrl-C`.
fn ends_typing(key: &KeyEvent) -> bool {
    key.kind != KeyEventKind::Release
        && (key.code == KeyCode::Esc
            || key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL))
}

/// A key release, or a modifier on its own.
fn is_no_typing(key: &KeyEvent) -> bool {
    key.kind == KeyEventKind::Release || matches!(key.code, KeyCode::Modifier(_))
}

/// The screen and keyboard while an upload or download runs.
pub(super) struct TransferUi<'a> {
    draw: &'a mut dyn FnMut(&mut App) -> io::Result<()>,
    next_event: &'a mut dyn FnMut() -> io::Result<Option<Event>>,
    typed: &'a mut TypedAhead,
}

impl<'a> TransferUi<'a> {
    pub(super) fn new(
        draw: &'a mut dyn FnMut(&mut App) -> io::Result<()>,
        next_event: &'a mut dyn FnMut() -> io::Result<Option<Event>>,
        typed: &'a mut TypedAhead,
    ) -> Self {
        typed.forget_after_pause(Instant::now());
        Self {
            draw,
            next_event,
            typed,
        }
    }

    fn draw_and_read(&mut self, app: &mut App) -> io::Result<Wish> {
        (self.draw)(app)?;
        while let Some(event) = (self.next_event)()? {
            if let Event::Key(key) = event {
                let wish = self.typed.transfer_wish(&key, Instant::now());
                if wish != Wish::Continue {
                    return Ok(wish);
                }
            }
        }
        Ok(Wish::Continue)
    }
}

impl Foreground for TransferUi<'_> {
    fn tick(&mut self, app: &mut App) -> Wish {
        // The event loop meets the same terminal error next and reports it.
        self.draw_and_read(app).unwrap_or_else(|e| {
            warn!("[event-loop] Terminal failed during a transfer: {e}");
            Wish::Cancel
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    fn press(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn typed_text(text: &str) -> Vec<Event> {
        text.chars().map(|c| press(KeyCode::Char(c))).collect()
    }

    /// What each tick wishes when `ticks` holds the input that arrived.
    fn wishes(typed: &mut TypedAhead, ticks: Vec<Vec<Event>>) -> Vec<Wish> {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        let mut wishes = Vec::new();
        for events in ticks {
            let mut events = VecDeque::from(events);
            let mut drawn = 0;
            let mut draw = |_: &mut App| {
                drawn += 1;
                Ok(())
            };
            let mut next = || Ok(events.pop_front());
            wishes.push(TransferUi::new(&mut draw, &mut next, typed).tick(&mut app));
            assert_eq!(drawn, 1, "every tick draws");
        }
        wishes
    }

    #[test]
    fn q_quits_first_and_again_but_never_from_typed_text() {
        use Wish::{Cancel, Continue, Quit};
        let q = || typed_text("q");
        let esc = || vec![press(KeyCode::Esc)];
        for (ticks, expected) in [
            (
                vec![vec![], q(), vec![], q()],
                vec![Continue, Quit, Continue, Quit],
            ),
            // Typed ahead, in one go or key by key, then on purpose.
            (
                vec![typed_text("nbuy squid"), q()],
                vec![Continue, Continue],
            ),
            (
                vec![typed_text("n"), q(), typed_text("uiz"), esc(), q()],
                vec![Continue, Continue, Continue, Cancel, Quit],
            ),
            // After the first `q`, text doesn't bring the exit forward.
            (vec![q(), typed_text("uq")], vec![Quit, Continue]),
            // Pastes and other input are not keys.
            (
                vec![vec![Event::Paste("qq".into()), Event::FocusGained], q()],
                vec![Continue, Quit],
            ),
        ] {
            assert_eq!(wishes(&mut TypedAhead::default(), ticks), expected);
        }
    }

    #[test]
    fn ctrl_c_cancels_and_only_plain_presses_of_q_count() {
        let key = |code, modifiers, kind| {
            let mut key = KeyEvent::new(code, modifiers);
            key.kind = kind;
            vec![Event::Key(key)]
        };
        let (none, ctrl) = (KeyModifiers::NONE, KeyModifiers::CONTROL);
        let (c, q) = (KeyCode::Char('c'), KeyCode::Char('q'));
        for (event, expected) in [
            (key(c, ctrl, KeyEventKind::Press), Wish::Cancel),
            (key(c, none, KeyEventKind::Press), Wish::Continue),
            (key(q, ctrl, KeyEventKind::Press), Wish::Continue),
            (key(q, none, KeyEventKind::Repeat), Wish::Continue),
            (key(q, none, KeyEventKind::Release), Wish::Continue),
            (
                key(KeyCode::Esc, none, KeyEventKind::Release),
                Wish::Continue,
            ),
        ] {
            let shown = format!("{event:?}");
            let wish = wishes(&mut TypedAhead::default(), vec![event]);
            assert_eq!(wish, [expected], "{shown}");
        }
    }

    #[test]
    fn a_terminal_error_cancels() {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        let mut draw = |_: &mut App| Err(io::ErrorKind::BrokenPipe.into());
        let mut next = || Ok(None);
        let mut typed = TypedAhead::default();
        let mut ui = TransferUi::new(&mut draw, &mut next, &mut typed);
        assert_eq!(ui.tick(&mut app), Wish::Cancel);
    }

    #[test]
    fn text_still_being_typed_when_the_transfer_ends_runs_no_commands() {
        let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut typed = TypedAhead::default();
        assert!(!typed.swallows(&key('q'), at(0)), "nothing was typed ahead");

        assert_eq!(typed.transfer_wish(&key('n'), at(0)), Wish::Continue);
        assert!(typed.swallows(&key('s'), at(600)));
        assert!(typed.swallows(&key('q'), at(1200)), "each key extends it");
        assert!(!typed.swallows(&key('q'), at(2300)), "a pause ends it");

        assert_eq!(typed.transfer_wish(&key('n'), at(3000)), Wish::Continue);
        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        assert!(!typed.swallows(&esc, at(3100)), "Esc ends it too");
        assert!(!typed.swallows(&key('q'), at(3200)));
    }
}
