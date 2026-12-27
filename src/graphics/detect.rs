//! Whether the terminal shows images, decided once at start-up.
//!
//! The terminal is asked: a kitty graphics query, then a request every
//! terminal answers (primary device attributes, DA1). DA1 answered without a
//! graphics reply means no support, with no need to wait for a timeout. The
//! reply decides, not the terminal's name; only iTerm2, whose own protocol
//! has no such query, is recognised from the environment.

use std::ffi::{OsStr, OsString};
use std::time::Duration;

use super::Protocol;

/// Set to anything but an empty value to never show images.
const OPT_OUT: &str = "IRKLESS_NO_IMAGES";

/// A one-pixel query (`a=q`: decode, but store and draw nothing), then DA1.
pub(super) const QUERY: &[u8] = b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c";

/// What the terminal said to [`QUERY`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    /// It takes kitty graphics.
    Graphics,
    /// It answered DA1 only, or refused the query.
    NoGraphics,
    /// No DA1 in time. A late reply can still arrive.
    Silent,
    /// It couldn't be asked.
    NotAsked,
}

/// The outcome of [`detect`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Detected {
    pub protocol: Option<Protocol>,
    /// The terminal was asked and hasn't finished answering: guard the
    /// keyboard with [`super::late_reply::LateReply`].
    pub reply_pending: bool,
}

impl Detected {
    const NOTHING: Self = Self {
        protocol: None,
        reply_pending: false,
    };
}

/// How crossterm's own start-up query went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyboardProbe {
    /// It wasn't sent.
    NotSent,
    /// Answered after this long, a measure of the connection.
    Answered(Duration),
    /// The terminal said nothing for two seconds. It ends in the same request
    /// as ours, so asking again is pointless.
    Unanswered,
}

/// Ask the terminal this process runs in. Call it in raw mode, on the
/// alternate screen, before anything reads events, and clear the screen
/// afterwards: a terminal that doesn't know the query may print it.
pub(crate) fn detect(is_terminal: bool, probe: KeyboardProbe) -> Detected {
    decide(
        is_terminal,
        |name| std::env::var_os(name),
        || patience(probe).map_or(Answer::NotAsked, ask),
    )
}

#[cfg(unix)]
fn ask(patience: Duration) -> Answer {
    super::tty::ask(patience)
}

/// The Windows console has no way to read a reply without `unsafe`.
#[cfg(not(unix))]
fn ask(_patience: Duration) -> Answer {
    Answer::NotAsked
}

/// How long to wait for the reply; `None`: don't ask. Terminals answer within milliseconds; a
/// slow connection gets a few of its round trips, but never over a second.
fn patience(probe: KeyboardProbe) -> Option<Duration> {
    const SHORT: Duration = Duration::from_millis(200);
    const LONG: Duration = Duration::from_secs(1);
    match probe {
        KeyboardProbe::NotSent => Some(SHORT),
        KeyboardProbe::Answered(took) => Some((took * 4).clamp(SHORT, LONG)),
        KeyboardProbe::Unanswered => None,
    }
}

fn decide(
    is_terminal: bool,
    env: impl Fn(&str) -> Option<OsString>,
    ask: impl FnOnce() -> Answer,
) -> Detected {
    if !is_terminal || !may_ask(&env) {
        return Detected::NOTHING;
    }
    let answer = ask();
    let protocol = match answer {
        Answer::Graphics => Some(Protocol::Kitty),
        Answer::NoGraphics | Answer::NotAsked if is_iterm2(&env) => Some(Protocol::Iterm2),
        _ => None,
    };
    Detected {
        protocol,
        reply_pending: answer == Answer::Silent,
    }
}

/// Whether images are wanted and the query is safe to send here.
fn may_ask(env: &impl Fn(&str) -> Option<OsString>) -> bool {
    let set = |name: &str| env(name).is_some_and(|value| !value.is_empty());
    let term = env("TERM").unwrap_or_default();
    let term = term.to_string_lossy();
    let program = env("TERM_PROGRAM").unwrap_or_default();
    // herdr passes images on and tracks them; its panes may still inherit
    // the variables of a multiplexer it was started from.
    let in_multiplexer = program != "herdr" && ["TMUX", "STY", "ZELLIJ"].into_iter().any(set);
    !set(OPT_OUT)
        && !in_multiplexer
        && !term.starts_with("screen")
        && !term.starts_with("tmux")
        && !matches!(&*term, "" | "dumb" | "linux")
        // Prints the query instead of ignoring it.
        && program != "Apple_Terminal"
}

/// iTerm2 by name. `LC_TERMINAL` travels over ssh, where `TERM_PROGRAM`
/// doesn't, but it also leaks into other terminals started from iTerm2, so
/// it counts only when nothing else is named.
fn is_iterm2(env: &impl Fn(&str) -> Option<OsString>) -> bool {
    match env("TERM_PROGRAM") {
        Some(program) => program == OsStr::new("iTerm.app"),
        None => env("LC_TERMINAL").is_some_and(|name| name == "iTerm2"),
    }
}

/// Read the terminal's answer out of `input`, which may also hold keys typed
/// meanwhile. `None` until DA1 has arrived.
pub(super) fn parse(input: &[u8]) -> Option<Answer> {
    let end = da1_end(input)?;
    let graphics = find(&input[..end], b"\x1b_G").is_some_and(|start| {
        let reply = &input[start + 3..end];
        find(reply, b"\x1b\\").is_some_and(|stop| {
            let mut parts = reply[..stop].splitn(2, |b| *b == b';');
            let ours = parts
                .next()
                .is_some_and(|keys| keys.split(|b| *b == b',').any(|key| key == b"i=31"));
            ours && parts.next() == Some(b"OK")
        })
    });
    Some(if graphics {
        Answer::Graphics
    } else {
        Answer::NoGraphics
    })
}

/// Where the DA1 reply (`ESC [ ? digits ; … c`) ends.
fn da1_end(input: &[u8]) -> Option<usize> {
    const START: &[u8] = b"\x1b[?";
    let mut from = 0;
    while let Some(at) = find(&input[from..], START) {
        let body = from + at + START.len();
        let len = input[body..]
            .iter()
            .take_while(|b| b.is_ascii_digit() || **b == b';')
            .count();
        if input.get(body + len) == Some(&b'c') {
            return Some(body + len + 1);
        }
        from = body;
    }
    None
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KITTY: &[u8] = b"\x1b_Gi=31;OK\x1b\\\x1b[?62;c";

    fn decided(vars: &[(&str, &str)], answer: Answer) -> Detected {
        let env = |name: &str| {
            let found = vars.iter().find(|(key, _)| *key == name);
            found.map(|(_, value)| OsString::from(value))
        };
        decide(true, env, || answer)
    }

    /// With the terminal's own `TERM`, which it must not be asked without.
    fn protocol(vars: &[(&str, &str)], answer: Answer) -> Option<Protocol> {
        let vars = [&[("TERM", "xterm-256color")], vars].concat();
        decided(&vars, answer).protocol
    }

    #[test]
    fn the_reply_decides() {
        for (input, expected) in [
            (KITTY, Some(Answer::Graphics)),
            (b"\x1b[?62;22c", Some(Answer::NoGraphics)),
            (b"\x1b[?6c", Some(Answer::NoGraphics)),
            // An error, another query's reply, or one cut short is not a yes.
            (
                b"\x1b_Gi=31;ENOTSUPPORTED:x\x1b\\\x1b[?62c",
                Some(Answer::NoGraphics),
            ),
            (b"\x1b_Gi=7;OK\x1b\\\x1b[?62c", Some(Answer::NoGraphics)),
            (b"\x1b_Gi=31;OK\x1b[?62c", Some(Answer::NoGraphics)),
            (b"\x1b_Gi=31,p=1;OK\x1b\\\x1b[?1c", Some(Answer::Graphics)),
            // Keys and other replies around it.
            (
                b"jk\x1b[A\x1b[?0u\x1b_Gi=31;OK\x1b\\x\x1b[?62cj",
                Some(Answer::Graphics),
            ),
            // Not finished yet.
            (b"", None),
            (b"\x1b_Gi=31;OK\x1b\\", None),
            (b"\x1b_Gi=31;OK\x1b\\\x1b[?62;", None),
            (b"\x1b[?0u", None),
        ] {
            let shown = String::from_utf8_lossy(input).escape_debug().to_string();
            assert_eq!(parse(input), expected, "{shown}");
        }
        for cut in 0..KITTY.len() {
            assert_eq!(parse(&KITTY[..cut]), None, "{cut}");
        }
    }

    #[test]
    fn a_terminal_that_says_yes_is_used_whatever_its_name() {
        for name in ["ghostty", "WezTerm", "herdr", "iTerm.app", "new-one"] {
            let vars = [("TERM_PROGRAM", name)];
            assert_eq!(protocol(&vars, Answer::Graphics), Some(Protocol::Kitty));
        }
        for name in ["ghostty", "WezTerm", "herdr", "vscode"] {
            let vars = [("TERM_PROGRAM", name)];
            assert_eq!(protocol(&vars, Answer::NoGraphics), None, "{name}");
        }
    }

    #[test]
    fn iterm2_is_known_by_name_when_it_does_not_take_kitty_graphics() {
        let here = [("TERM_PROGRAM", "iTerm.app")];
        let over_ssh = [("LC_TERMINAL", "iTerm2")];
        let leaked = [("TERM_PROGRAM", "ghostty"), ("LC_TERMINAL", "iTerm2")];
        for answer in [Answer::NoGraphics, Answer::NotAsked] {
            assert_eq!(protocol(&here, answer), Some(Protocol::Iterm2));
            assert_eq!(protocol(&over_ssh, answer), Some(Protocol::Iterm2));
            assert_eq!(protocol(&leaked, answer), None);
        }
        assert_eq!(protocol(&here, Answer::Silent), None);
    }

    #[test]
    fn nothing_is_asked_where_it_could_do_harm_or_is_not_wanted() {
        let never = || panic!("the terminal must not be asked");
        for vars in [
            &[("TERM", "xterm-kitty"), ("IRKLESS_NO_IMAGES", "1")][..],
            &[("TERM", "xterm-kitty"), ("TMUX", "/tmp/tmux-1/default,1,0")],
            &[("TERM", "xterm-kitty"), ("STY", "1.pts-0")],
            &[("TERM", "xterm-kitty"), ("ZELLIJ", "0")],
            &[("TERM", "screen-256color")],
            &[("TERM", "tmux-256color"), ("TERM_PROGRAM", "herdr")],
            &[("TERM", "dumb")],
            &[("TERM", "linux")],
            &[],
            &[("TERM", "xterm"), ("TERM_PROGRAM", "Apple_Terminal")],
        ] {
            let env = |name: &str| {
                let found = vars.iter().find(|(key, _)| *key == name);
                found.map(|(_, value)| OsString::from(value))
            };
            assert_eq!(decide(true, env, never), Detected::NOTHING, "{vars:?}");
        }
        let kitty = |name: &str| (name == "TERM").then(|| OsString::from("xterm-kitty"));
        assert_eq!(decide(false, kitty, never), Detected::NOTHING, "a pipe");
    }

    #[test]
    fn an_empty_opt_out_and_an_inherited_multiplexer_do_not_count() {
        let vars = [("IRKLESS_NO_IMAGES", "")];
        assert_eq!(protocol(&vars, Answer::Graphics), Some(Protocol::Kitty));
        let vars = [("TERM_PROGRAM", "herdr"), ("TMUX", "/tmp/x,1,0")];
        assert_eq!(protocol(&vars, Answer::Graphics), Some(Protocol::Kitty));
    }

    #[test]
    fn only_a_silent_terminal_may_still_reply() {
        let term = [("TERM", "xterm")];
        assert!(decided(&term, Answer::Silent).reply_pending);
        for answer in [Answer::Graphics, Answer::NoGraphics, Answer::NotAsked] {
            assert!(!decided(&term, answer).reply_pending);
        }
    }

    #[test]
    fn the_wait_is_short_and_bounded() {
        let ms = Duration::from_millis;
        for (probe, expected) in [
            (KeyboardProbe::NotSent, Some(ms(200))),
            (KeyboardProbe::Answered(ms(3)), Some(ms(200))),
            (KeyboardProbe::Answered(ms(120)), Some(ms(480))),
            (KeyboardProbe::Answered(ms(1900)), Some(ms(1000))),
            (KeyboardProbe::Unanswered, None),
        ] {
            assert_eq!(patience(probe), expected);
        }
    }
}
