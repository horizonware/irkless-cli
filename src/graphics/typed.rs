//! Keys typed while the terminal was being asked, out of the raw bytes read
//! together with its reply.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// What [`typed_keys`] found.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Typed {
    /// The keys as crossterm would have reported them.
    pub keys: Vec<KeyEvent>,
    /// The bytes end within a DA1 reply.
    pub in_attributes: bool,
}

/// The keys in `input`: characters, `Enter`, `Tab`, `Backspace`, `Esc` and
/// those with `Ctrl` or `Alt`. Complete replies are left out, and so are other
/// sequences (arrows, a mouse event) and pasted text, which must not run as
/// commands. A graphics reply that is cut short is given as keys, for
/// [`super::late_reply::LateReply`] to recognise.
pub(super) fn typed_keys(mut input: &[u8]) -> Typed {
    const PASTE_ENDS: &[u8] = b"\x1b[201~";
    let mut found = Typed::default();
    while let Some((&byte, rest)) = input.split_first() {
        input = rest;
        let key = match byte {
            0x1b => match rest {
                [b'_', b'G', reply @ ..] if after(reply, b"\x1b\\").is_some() => {
                    input = after(reply, b"\x1b\\").unwrap_or_default();
                    continue;
                }
                [b'[', sequence @ ..] if !sequence.is_empty() => {
                    let end = sequence.iter().position(|b| (b'@'..=b'~').contains(b));
                    found.in_attributes = end.is_none() && sequence[0] == b'?';
                    input = end.map_or(&[], |end| &sequence[end + 1..]);
                    if sequence.starts_with(b"200~") {
                        input = after(sequence, PASTE_ENDS).unwrap_or_default();
                    }
                    continue;
                }
                // How some terminals send arrows and function keys.
                [b'O', _, more @ ..] => {
                    input = more;
                    continue;
                }
                [c @ b' '..=b'~', more @ ..] => {
                    input = more;
                    let mut key = character(char::from(*c));
                    key.modifiers |= KeyModifiers::ALT;
                    key
                }
                _ => KeyCode::Esc.into(),
            },
            b'\r' => KeyCode::Enter.into(),
            b'\t' => KeyCode::Tab.into(),
            0x7f => KeyCode::Backspace.into(),
            0x01..=0x1a => {
                let c = char::from(byte - 1 + b'a');
                KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
            }
            b' '..=b'~' => character(char::from(byte)),
            0xc2..=0xf4 => {
                let length = match byte {
                    0xc2..=0xdf => 1,
                    0xe0..=0xef => 2,
                    _ => 3,
                };
                let bytes = [&[byte], &rest[..length.min(rest.len())]].concat();
                let Some(c) = std::str::from_utf8(&bytes)
                    .ok()
                    .and_then(|s| s.chars().next())
                else {
                    continue;
                };
                input = &rest[length..];
                character(c)
            }
            _ => continue,
        };
        found.keys.push(key);
    }
    found
}

fn character(c: char) -> KeyEvent {
    let shift = if c.is_uppercase() {
        KeyModifiers::SHIFT
    } else {
        KeyModifiers::NONE
    };
    KeyEvent::new(KeyCode::Char(c), shift)
}

/// What follows the first `end` in `input`.
fn after<'a>(input: &'a [u8], end: &[u8]) -> Option<&'a [u8]> {
    let at = input.windows(end.len()).position(|w| w == end)?;
    Some(&input[at + end.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(input: &[u8]) -> String {
        let name = |key: &KeyEvent| {
            let code = match key.code {
                KeyCode::Char(c) => c.to_string(),
                code => format!("<{code:?}>"),
            };
            let with = |modifier, mark| {
                if key.modifiers.contains(modifier) {
                    mark
                } else {
                    ""
                }
            };
            let ctrl = with(KeyModifiers::CONTROL, "^");
            format!("{ctrl}{}{code}", with(KeyModifiers::ALT, "+"))
        };
        typed_keys(input).keys.iter().map(name).collect()
    }

    #[test]
    fn keys_are_found_around_the_replies() {
        for (input, expected) in [
            (&b"\x1b_Gi=31;OK\x1b\\\x1b[?62;c"[..], ""),
            (b"2\x1b_Gi=31;OK\x1b\\j\x1b[?62;ck", "2jk"),
            (
                b"nBuy\x20\xc3\xa9\r\x7f\t\x03",
                "nBuy \u{e9}<Enter><Backspace><Tab>^c",
            ),
            (b"\x1bf\x1b", "+f<Esc>"),
            // Arrows, a mouse event and a paste are no text.
            (b"\x1b[A\x1bOB\x1b[<0;3;4Mj", "j"),
            (b"a\x1b[200~dd\rq\x1b[201~b\x1b[200~x", "ab"),
            // Cut short: for the guard to see.
            (b"j\x1b_Gi=3", "j+_Gi=3"),
            // Not text at all.
            (b"\xff\xc3", ""),
            (b"\xe2\x82", ""),
        ] {
            assert_eq!(shown(input), expected, "{input:?}");
        }
        assert!(typed_keys(b"j\x1b[?6").in_attributes);
        assert!(!typed_keys(b"j\x1b[?6c").in_attributes);
        assert!(!typed_keys(b"\x1b[1;").in_attributes);
    }

    #[test]
    fn upper_case_letters_look_as_they_do_from_the_keyboard() {
        let shifted = KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT);
        assert_eq!(typed_keys(b"G").keys, [shifted]);
    }
}
