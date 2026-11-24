//! Cursor arithmetic shared by the list pickers (inline tags, move-task,
//! the task-form and quick-add location pickers, the attachment browser).

/// The row below `sel` in a list of `len` rows, stopping at the last one;
/// an empty list leaves `sel` alone.
pub(crate) fn next_row(sel: usize, len: usize) -> usize {
    if len == 0 {
        sel
    } else {
        (sel + 1).min(len - 1)
    }
}

/// First row to draw so that `sel` stays inside a window of `visible` rows,
/// scrolling only once the cursor passes the bottom edge.
pub(crate) const fn scroll_offset(sel: usize, visible: usize) -> usize {
    if sel >= visible { sel - visible + 1 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_row_stops_at_the_last_row_and_ignores_empty_lists() {
        assert_eq!(next_row(0, 3), 1);
        assert_eq!(next_row(2, 3), 2);
        assert_eq!(next_row(4, 0), 4);
    }

    #[test]
    fn scroll_offset_keeps_the_cursor_on_the_last_visible_row() {
        assert_eq!(scroll_offset(3, 5), 0);
        assert_eq!(scroll_offset(5, 5), 1);
        assert_eq!(scroll_offset(9, 5), 5);
    }
}
