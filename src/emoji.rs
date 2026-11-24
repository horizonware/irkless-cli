//! Emoji width normalization for terminal rendering.
//!
//! `unicode-width` miscalculates the width of complex emoji sequences
//! (ZWJ sequences, flag sequences, etc.) because it sums individual
//! codepoint widths rather than treating the grapheme cluster as a
//! single 2-column glyph.
//!
//! This module inserts compensating spaces after wide emoji so that
//! `unicode-width`'s reported width matches what the terminal renders.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Normalize emoji widths by inserting compensating spaces.
///
/// For each grapheme cluster where `unicode-width` reports width > 2
/// and it contains multiple codepoints (i.e., it's a composed sequence),
/// the terminal renders it as 2 columns but ratatui allocates more.
/// We insert `(reported_width - 2)` spaces after it so the total matches.
pub(crate) fn normalize_emoji_widths(text: &str) -> String {
    let mut result = String::new();

    for grapheme in text.graphemes(true) {
        let reported_width = grapheme.width();
        let char_count = grapheme.chars().count();

        result.push_str(grapheme);

        // Multi-codepoint grapheme cluster with over-reported width:
        // terminal renders as 2 columns, padding makes unicode-width agree
        if char_count > 1 && reported_width > 2 {
            let extra = reported_width - 2;
            for _ in 0..extra {
                result.push(' ');
            }
        }
    }

    result
}

/// Reduce compound emoji graphemes so ratatui styling lands on terminal cells
/// consistently when the terminal and `unicode-width` disagree on glyph width.
pub(crate) fn normalize_emoji_for_display(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for grapheme in text.graphemes(true) {
        let chars: Vec<char> = grapheme.chars().collect();
        if chars.len() > 1 && is_emoji_sequence(&chars) {
            let base = chars[0];
            result.push(base);
            if base.width().unwrap_or(1) < 2 {
                result.push(' ');
            }
        } else {
            result.push_str(grapheme);
        }
    }
    result
}

fn is_emoji_sequence(chars: &[char]) -> bool {
    chars
        .iter()
        .any(|c| *c == '\u{200D}' || *c == '\u{FE0F}' || ('\u{1F3FB}'..='\u{1F3FF}').contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_simple_text_unchanged() {
        assert_eq!(normalize_emoji_widths("Hello World"), "Hello World");
    }

    #[test]
    fn test_simple_emoji_unchanged() {
        let input = "🚀 Xplor";
        assert_eq!(normalize_emoji_widths(input), input);
    }

    #[test]
    fn test_no_emoji_unchanged() {
        assert_eq!(normalize_emoji_widths("Professional"), "Professional");
    }

    #[test]
    fn normalize_emoji_passthrough_plain_text() {
        assert_eq!(normalize_emoji_for_display("Hello World"), "Hello World");
    }

    #[test]
    fn normalize_emoji_passthrough_simple_emoji() {
        assert_eq!(
            normalize_emoji_for_display("👔 Professional"),
            "👔 Professional"
        );
        assert_eq!(normalize_emoji_for_display("🏡 Household"), "🏡 Household");
    }

    #[test]
    fn normalize_emoji_strips_zwj_sequence() {
        let input = "\u{1F481}\u{200D}\u{2642}\u{FE0F} Personal";
        let expected = "\u{1F481} Personal";
        assert_eq!(normalize_emoji_for_display(input), expected);
    }

    #[test]
    fn normalize_emoji_strips_vs16() {
        let input = "\u{1F3D6}\u{FE0F} Holidays & Outings";
        let expected = "\u{1F3D6}  Holidays & Outings";
        assert_eq!(normalize_emoji_for_display(input), expected);
    }

    #[test]
    fn normalize_emoji_strips_fitzpatrick() {
        let input = "\u{1F466}\u{1F3FB} Jake Hitch";
        let expected = "\u{1F466} Jake Hitch";
        assert_eq!(normalize_emoji_for_display(input), expected);
    }

    #[test]
    fn normalize_emoji_midstring() {
        let input = "Hello \u{1F481}\u{200D}\u{2642}\u{FE0F} World";
        let expected = "Hello \u{1F481} World";
        assert_eq!(normalize_emoji_for_display(input), expected);
    }
}
