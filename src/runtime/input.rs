//! The keyboard and mouse. Everything that reads events while the TUI is up
//! does it here, so a late reply of the terminal never passes for keys.

use std::collections::VecDeque;
use std::io;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{self, Event};

use crate::graphics::late_reply::LateReply;

/// The next event, waiting at most so long. `None`: nothing arrived.
type Read = Box<dyn FnMut(Duration) -> io::Result<Option<Event>>>;

pub(crate) struct Input {
    read: Read,
    /// Set while the terminal may still answer a question from start-up.
    late_reply: Option<LateReply>,
    /// Arrived already, in order.
    ready: VecDeque<Event>,
}

impl Input {
    /// Input that `read` gives.
    #[cfg(test)]
    pub(super) fn from(read: impl FnMut(Duration) -> io::Result<Option<Event>> + 'static) -> Self {
        Self {
            read: Box::new(read),
            late_reply: None,
            ready: VecDeque::new(),
        }
    }

    /// Input from the terminal, after `typed`.
    pub(super) fn new(
        late_reply: Option<LateReply>,
        typed: impl IntoIterator<Item = event::KeyEvent>,
    ) -> Self {
        let read = |wait| {
            if event::poll(wait)? {
                event::read().map(Some)
            } else {
                Ok(None)
            }
        };
        Self {
            read: Box::new(read),
            late_reply,
            ready: typed.into_iter().map(Event::Key).collect(),
        }
    }

    /// The next event, waiting at most `wait` for one. The keys of a late
    /// reply are read and dropped in one go, without a draw between them.
    pub(crate) fn next(&mut self, wait: Duration) -> io::Result<Option<Event>> {
        loop {
            if let Some(event) = self.ready.pop_front() {
                return Ok(Some(event));
            }
            let hold = self.late_reply.as_ref().and_then(LateReply::hold);
            let arrived = (self.read)(hold.unwrap_or(wait))?;
            let Some(late) = &mut self.late_reply else {
                return Ok(arrived);
            };
            match arrived {
                Some(Event::Key(key)) => {
                    self.ready
                        .extend(late.filter(key).into_iter().map(Event::Key));
                }
                Some(event) => {
                    let held = match event {
                        Event::Resize(..) => late.resized(),
                        _ => late.interrupted(),
                    };
                    self.ready.extend(held.into_iter().map(Event::Key));
                    self.ready.push_back(event);
                }
                None => {
                    let keys = late.nothing_arrived(Instant::now());
                    if late.is_over() {
                        self.late_reply = None;
                    }
                    if keys.is_empty() {
                        return Ok(None);
                    }
                    self.ready.extend(keys.into_iter().map(Event::Key));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};

    const WAIT: Duration = Duration::from_millis(100);

    /// Input that gives `events`, one per read, and the waits it was read with.
    fn input(events: Vec<Option<Event>>) -> Input {
        let mut events = VecDeque::from(events);
        Input {
            read: Box::new(move |_| Ok(events.pop_front().flatten())),
            late_reply: Some(LateReply::new()),
            ready: VecDeque::new(),
        }
    }

    fn alt(c: char) -> Option<Event> {
        let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT);
        Some(Event::Key(key))
    }

    fn plain(text: &str) -> Vec<Option<Event>> {
        let key = |c| Some(Event::Key(KeyCode::Char(c).into()));
        text.chars().map(key).collect()
    }

    #[test]
    fn a_late_reply_is_read_in_one_go_and_dropped() {
        let mut events = vec![alt('_')];
        events.extend(plain("Gi=31;OK"));
        events.push(alt('\\'));
        events.extend(plain("j"));
        let mut input = input(events);
        assert_eq!(input.next(WAIT).unwrap(), plain("j")[0]);
        assert_eq!(input.next(WAIT).unwrap(), None);
    }

    #[test]
    fn a_held_escape_comes_out_within_one_call_and_nothing_is_lost() {
        let escape = || Some(Event::Key(KeyCode::Esc.into()));
        let mut input = input(vec![escape(), None, Some(Event::FocusGained), escape()]);
        assert_eq!(input.next(Duration::ZERO).unwrap(), escape());
        assert_eq!(input.next(WAIT).unwrap(), Some(Event::FocusGained));
        assert_eq!(input.next(WAIT).unwrap(), escape());
    }

    /// What the user did after the key must not come before it.
    #[test]
    fn a_held_key_comes_before_the_mouse_and_a_paste() {
        let escape = || Some(Event::Key(KeyCode::Esc.into()));
        let mouse = || {
            Some(Event::Mouse(MouseEvent {
                kind: MouseEventKind::Moved,
                column: 1,
                row: 1,
                modifiers: KeyModifiers::NONE,
            }))
        };
        for other in [mouse(), Some(Event::Paste("t".into()))] {
            for held in [escape(), alt('_'), plain("[").remove(0)] {
                let mut input = input(vec![escape(), held.clone(), other.clone(), other.clone()]);
                assert_eq!(input.next(WAIT).unwrap(), escape());
                assert_eq!(input.next(WAIT).unwrap(), held);
                assert_eq!(input.next(WAIT).unwrap(), other);
                assert_eq!(input.next(WAIT).unwrap(), other);
            }
        }
    }

    /// A resize comes from a signal, not from the bytes of the terminal, so it
    /// can land anywhere in a reply that was cut; so can several, while a
    /// window is dragged. What the cut let out came before the resize.
    #[test]
    fn resizes_inside_a_cut_reply_do_not_let_it_run_as_keys() {
        let escape = || Some(Event::Key(KeyCode::Esc.into()));
        let graphics = [plain("_Gi=31;OK"), vec![alt('\\')]].concat();
        for rest in [graphics, plain("[?62;22c")] {
            let reply = [vec![escape()], rest].concat();
            for late in [LateReply::new(), LateReply::unanswered()] {
                for cut in 1..reply.len() {
                    for second in cut..reply.len() {
                        let mut events = reply.clone();
                        events.insert(second, Some(Event::Resize(9, 9)));
                        events.insert(cut, Some(Event::Resize(8, 8)));
                        events.extend(plain("j"));
                        let mut input = input(events);
                        input.late_reply = Some(late.clone());

                        let mut keys = Vec::new();
                        let mut resizes = 0;
                        while let Some(event) = input.next(WAIT).unwrap() {
                            match event {
                                Event::Key(_) => keys.push(Some(event)),
                                _ => resizes += 1,
                            }
                        }
                        // At most the start, which is no command: the first
                        // resize let it out, or the second one after it.
                        let start = keys.len() - 1;
                        assert_eq!(keys[..start], reply[..start], "{cut}, {second}");
                        assert!(start <= 2, "{cut}, {second}: {keys:?}");
                        assert_eq!(keys[start], plain("j")[0]);
                        assert_eq!(resizes, 2);
                    }
                }
            }
        }
    }

    /// Whatever is typed that is no reply arrives whole and in order, whatever
    /// else happens in between.
    #[test]
    fn everything_that_is_no_reply_arrives_in_order() {
        let mouse = Event::Mouse(MouseEvent {
            kind: MouseEventKind::Moved,
            column: 1,
            row: 1,
            modifiers: KeyModifiers::NONE,
        });
        let kinds = [
            Some(Event::Key(KeyCode::Esc.into())),
            plain("_").remove(0),
            plain("[").remove(0),
            plain("j").remove(0),
            alt('_'),
            alt('\\'),
            None,
            Some(mouse),
            Some(Event::Resize(9, 9)),
        ];
        let enter = Event::Key(KeyCode::Enter.into());
        for late in [LateReply::new(), LateReply::unanswered()] {
            for n in 0..kinds.len().pow(5) {
                let nth = |place| kinds[n / kinds.len().pow(place) % kinds.len()].clone();
                let mut events: Vec<_> = (0..5).map(nth).collect();
                events.push(Some(enter.clone()));
                let expected: Vec<Event> = events.iter().flatten().cloned().collect();
                let mut input = input(events);
                input.late_reply = Some(late.clone());
                let mut arrived = Vec::new();
                while arrived.last() != Some(&enter) {
                    arrived.extend(input.next(WAIT).unwrap());
                }
                assert_eq!(arrived, expected);
            }
        }
    }

    #[test]
    fn keys_typed_before_the_app_was_ready_come_first() {
        let typed = [KeyCode::Char('2').into(), KeyCode::Char('j').into()];
        let mut input = Input::new(None, typed);
        assert_eq!(input.next(WAIT).unwrap(), plain("2")[0]);
        assert_eq!(input.next(WAIT).unwrap(), plain("j")[0]);
    }
}
