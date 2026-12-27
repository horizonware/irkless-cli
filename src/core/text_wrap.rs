//! Cutting text to a display width. Every cut falls between graphemes and
//! takes at least one, so a loop that cuts until nothing is left always ends,
//! even when the width is smaller than a single character.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Byte length of the longest start of `text` that fits `width` columns, and
/// of at least one grapheme (0 only for an empty text).
pub(crate) fn fit_prefix(text: &str, width: usize) -> usize {
    // Printable ASCII, one byte past the cut included so nothing combines
    // with the last character: one column per byte.
    let head = &text.as_bytes()[..text.len().min(width.saturating_add(1))];
    if width > 0 && head.iter().all(|b| (0x20..0x7f).contains(b)) {
        return text.len().min(width);
    }
    let mut end = 0;
    let mut used = 0;
    for grapheme in text.graphemes(true) {
        used += grapheme.width();
        if used > width && end > 0 {
            break;
        }
        end += grapheme.len();
    }
    end
}

/// The first line of `text` at `width` columns and what is left: broken at
/// the last space that fits, else between characters.
pub(crate) fn split_line(text: &str, width: usize) -> (&str, &str) {
    let cut = fit_prefix(text, width);
    if cut == text.len() {
        return (text, "");
    }
    match text[..cut].rfind(' ') {
        Some(space) => (&text[..space], text[space + 1..].trim_start()),
        None => text.split_at(cut),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three-byte and four-byte characters, wide ones, a combining accent and
    /// a joined emoji.
    const SAMPLES: [&str; 6] = [
        "Ryan\u{2019}s",
        "\u{1F600}\u{1F600} \u{1F600}",
        "\u{8CB7}\u{3044}\u{7269} \u{30EA}\u{30B9}\u{30C8}",
        "e\u{301}e\u{301}e\u{301}",
        "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467} family",
        " \u{301}\u{200D}x",
    ];

    #[test]
    fn a_cut_always_takes_a_whole_grapheme() {
        for text in SAMPLES {
            for width in 0..=4 {
                let cut = fit_prefix(text, width);
                let first = text.graphemes(true).next().unwrap();
                assert!(cut >= first.len(), "{text:?} at {width}");
                assert!(
                    text.grapheme_indices(true).any(|(i, _)| i == cut) || cut == text.len(),
                    "{text:?} at {width} cut at {cut}"
                );
                assert!(cut == first.len() || text[..cut].width() <= width);
            }
        }
        assert_eq!(fit_prefix("", 0), 0);
        assert_eq!(fit_prefix("abc", 2), 2);
        assert_eq!(fit_prefix("abe\u{301}", 3), 5);
    }

    #[test]
    fn splitting_narrow_lines_always_ends_and_keeps_every_letter() {
        for text in SAMPLES {
            for width in 0..=4 {
                let (mut rest, mut kept, mut rows) = (text, String::new(), 0);
                while !rest.is_empty() {
                    let (line, left) = split_line(rest, width);
                    assert!(left.len() < rest.len(), "{text:?} at {width} is stuck");
                    kept.push_str(line);
                    rest = left;
                    rows += 1;
                }
                assert!(rows <= text.len());
                assert_eq!(kept.replace(' ', ""), text.replace(' ', ""));
            }
        }
    }

    #[test]
    fn lines_break_at_the_last_space_that_fits() {
        assert_eq!(split_line("the quick fox", 10), ("the quick", "fox"));
        assert_eq!(split_line("unbroken", 3), ("unb", "roken"));
        assert_eq!(split_line("fits", 4), ("fits", ""));
    }
}
