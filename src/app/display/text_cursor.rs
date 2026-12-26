//! UTF-8 aware cursor helpers for in-app text fields.
//!
//! Cursors are **byte offsets** into the field's `String` (what `insert_str`/
//! `remove`/`replace_range` take). Stepping by one byte can land inside a
//! multi-byte char and panic on the next edit, so these helpers always move
//! to a char boundary. Rendering walks chars, so convert with
//! [`byte_cursor_to_char_index`] only at that boundary.

/// Step `pos` back to the previous char boundary (0 at the start).
pub(in crate::app) const fn prev_char_boundary(s: &str, pos: usize) -> usize {
    if pos == 0 {
        return 0;
    }
    let mut p = pos.saturating_sub(1);
    while p > 0 && !s.is_char_boundary(p) {
        p -= 1;
    }
    p
}

/// Step `pos` forward to the next char boundary (`s.len()` at the end).
pub(in crate::app) const fn next_char_boundary(s: &str, pos: usize) -> usize {
    let len = s.len();
    if pos >= len {
        return len;
    }
    let mut p = pos + 1;
    while p < len && !s.is_char_boundary(p) {
        p += 1;
    }
    p
}

/// Delete the char before byte `pos`; returns the new cursor. No-op at 0.
pub(in crate::app) fn delete_char_before(s: &mut String, pos: usize) -> usize {
    if pos == 0 {
        return 0;
    }
    let prev = prev_char_boundary(s, pos);
    s.replace_range(prev..pos, "");
    prev
}

/// Insert `text` at byte `pos` (must be a char boundary); returns the cursor
/// after it.
pub(in crate::app) fn insert_str_at(s: &mut String, pos: usize, text: &str) -> usize {
    s.insert_str(pos, text);
    pos + text.len()
}

/// Clamp `pos` into `s` and back to a char boundary: a cursor carried over
/// from another line, or one an older edit left mid-char, made safe to use.
pub(in crate::app) const fn floor_char_boundary(s: &str, pos: usize) -> usize {
    let mut p = if pos > s.len() { s.len() } else { pos };
    while p > 0 && !s.is_char_boundary(p) {
        p -= 1;
    }
    p
}

/// Byte offset to char index (clamps to the char count at or past the end).
pub(in crate::app) fn byte_cursor_to_char_index(s: &str, byte_pos: usize) -> usize {
    if byte_pos >= s.len() {
        return s.chars().count();
    }
    s[..byte_pos].chars().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── prev_char_boundary ───────────────────────────────────────────────

    #[test]
    fn prev_char_boundary_at_zero_stays_at_zero() {
        assert_eq!(prev_char_boundary("hello", 0), 0);
    }

    #[test]
    fn prev_char_boundary_ascii_steps_one_byte() {
        assert_eq!(prev_char_boundary("hello", 5), 4);
        assert_eq!(prev_char_boundary("hello", 1), 0);
    }

    #[test]
    fn prev_char_boundary_skips_emoji_continuation_bytes() {
        // "💰" is 4 bytes (U+1F4B0 → F0 9F 92 B0)
        let s = "a💰";
        assert_eq!(s.len(), 5);
        assert_eq!(prev_char_boundary(s, 5), 1);
        assert_eq!(prev_char_boundary(s, 1), 0);
    }

    #[test]
    fn prev_char_boundary_handles_consecutive_multibyte_chars() {
        let s = "💰💰";
        assert_eq!(s.len(), 8);
        assert_eq!(prev_char_boundary(s, 8), 4);
        assert_eq!(prev_char_boundary(s, 4), 0);
    }

    // ── next_char_boundary ───────────────────────────────────────────────

    #[test]
    fn next_char_boundary_at_end_returns_len() {
        let s = "hello";
        assert_eq!(next_char_boundary(s, 5), 5);
    }

    #[test]
    fn next_char_boundary_ascii_steps_one_byte() {
        assert_eq!(next_char_boundary("hello", 0), 1);
    }

    #[test]
    fn next_char_boundary_jumps_over_emoji() {
        let s = "a💰b";
        assert_eq!(next_char_boundary(s, 1), 5);
    }

    // ── delete_char_before ───────────────────────────────────────────────

    #[test]
    fn delete_char_before_at_zero_is_noop() {
        let mut s = "hello".to_string();
        assert_eq!(delete_char_before(&mut s, 0), 0);
        assert_eq!(s, "hello");
    }

    #[test]
    fn delete_char_before_removes_ascii() {
        let mut s = "hello".to_string();
        let new = delete_char_before(&mut s, 5);
        assert_eq!(s, "hell");
        assert_eq!(new, 4);
    }

    #[test]
    fn delete_char_before_removes_full_emoji_no_panic() {
        // Reproducer for the original panic — "byte index 28 is not a char
        // boundary; it is inside '💰'" — backspacing after a 4-byte emoji.
        let prefix = "Pay Liz our half of balanc";
        let mut s = format!("{prefix}💰");
        let cursor = s.len();
        assert_eq!(cursor, 30);
        let new = delete_char_before(&mut s, cursor);
        assert_eq!(s, prefix);
        assert_eq!(new, prefix.len());
    }

    #[test]
    fn delete_char_before_in_middle_of_string() {
        let mut s = "a💰b".to_string();
        let new = delete_char_before(&mut s, 5);
        assert_eq!(s, "ab");
        assert_eq!(new, 1);
    }

    // ── insert_str_at ────────────────────────────────────────────────────

    #[test]
    fn insert_str_at_appends_at_end() {
        let mut s = "abc".to_string();
        let new = insert_str_at(&mut s, 3, "💰");
        assert_eq!(s, "abc💰");
        assert_eq!(new, 7);
    }

    #[test]
    fn insert_str_at_inserts_in_middle_at_cursor() {
        let mut s = "abcd".to_string();
        let new = insert_str_at(&mut s, 2, "💰");
        assert_eq!(s, "ab💰cd");
        assert_eq!(new, 6);
    }

    #[test]
    fn insert_then_delete_round_trip() {
        let mut s = "hello".to_string();
        let cur = insert_str_at(&mut s, 5, "💰");
        assert_eq!(s, "hello💰");
        let cur = delete_char_before(&mut s, cur);
        assert_eq!(s, "hello");
        assert_eq!(cur, 5);
    }

    // ── byte_cursor_to_char_index ────────────────────────────────────────

    #[test]
    fn byte_cursor_to_char_index_ascii_is_identity() {
        assert_eq!(byte_cursor_to_char_index("hello", 0), 0);
        assert_eq!(byte_cursor_to_char_index("hello", 3), 3);
        assert_eq!(byte_cursor_to_char_index("hello", 5), 5);
    }

    #[test]
    fn byte_cursor_to_char_index_collapses_emoji_bytes_to_one_char() {
        // "Pay💰Liz" — emoji is 4 bytes, 1 char.
        // Byte 7 is right after the emoji → char index 4.
        let s = "Pay💰Liz";
        assert_eq!(byte_cursor_to_char_index(s, 0), 0);
        assert_eq!(byte_cursor_to_char_index(s, 3), 3); // before emoji
        assert_eq!(byte_cursor_to_char_index(s, 7), 4); // after emoji
        assert_eq!(byte_cursor_to_char_index(s, 8), 5);
    }

    #[test]
    fn byte_cursor_to_char_index_clamps_to_end_when_past_len() {
        let s = "Pay💰";
        assert_eq!(byte_cursor_to_char_index(s, 999), 4);
    }

    #[test]
    fn byte_cursor_to_char_index_handles_empty_string() {
        assert_eq!(byte_cursor_to_char_index("", 0), 0);
        assert_eq!(byte_cursor_to_char_index("", 5), 0);
    }
}
