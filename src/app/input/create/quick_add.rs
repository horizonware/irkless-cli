//! Quick-add modal key handler (`InputMode::QuickAdd`). Multi-line capture
//! into the active location, with an inline location-picker overlay.

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::display::text_cursor::{
    delete_char_before, floor_char_boundary, next_char_boundary, prev_char_boundary,
};
use crate::app::{App, InputMode, PendingMutation, QuickAddField};

impl App {
    pub(in crate::app::input) fn handle_quick_add_key(&mut self, key: KeyEvent) {
        if self.modals.quick_add.is_none() {
            return;
        }
        if self.quick_add_location_picker_key(key) || self.quick_add_location_field_key(key) {
            return;
        }
        self.quick_add_text_key(key);
    }

    /// While the location picker is open it swallows every key.
    ///
    /// Returns `true` when the key was consumed.
    fn quick_add_location_picker_key(&mut self, key: KeyEvent) -> bool {
        let Some(qa) = &mut self.modals.quick_add else {
            return false;
        };
        if !qa.show_location_picker {
            return false;
        }
        match key.code {
            KeyCode::Esc => {
                qa.show_location_picker = false;
                qa.location_search.clear();
            }
            KeyCode::Enter => {
                if let Some(&idx) = qa.location_filtered.get(qa.location_selected) {
                    let target = &self.move_modal.items[idx];
                    qa.location = Some(Self::move_target_to_sidebar_item(target));
                    qa.show_location_picker = false;
                    qa.location_search.clear();
                    qa.active_field = QuickAddField::Text;
                }
            }
            KeyCode::Down => {
                if !qa.location_filtered.is_empty() {
                    qa.location_selected =
                        (qa.location_selected + 1).min(qa.location_filtered.len() - 1);
                }
            }
            KeyCode::Up => {
                qa.location_selected = qa.location_selected.saturating_sub(1);
            }
            KeyCode::Char(c) => {
                qa.location_search.push(c);
                self.update_quick_add_location_filter();
                return true;
            }
            KeyCode::Backspace => {
                qa.location_search.pop();
                self.update_quick_add_location_filter();
                return true;
            }
            KeyCode::Tab => {
                qa.show_location_picker = false;
                qa.location_search.clear();
                qa.active_field = QuickAddField::Text;
            }
            _ => {}
        }
        true
    }

    /// The location field: Tab to the text area, Enter to open the picker.
    ///
    /// Returns `true` when the key was consumed.
    fn quick_add_location_field_key(&mut self, key: KeyEvent) -> bool {
        let Some(qa) = &mut self.modals.quick_add else {
            return false;
        };
        if qa.active_field != QuickAddField::Location {
            return false;
        }
        match key.code {
            KeyCode::Tab | KeyCode::BackTab => {
                qa.active_field = QuickAddField::Text;
            }
            KeyCode::Enter => {
                qa.show_location_picker = true;
                qa.location_search.clear();
                qa.location_filtered = (0..self.move_modal.items.len()).collect();
                qa.location_selected = 0;
            }
            KeyCode::Esc => {
                self.modals.quick_add = None;
                self.input_mode = InputMode::Normal;
            }
            _ => {}
        }
        true
    }

    /// The multi-line text area: editing keys plus submit/cancel.
    fn quick_add_text_key(&mut self, key: KeyEvent) {
        let Some(qa) = &mut self.modals.quick_add else {
            return;
        };
        match key.code {
            KeyCode::Esc => {
                self.modals.quick_add = None;
                self.input_mode = InputMode::Normal;
            }
            KeyCode::Tab => {
                // At column 0 Tab indents (= subtask); elsewhere it
                // keeps its field-switch meaning.
                if qa.cursor_col == 0 {
                    let idx = qa.cursor_line;
                    qa.cursor_col = indent_line(&mut qa.lines[idx], 0);
                } else {
                    qa.active_field = QuickAddField::Location;
                }
            }
            KeyCode::BackTab => {
                // Shift-Tab outdents while the cursor sits in (or
                // before) the line's leading whitespace.
                let (idx, col) = (qa.cursor_line, qa.cursor_col);
                let lead = leading_ws(&qa.lines[idx]);
                if lead > 0 && col <= lead {
                    qa.cursor_col = outdent_line(&mut qa.lines[idx], col);
                } else {
                    qa.active_field = QuickAddField::Location;
                }
            }
            KeyCode::Enter => {
                // "blank line = submit" (the modal's hint): Enter on an
                // empty line past the first submits. Drop *that* line — it
                // isn't always the last one (Up onto a blank line between
                // two tasks), and popping the last lost a task.
                if qa.lines[qa.cursor_line].is_empty() && qa.cursor_line > 0 {
                    qa.lines.remove(qa.cursor_line);
                    // Submit
                    if let Some(state) = self.modals.quick_add.take() {
                        self.enqueue_mutation(PendingMutation::QuickAdd(state));
                    }
                    self.input_mode = InputMode::Normal;
                } else {
                    // Insert a new line after current
                    let current_line = &qa.lines[qa.cursor_line];
                    let col = floor_char_boundary(current_line, qa.cursor_col);
                    let remainder = current_line[col..].to_string();
                    qa.lines[qa.cursor_line] = current_line[..col].to_string();
                    qa.cursor_line += 1;
                    qa.lines.insert(qa.cursor_line, remainder);
                    qa.cursor_col = 0;
                }
            }
            KeyCode::Backspace => {
                if qa.cursor_col > 0 {
                    let line = &mut qa.lines[qa.cursor_line];
                    let col = floor_char_boundary(line, qa.cursor_col);
                    qa.cursor_col = delete_char_before(line, col);
                } else if qa.cursor_line > 0 {
                    // Merge with previous line
                    let current = qa.lines.remove(qa.cursor_line);
                    qa.cursor_line -= 1;
                    qa.cursor_col = qa.lines[qa.cursor_line].len();
                    qa.lines[qa.cursor_line].push_str(&current);
                }
            }
            KeyCode::Left => {
                if qa.cursor_col > 0 {
                    qa.cursor_col = prev_char_boundary(&qa.lines[qa.cursor_line], qa.cursor_col);
                } else if qa.cursor_line > 0 {
                    qa.cursor_line -= 1;
                    qa.cursor_col = qa.lines[qa.cursor_line].len();
                }
            }
            KeyCode::Right => {
                if qa.cursor_col < qa.lines[qa.cursor_line].len() {
                    qa.cursor_col = next_char_boundary(&qa.lines[qa.cursor_line], qa.cursor_col);
                } else if qa.cursor_line < qa.lines.len() - 1 {
                    qa.cursor_line += 1;
                    qa.cursor_col = 0;
                }
            }
            KeyCode::Up => {
                if qa.cursor_line > 0 {
                    qa.cursor_line -= 1;
                    qa.cursor_col = floor_char_boundary(&qa.lines[qa.cursor_line], qa.cursor_col);
                }
            }
            KeyCode::Down => {
                if qa.cursor_line < qa.lines.len() - 1 {
                    qa.cursor_line += 1;
                    qa.cursor_col = floor_char_boundary(&qa.lines[qa.cursor_line], qa.cursor_col);
                }
            }
            KeyCode::Home => {
                qa.cursor_col = 0;
            }
            KeyCode::End => {
                qa.cursor_col = qa.lines[qa.cursor_line].len();
            }
            KeyCode::Char(c) => {
                let line = &mut qa.lines[qa.cursor_line];
                let col = floor_char_boundary(line, qa.cursor_col);
                line.insert(col, c);
                qa.cursor_col = col + c.len_utf8();
            }
            _ => {}
        }
    }

    /// Insert pasted text at the text-area cursor (`app::input::paste`).
    ///
    /// Newlines split lines exactly as `Enter` does mid-line, but never
    /// submit. Blank (or whitespace-only) pasted lines are dropped:
    /// `parse_lines` skips them anyway, and a blank line left in the buffer
    /// is one Enter from submitting the list. Leading tabs become one indent level each, the same `INDENT` the
    /// `Tab` key writes at column 0; any other tab becomes a space (`Tab`
    /// past column 0 would switch fields, which a paste never does).
    pub(in crate::app::input) fn quick_add_insert_text(&mut self, text: &str) {
        let Some(qa) = self.modals.quick_add.as_mut() else {
            return;
        };
        let line = &mut qa.lines[qa.cursor_line];
        let col = floor_char_boundary(line, qa.cursor_col);
        let tail = line.split_off(col);
        // Tabs at the start of the first segment indent only when nothing but
        // whitespace precedes the cursor, as `Tab` indents only at column 0.
        let at_line_start = line.bytes().all(|b| b == b' ' || b == b'\t');
        // The first segment joins the text before the cursor (it never makes
        // a line of its own, so it stays even when blank — unless that would
        // leave a blank line at the cursor); later blank segments are dropped.
        let mut segments: Vec<&str> = text
            .split('\n')
            .enumerate()
            .filter(|(i, segment)| *i == 0 || !segment.trim().is_empty())
            .map(|(_, segment)| segment)
            .collect();
        if segments.len() > 1 && at_line_start && segments[0].trim().is_empty() {
            segments.remove(0);
        }
        let mut segments = segments.into_iter();
        if let Some(first) = segments.next() {
            line.push_str(&expand_tabs(first, at_line_start));
        }
        for segment in segments {
            qa.cursor_line += 1;
            qa.lines.insert(qa.cursor_line, expand_tabs(segment, true));
        }
        let current = &mut qa.lines[qa.cursor_line];
        qa.cursor_col = current.len();
        current.push_str(&tail);
    }
}

/// Map a pasted line's tabs onto what the keyed path writes: each leading
/// tab (when `indentable`) one `INDENT`, any other tab a space.
fn expand_tabs(segment: &str, indentable: bool) -> String {
    let mut out = String::with_capacity(segment.len());
    let mut leading = indentable;
    for c in segment.chars() {
        match c {
            '\t' if leading => out.push_str(INDENT),
            '\t' | ' ' => out.push(' '),
            _ => {
                leading = false;
                out.push(c);
            }
        }
    }
    out
}

/// One indent level in the quick-add text field. `core::quick_add::parse_lines`
/// treats *any* leading whitespace as "subtask", so the width here is purely a
/// typing convenience.
const INDENT: &str = "  ";

/// Number of leading space/tab bytes on `line`.
fn leading_ws(line: &str) -> usize {
    line.bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count()
}

/// Insert one indent level at the start of `line`; returns the new cursor column.
fn indent_line(line: &mut String, cursor_col: usize) -> usize {
    line.insert_str(0, INDENT);
    cursor_col + INDENT.len()
}

/// Remove one indent level from the start of `line` — a single tab, or up to
/// `INDENT.len()` spaces. Returns the new cursor column (unchanged if the line
/// carries no leading whitespace).
fn outdent_line(line: &mut String, cursor_col: usize) -> usize {
    let removed = if line.starts_with('\t') {
        1
    } else {
        line.bytes()
            .take(INDENT.len())
            .take_while(|b| *b == b' ')
            .count()
    };
    line.drain(..removed);
    cursor_col.saturating_sub(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indent_inserts_two_spaces_and_moves_cursor() {
        let mut line = String::from("buy milk");
        assert_eq!(indent_line(&mut line, 0), 2);
        assert_eq!(line, "  buy milk");
    }

    #[test]
    fn indent_stacks_but_parser_still_sees_one_level() {
        let mut line = String::from("buy milk");
        indent_line(&mut line, 0);
        indent_line(&mut line, 0);
        assert_eq!(line, "    buy milk");
        assert_eq!(leading_ws(&line), 4);
    }

    #[test]
    fn outdent_removes_two_spaces() {
        let mut line = String::from("    buy milk");
        assert_eq!(outdent_line(&mut line, 4), 2);
        assert_eq!(line, "  buy milk");
    }

    #[test]
    fn outdent_removes_a_single_leading_space() {
        let mut line = String::from(" buy milk");
        assert_eq!(outdent_line(&mut line, 1), 0);
        assert_eq!(line, "buy milk");
    }

    #[test]
    fn outdent_removes_one_tab() {
        let mut line = String::from("\t\tbuy milk");
        assert_eq!(outdent_line(&mut line, 2), 1);
        assert_eq!(line, "\tbuy milk");
    }

    #[test]
    fn outdent_on_unindented_line_is_a_noop() {
        let mut line = String::from("buy milk");
        assert_eq!(outdent_line(&mut line, 0), 0);
        assert_eq!(line, "buy milk");
    }

    #[test]
    fn leading_ws_counts_mixed_whitespace_only() {
        assert_eq!(leading_ws("  \tbuy milk"), 3);
        assert_eq!(leading_ws("buy  milk"), 0);
        assert_eq!(leading_ws(""), 0);
    }
}
