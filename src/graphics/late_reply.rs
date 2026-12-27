//! A graphics reply that arrives after the wait for it ended.
//!
//! crossterm doesn't know the reply (`ESC _ G … ESC \`) and reports it as
//! `Alt+_`, the characters between, and `Alt+\`. Read as keys those would run
//! commands (`G`, `i`, …), so they are dropped here. The DA1 reply after it
//! needs no help: crossterm consumes that one.

use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// How long after start-up a reply is still looked for.
const WATCH: Duration = Duration::from_secs(10);

/// A reply arrives in one go, so a user who really pressed `Alt+_` loses at
/// most the keys of this moment.
const BURST: Duration = Duration::from_millis(250);

/// Drops the keys of one late reply. Make one only when a reply is pending.
pub(crate) struct LateReply {
    until: Instant,
    /// Inside the reply; it must end by then.
    burst_ends: Option<Instant>,
}

impl LateReply {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            until: now + WATCH,
            burst_ends: None,
        }
    }

    /// Whether `key` is part of the reply and must not be acted on.
    pub(crate) fn swallows(&mut self, key: &KeyEvent, now: Instant) -> bool {
        let alt = |c| key.code == KeyCode::Char(c) && key.modifiers.contains(KeyModifiers::ALT);
        match self.burst_ends {
            Some(end) if now < end => {
                if alt('\\') {
                    self.burst_ends = None;
                    self.until = now;
                }
                true
            }
            _ => {
                let starts = now < self.until && alt('_');
                self.burst_ends = starts.then(|| now + BURST);
                starts
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(c: char, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), modifiers)
    }

    #[test]
    fn a_late_reply_runs_no_commands_and_later_keys_work() {
        let start = Instant::now();
        let mut late = LateReply::new(start);
        let plain = |c| key(c, KeyModifiers::NONE);
        let now = start + Duration::from_secs(1);
        assert!(!late.swallows(&plain('j'), now), "keys before it work");
        assert!(late.swallows(&key('_', KeyModifiers::ALT), now));
        for c in "Gi=31;OK".chars() {
            assert!(late.swallows(&plain(c), now), "{c}");
        }
        assert!(late.swallows(&key('\\', KeyModifiers::ALT), now));
        assert!(!late.swallows(&plain('G'), now));
        assert!(
            !late.swallows(&key('_', KeyModifiers::ALT), now),
            "only one"
        );
    }

    #[test]
    fn the_guard_ends_by_itself() {
        let start = Instant::now();
        let alt = key('_', KeyModifiers::ALT);
        let j = key('j', KeyModifiers::NONE);
        let mut late = LateReply::new(start);
        assert!(late.swallows(&alt, start));
        assert!(!late.swallows(&j, start + BURST), "a real Alt+_");
        assert!(!late.swallows(&alt, start + WATCH));
    }
}
