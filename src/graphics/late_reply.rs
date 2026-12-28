//! A graphics reply that arrives after the wait for it ended.
//!
//! crossterm doesn't know the reply (`ESC _ G … ESC \`) and reports it as
//! `Alt+_`, the characters between, and `Alt+\`; cut after an `ESC`, as `Esc`
//! and then the rest. Read as keys those would run commands (`G`, `i`, …), so
//! they are dropped here. The DA1 reply after it (`ESC [ ? … c`) is known to
//! crossterm, but not when it is cut after its `ESC`.
//!
//! Time counts only while the terminal is seen to be silent, never while the
//! app is busy drawing: a slow draw must not make the rest of a reply, long
//! since arrived, pass for keys.

use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// How long a silent terminal is still expected to reply.
const WATCH: Duration = Duration::from_secs(10);

/// How long the rest of a reply may take.
const REST: Duration = Duration::from_secs(3);

/// How long an `Esc`, or an `[` right after it, waits to see whether a reply
/// follows. Short enough not to be noticed by whoever pressed it.
const HOLD: Duration = Duration::from_millis(100);

/// The same for a terminal that has said nothing yet, for its first seconds:
/// on such a connection a reply can be cut for longer, and keys take a while
/// anyway. An `Esc` that is really the start of a reply closes a form.
const SLOW_HOLD: Duration = Duration::from_millis(500);
const SLOW_WATCH: Duration = Duration::from_secs(3);

/// No reply is longer, so a user whose keys look like the start of one loses
/// at most this many.
const LONGEST: usize = 100;

/// Drops the keys of a late reply. Make one only when a reply may still come.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LateReply {
    state: State,
    /// Whether the terminal has answered anything at all.
    answered: bool,
    /// How long the terminal has been silent, in all and since the last key.
    watched: Duration,
    quiet: Duration,
    silent_at: Option<Instant>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Watching,
    /// An `Esc`: held back, or let through after [`HOLD`] or before a resize.
    Escape(Option<KeyEvent>),
    /// `ESC _`, a graphics reply if `G` is next. Held back, but for what a
    /// resize let through.
    Graphics(Vec<KeyEvent>),
    /// The same for `ESC [`, a DA1 reply if `?` is next.
    Attributes(Vec<KeyEvent>),
    /// In a graphics reply, with this many keys left at most.
    InGraphics {
        left: usize,
        escaped: bool,
    },
    /// In a DA1 reply.
    InAttributes,
}

/// A key as the bytes of a reply give it.
enum Byte {
    Escape,
    Plain(char),
    Alt(char),
}

/// Whether an underscore alone is held, without its `Esc`.
const fn is_plain(held: &[KeyEvent]) -> bool {
    matches!(held, [key] if !key.modifiers.contains(KeyModifiers::ALT))
}

/// `None`: no byte of a reply is reported like this.
fn as_byte(key: &KeyEvent) -> Option<Byte> {
    if key.kind != KeyEventKind::Press {
        return None;
    }
    let modifiers = key.modifiers.difference(KeyModifiers::SHIFT);
    match key.code {
        KeyCode::Esc if modifiers.is_empty() => Some(Byte::Escape),
        KeyCode::Char(c) if modifiers.is_empty() => Some(Byte::Plain(c)),
        KeyCode::Char(c) if modifiers == KeyModifiers::ALT => Some(Byte::Alt(c)),
        _ => None,
    }
}

impl LateReply {
    /// For a terminal that has answered something else.
    pub(crate) const fn new() -> Self {
        Self {
            state: State::Watching,
            answered: true,
            watched: Duration::ZERO,
            quiet: Duration::ZERO,
            silent_at: None,
        }
    }

    /// For a terminal that has said nothing yet.
    pub(crate) fn unanswered() -> Self {
        Self {
            answered: false,
            ..Self::new()
        }
    }

    /// The start of a DA1 reply was read already.
    pub(super) fn expect_attributes(&mut self) {
        self.state = State::InAttributes;
        self.answered = true;
    }

    /// `key` has arrived. Returns the keys to act on now, in order.
    pub(crate) fn filter(&mut self, key: KeyEvent) -> Vec<KeyEvent> {
        self.quiet = Duration::ZERO;
        self.silent_at = None;
        let Some(byte) = as_byte(&key) else {
            // A release or a lone modifier says nothing about what was typed.
            if key.kind == KeyEventKind::Release || matches!(key.code, KeyCode::Modifier(_)) {
                return vec![key];
            }
            // Never part of a reply, so `Ctrl+C` works even inside one.
            let mut keys = self.let_go();
            keys.push(key);
            return keys;
        };
        match (&mut self.state, byte) {
            (State::InGraphics { escaped, .. }, Byte::Escape) => *escaped = true,
            (State::InGraphics { .. }, Byte::Alt('\\'))
            | (State::InGraphics { escaped: true, .. }, Byte::Plain('\\')) => {
                self.state = State::Watching;
            }
            (State::InGraphics { left, escaped }, _) => {
                *escaped = false;
                *left -= 1;
                if *left == 0 {
                    self.state = State::Watching;
                }
            }
            (State::InAttributes, Byte::Plain('0'..='9' | ';')) => {}
            (State::InAttributes, Byte::Plain('c')) => self.state = State::Watching,
            (State::Graphics(_), Byte::Plain('G')) => {
                self.answered = true;
                self.state = State::InGraphics {
                    left: LONGEST,
                    escaped: false,
                };
            }
            (State::Attributes(_), Byte::Plain('?')) => self.expect_attributes(),
            (State::Escape(held), Byte::Plain('_')) => {
                self.state = State::Graphics(held.take().into_iter().chain([key]).collect());
            }
            (State::Escape(held), Byte::Plain('[')) => {
                self.state = State::Attributes(held.take().into_iter().chain([key]).collect());
            }
            // Not a reply after all: what was held comes first.
            (_, byte) => {
                let mut keys = self.let_go();
                self.state = match byte {
                    Byte::Escape => State::Escape(Some(key)),
                    Byte::Alt('_') => State::Graphics(vec![key]),
                    _ => {
                        keys.push(key);
                        State::Watching
                    }
                };
                return keys;
            }
        }
        Vec::new()
    }

    /// Nothing had arrived by `now`. Returns keys that were held back and turn
    /// out not to start a reply.
    pub(crate) fn nothing_arrived(&mut self, now: Instant) -> Vec<KeyEvent> {
        if let Some(before) = self.silent_at.replace(now) {
            let silent = now.saturating_duration_since(before);
            self.quiet += silent;
            self.watched += silent;
        }
        if let State::Escape(held @ Some(_)) = &mut self.state {
            // A `_` that comes later still belongs to it.
            return held.take().into_iter().collect();
        }
        if self.hold().is_some() {
            return self.let_go();
        }
        if self.quiet >= REST {
            let keys = self.let_go();
            self.state = State::Watching;
            return keys;
        }
        Vec::new()
    }

    /// How long to wait for the next key before calling
    /// [`Self::nothing_arrived`], while one is held back for it.
    pub(crate) fn hold(&self) -> Option<Duration> {
        match &self.state {
            State::Escape(Some(_)) if !self.answered && self.watched < SLOW_WATCH => {
                Some(SLOW_HOLD)
            }
            State::Escape(Some(_)) | State::Attributes(_) => Some(HOLD),
            // Its `Esc` is long out: more likely typed than cut twice.
            State::Graphics(held) if is_plain(held) => Some(HOLD),
            _ => None,
        }
    }

    /// The mouse, a paste or a focus change has arrived. Returns the keys held
    /// back, which came before it. The terminal sends these in the same stream
    /// as its reply, so never inside one: what was held was typed.
    pub(crate) fn interrupted(&mut self) -> Vec<KeyEvent> {
        self.let_go()
    }

    /// The window has another size. Returns the keys held back, which came
    /// before it. A signal says so, not the terminal's stream, so it can land
    /// inside a reply: the rest is still expected.
    pub(crate) fn resized(&mut self) -> Vec<KeyEvent> {
        // The redraw it causes is no silence.
        self.silent_at = None;
        match &mut self.state {
            State::Escape(held) => held.take().into_iter().collect(),
            State::Graphics(held) | State::Attributes(held) => std::mem::take(held),
            State::Watching | State::InGraphics { .. } | State::InAttributes => Vec::new(),
        }
    }

    /// Whether no reply is expected any more.
    pub(crate) fn is_over(&self) -> bool {
        self.watched >= WATCH && matches!(self.state, State::Watching | State::Escape(None))
    }

    /// The keys held back, if any. Inside a reply it goes on.
    fn let_go(&mut self) -> Vec<KeyEvent> {
        match &mut self.state {
            State::InGraphics { .. } | State::InAttributes => Vec::new(),
            state => match std::mem::replace(state, State::Watching) {
                State::Escape(held) => held.into_iter().collect(),
                State::Graphics(held) | State::Attributes(held) => held,
                _ => Vec::new(),
            },
        }
    }
}

#[cfg(test)]
#[path = "late_reply_tests.rs"]
mod tests;
