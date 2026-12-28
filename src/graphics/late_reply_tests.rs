use super::super::typed::typed_keys;
use super::*;

fn keys(bytes: &[u8]) -> Vec<KeyEvent> {
    typed_keys(bytes).keys
}

/// A whole reply as crossterm reports it. Cut in two, or it would be
/// recognised as one.
fn reply() -> Vec<KeyEvent> {
    [keys(b"\x1b_Gi=3"), keys(b"1;OK\x1b\\")].concat()
}

/// What is acted on when each piece arrives and is followed by silence.
fn acted_on(late: &mut LateReply, pieces: &[&[u8]], silence: Duration) -> Vec<KeyEvent> {
    let mut now = Instant::now();
    let mut acted = Vec::new();
    for piece in pieces {
        for key in keys(piece) {
            acted.extend(late.filter(key));
        }
        // As the event loop looks: at once, then after each wait.
        acted.extend(late.nothing_arrived(now));
        now += silence;
        acted.extend(late.nothing_arrived(now));
    }
    acted
}

const SECOND: Duration = Duration::from_secs(1);

#[test]
fn a_reply_cut_anywhere_runs_no_command() {
    for reply in [
        &b"\x1b_Gi=31;OK\x1b\\"[..],
        b"\x1b_Gi=31;ENOTSUPPORTED:Command not implemented\x1b\\",
    ] {
        for cut in 0..=reply.len() {
            let mut late = LateReply::new();
            let (one, two) = reply.split_at(cut);
            let acted = acted_on(&mut late, &[b"j", one, two, b"Gk"], SECOND);
            let mut expected = keys(b"jGk");
            if cut == 1 {
                // Out before anything told it from a real one.
                expected.insert(1, KeyCode::Esc.into());
            }
            assert_eq!(acted, expected, "cut at {cut}");
        }
    }
}

#[test]
fn an_escape_is_held_only_briefly_and_a_cut_reply_that_follows_is_dropped_whole() {
    let mut late = LateReply::new();
    assert_eq!(late.hold(), None);
    assert!(late.filter(KeyCode::Esc.into()).is_empty());
    assert!(late.hold().is_some_and(|hold| hold <= HOLD));
    for key in keys(b"_Gi=31;OK\x1b\\") {
        assert!(late.filter(key).is_empty(), "{key:?}");
    }
    assert_eq!(late.hold(), None);

    // The same for the terminal attributes.
    assert!(late.filter(KeyCode::Esc.into()).is_empty());
    for key in keys(b"[?62;22c") {
        assert!(late.filter(key).is_empty(), "{key:?}");
    }
    assert_eq!(late.filter(KeyCode::Char('c').into()), keys(b"c"));
}

#[test]
fn keys_a_person_types_all_work() {
    let typed: &[u8] = b"\x1bj\x1b\x1b_x\x1bf\x1b_j\x1b[A\x1b[\x03";
    let mut late = LateReply::new();
    let mut acted = Vec::new();
    let mut expected = Vec::new();
    for byte in typed {
        let key = keys(&[*byte])[0];
        expected.push(key);
        acted.extend(late.filter(key));
    }
    assert_eq!(acted, expected, "fast");

    let pieces: Vec<&[u8]> = typed.chunks(1).collect();
    let mut late = LateReply::new();
    assert_eq!(acted_on(&mut late, &pieces, SECOND), expected, "slowly");

    let alt = KeyEvent::new(KeyCode::Char('_'), KeyModifiers::ALT);
    let mut late = LateReply::new();
    assert!(late.filter(alt).is_empty());
    assert_eq!(late.filter(KeyCode::Char('j').into())[0], alt);
}

/// Pressing keys that look like a reply costs a moment, not the keyboard.
#[test]
fn what_only_looks_like_a_reply_ends_by_itself() {
    let mut late = LateReply::new();
    let opening = keys(b"\x1b_G");
    let jay: KeyEvent = KeyCode::Char('j').into();
    for key in opening.clone() {
        assert!(late.filter(key).is_empty());
    }
    let through = (0..200).filter(|_| !late.filter(jay).is_empty()).count();
    assert_eq!(through, 200 - LONGEST);

    for key in opening {
        assert!(late.filter(key).is_empty());
    }
    let interrupt = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(late.filter(interrupt), [interrupt], "even inside a reply");
    let start = Instant::now();
    late.nothing_arrived(start);
    late.nothing_arrived(start + REST);
    assert_eq!(late.filter(jay), [jay]);
}

/// The keys of a reply can be handled many seconds apart when each is
/// followed by a slow draw. Only seen silence counts.
#[test]
fn a_slow_app_does_not_end_the_watch_but_a_silent_terminal_does() {
    let mut late = LateReply::new();
    let start = Instant::now();
    late.nothing_arrived(start);
    for (i, key) in reply().into_iter().enumerate() {
        assert!(late.filter(key).is_empty(), "{i}");
        // One look right after, then a minute of drawing.
        late.nothing_arrived(start + Duration::from_secs(60) * (i as u32 + 1));
    }
    assert!(!late.is_over());
    let end = start + Duration::from_secs(3600);
    late.nothing_arrived(end);
    late.nothing_arrived(end + WATCH);
    assert!(late.is_over());
}

/// Only the reply's own bytes come without a pause after its `ESC _`.
#[test]
fn an_underscore_typed_after_an_escape_is_held_only_briefly() {
    let mut late = LateReply::new();
    let acted = acted_on(&mut late, &[b"\x1b", b"_", b"Good"], HOLD);
    assert_eq!(acted, [keys(b"\x1b"), keys(b"_Good")].concat());
}

/// A terminal that has said nothing yet is slow: its reply can be cut for
/// longer. That ends with its first answer, or after a few seconds.
#[test]
fn an_escape_is_held_longer_while_a_slow_terminal_has_not_answered() {
    let hold_escape = |late: &mut LateReply| {
        assert!(late.filter(KeyCode::Esc.into()).is_empty());
        let hold = late.hold().unwrap();
        late.nothing_arrived(Instant::now());
        hold
    };
    let mut late = LateReply::unanswered();
    assert_eq!(hold_escape(&mut late), SLOW_HOLD);
    for key in reply() {
        assert!(late.filter(key).is_empty());
    }
    assert_eq!(hold_escape(&mut late), HOLD);

    let mut late = LateReply::unanswered();
    let start = Instant::now();
    late.nothing_arrived(start);
    late.nothing_arrived(start + SLOW_WATCH);
    assert_eq!(hold_escape(&mut late), HOLD);
    assert_eq!(hold_escape(&mut LateReply::new()), HOLD);
}
