//! Untrusted text (task titles, names, notes, file contents, server replies)
//! made safe to show in a terminal. Everything that prints or draws such text
//! goes through here.

use std::fmt::Write as _;

/// Spaces a tab expands to.
const TAB_WIDTH: usize = 4;

/// One line of untrusted text (a title, a name, a table cell, a log message)
/// made safe to print: line breaks become spaces and invisible marks are
/// dropped, the rest as [`sanitize`].
pub(crate) fn sanitize_line(text: &str) -> String {
    let visible: String = text.chars().filter(|c| !is_invisible_mark(*c)).collect();
    sanitize(&visible).replace('\n', " ")
}

/// Make untrusted text safe to draw in a terminal. Escape sequences (CSI,
/// OSC and two-byte `ESC x`) are dropped whole; CRLF and lone CR become LF;
/// tabs expand to spaces; every other C0/C1 control, DEL, the bidi controls
/// (which can reorder what the eye sees) and the invisible marks become
/// U+FFFD. ZWJ, ZWNJ and variation selectors stay: joined emoji and Persian
/// or Indic text need them.
pub(crate) fn sanitize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                if skip_escape(&mut chars) {
                    out.push('\n');
                }
            }
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    out.push('\n');
                }
            }
            '\n' => out.push('\n'),
            '\t' => out.extend(std::iter::repeat_n(' ', TAB_WIDTH)),
            c if c.is_control() || is_bidi_override(c) || is_invisible_mark(c) => {
                out.push('\u{FFFD}')
            }
            c => out.push(c),
        }
    }
    out
}

/// Consume the rest of an escape sequence whose `ESC` was just read. An
/// unterminated sequence ends at a line break, so a stray `ESC ]` can't
/// swallow the rest of the file; returns true when it ended on one (the
/// caller keeps the break).
fn skip_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> bool {
    match chars.next() {
        // CSI: parameters and intermediates up to a final byte `@`..=`~`.
        Some('[') => {
            for c in chars.by_ref() {
                if c == '\n' {
                    return true;
                }
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        }
        // OSC / DCS / APC / PM / SOS: up to BEL or the string terminator.
        Some(']' | 'P' | '_' | '^' | 'X') => {
            while let Some(c) = chars.next() {
                if c == '\n' {
                    return true;
                }
                // BEL, or C1 ST (U+009C), ends the string.
                if c == '\u{7}' || c == '\u{9c}' {
                    break;
                }
                if c == '\u{1b}' && chars.peek() == Some(&'\\') {
                    chars.next();
                    break;
                }
            }
        }
        Some('\n') => return true,
        // Two-byte sequences (`ESC c`, `ESC 7`, …): the second char goes too.
        _ => {}
    }
    false
}

/// Escape, in serialised JSON, the characters JSON lets through raw but a
/// terminal may act on: DEL, the C1 controls and the bidi controls. They can
/// only sit inside strings, so `\uXXXX` keeps the JSON valid and its value
/// unchanged.
pub(crate) fn escape_json(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        if ('\u{7f}'..='\u{9f}').contains(&c) || is_bidi_control(c) {
            // Writing to a String can't fail.
            let _ = write!(out, "\\u{:04x}", c as u32);
        } else {
            out.push(c);
        }
    }
    out
}

/// `text` without the bidi embeddings, overrides and isolates, or `None` when
/// it has none (the usual case, which then costs no allocation).
pub(crate) fn strip_bidi_overrides(text: &str) -> Option<String> {
    if text.is_ascii() || !text.contains(is_bidi_override) {
        return None;
    }
    Some(text.chars().filter(|c| !is_bidi_override(*c)).collect())
}

/// Bidi embeddings, overrides and isolates: they reorder the text after them,
/// letters included.
const fn is_bidi_override(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Every bidi control: the overrides plus the marks LRM, RLM and ALM.
const fn is_bidi_control(c: char) -> bool {
    is_bidi_override(c) || matches!(c, '\u{200E}' | '\u{200F}' | '\u{061C}')
}

/// Marks that draw nothing: LRM, RLM, ALM, the zero-width space, the word
/// joiner and the BOM. Common in pasted text and in right-to-left titles.
const fn is_invisible_mark(c: char) -> bool {
    matches!(
        c,
        '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{200B}' | '\u{2060}' | '\u{FEFF}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_sequences_are_dropped_whole() {
        assert_eq!(sanitize("\u{1b}[31mred\u{1b}[0m"), "red");
        assert_eq!(sanitize("\u{1b}[2J\u{1b}[1;1Hx"), "x");
        // OSC 8 hyperlink and OSC 52 clipboard write, BEL- and ST-terminated.
        assert_eq!(
            sanitize("\u{1b}]8;;https://evil\u{7}link\u{1b}]8;;\u{7}"),
            "link"
        );
        assert_eq!(sanitize("a\u{1b}]52;c;Zm9v\u{1b}\\b"), "ab");
        assert_eq!(sanitize("\u{1b}cafter"), "after");
        assert_eq!(sanitize("tail\u{1b}"), "tail");
    }

    #[test]
    fn an_unterminated_escape_ends_at_the_line_break() {
        assert_eq!(sanitize("a\u{1b}]0;title\nrest\nmore"), "a\nrest\nmore");
        assert_eq!(sanitize("a\u{1b}P1;2\nrest"), "a\nrest");
        assert_eq!(sanitize("a\u{1b}[12\nrest"), "a\nrest");
        assert_eq!(sanitize("a\u{1b}\nrest"), "a\nrest");
    }

    #[test]
    fn other_controls_and_bidi_overrides_become_replacement_chars() {
        assert_eq!(
            sanitize("a\u{7}b\u{8}c\u{7f}d"),
            "a\u{FFFD}b\u{FFFD}c\u{FFFD}d"
        );
        // C1 CSI (U+009B) is a single-char escape on some terminals.
        assert_eq!(sanitize("x\u{9b}31my"), "x\u{FFFD}31my");
        assert_eq!(sanitize("ab\u{202E}cd\u{2066}"), "ab\u{FFFD}cd\u{FFFD}");
        assert_eq!(sanitize("\tx"), "    x");
        assert_eq!(sanitize_line("two\nlines\u{1b}[1m"), "two lines");
    }

    #[test]
    fn invisible_marks_are_shown_in_text_and_dropped_from_a_line() {
        for c in [
            '\u{200B}', '\u{200E}', '\u{200F}', '\u{061C}', '\u{2060}', '\u{FEFF}',
        ] {
            let text = format!("a{c}b");
            assert_eq!(sanitize(&text), "a\u{FFFD}b", "{:04X}", c as u32);
            assert_eq!(sanitize_line(&text), "ab", "{:04X}", c as u32);
        }
    }

    #[test]
    fn joiners_and_variation_selectors_survive() {
        for text in [
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
            "\u{2764}\u{FE0F}",
            "\u{0645}\u{06CC}\u{200C}\u{062E}\u{0648}\u{0627}\u{0647}\u{0645}",
            "\u{05E9}\u{05DC}\u{05D5}\u{05DD}",
        ] {
            assert_eq!(sanitize(text), text);
            assert_eq!(sanitize_line(text), text);
            assert_eq!(strip_bidi_overrides(text), None);
        }
    }

    #[test]
    fn json_escapes_what_a_terminal_would_act_on_and_stays_lossless() {
        let value = serde_json::json!({
            "t\u{9b}": "a\u{1b}[2J\u{7f}\\\u{9b}31m\u{202E}b\u{2066}\u{200F}\n\u{1F468}\u{200D}\u{1F469}é",
        });
        let escaped = escape_json(&value.to_string());
        assert!(
            !escaped
                .chars()
                .any(|c| c.is_control() || is_bidi_control(c))
        );
        assert!(escaped.contains("\\u009b") && escaped.contains("\\u202e"));
        assert!(escaped.contains("\u{1F468}\u{200D}\u{1F469}é"), "{escaped}");
        let back: serde_json::Value = serde_json::from_str(&escaped).unwrap();
        assert_eq!(back, value);
    }

    #[test]
    fn json_line_breaks_between_tokens_are_kept() {
        assert_eq!(escape_json("{\n  \"a\": 1\n}"), "{\n  \"a\": 1\n}");
    }

    #[test]
    fn only_explicit_bidi_controls_are_stripped() {
        assert_eq!(
            strip_bidi_overrides("a\u{202E}\u{2069}").as_deref(),
            Some("a")
        );
        assert_eq!(strip_bidi_overrides("\u{05D0}\u{200F}"), None);
        assert_eq!(strip_bidi_overrides("plain"), None);
    }

    #[test]
    fn an_osc_ends_at_a_c1_string_terminator() {
        assert_eq!(sanitize("a\u{1b}]0;title\u{9c}visible"), "avisible");
        assert_eq!(sanitize("a\u{1b}P1$q\u{9c}b"), "ab");
    }
}
