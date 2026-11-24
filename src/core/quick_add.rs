//! Pure quick-add line parsing: leading whitespace means "subtask".
//!
//! The `^n` quick-add dialog captures multiple lines, one task per line. A
//! line that starts with one or more spaces/tabs becomes a subtask of the
//! most recent non-indented line's task.
//!
//! Rules (nesting depth is capped at 1 crate-wide — see `core::subtasks`):
//! - Any amount of leading whitespace means the same thing: child of the
//!   last root line. There is no sub-subtask level.
//! - An indented line with no preceding root (e.g. an indented first line)
//!   falls back to being a root itself.
//! - Blank / whitespace-only lines are dropped and do **not** reset the
//!   current root.
//!
//! Parsing happens before trimming — the caller's `trim()` would destroy the
//! indent information this depends on.

/// One quick-add line, classified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedLine {
    /// Trimmed task title (never empty).
    pub title: String,
    /// Index into the parsed list of the root this line nests under;
    /// `None` for a root line.
    pub parent: Option<usize>,
}

/// Classify raw quick-add lines into roots and their subtasks.
pub(crate) fn parse_lines<S: AsRef<str>>(lines: &[S]) -> Vec<ParsedLine> {
    let mut parsed: Vec<ParsedLine> = Vec::new();
    let mut current_root: Option<usize> = None;

    for raw in lines {
        let raw = raw.as_ref();
        let title = raw.trim();
        if title.is_empty() {
            continue;
        }
        let indented = raw.starts_with([' ', '\t']);
        // An indented line with no root yet degrades to a root itself.
        let parent = if indented { current_root } else { None };
        if parent.is_none() {
            current_root = Some(parsed.len());
        }
        parsed.push(ParsedLine {
            title: title.to_string(),
            parent,
        });
    }

    parsed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(parsed: &[ParsedLine]) -> Vec<&str> {
        parsed.iter().map(|p| p.title.as_str()).collect()
    }

    fn parents(parsed: &[ParsedLine]) -> Vec<Option<usize>> {
        parsed.iter().map(|p| p.parent).collect()
    }

    #[test]
    fn plain_lines_are_all_roots() {
        let parsed = parse_lines(&["one", "two", "three"]);
        assert_eq!(titles(&parsed), vec!["one", "two", "three"]);
        assert_eq!(parents(&parsed), vec![None, None, None]);
    }

    #[test]
    fn indented_line_nests_under_previous_root() {
        let parsed = parse_lines(&["parent", "  child", "\tother child", "next"]);
        assert_eq!(
            titles(&parsed),
            vec!["parent", "child", "other child", "next"]
        );
        assert_eq!(parents(&parsed), vec![None, Some(0), Some(0), None]);
    }

    #[test]
    fn deeper_indent_still_nests_one_level() {
        // Depth caps at 1: extra indent never makes a sub-subtask.
        let parsed = parse_lines(&["parent", "  child", "      grandchild?"]);
        assert_eq!(parents(&parsed), vec![None, Some(0), Some(0)]);
    }

    #[test]
    fn indented_first_line_falls_back_to_root() {
        let parsed = parse_lines(&["  orphan", "  sibling", "root"]);
        assert_eq!(titles(&parsed), vec!["orphan", "sibling", "root"]);
        // The orphan becomes the root; the next indented line nests under it.
        assert_eq!(parents(&parsed), vec![None, Some(0), None]);
    }

    #[test]
    fn blank_lines_are_dropped_without_resetting_the_root() {
        let parsed = parse_lines(&["parent", "", "   ", "  child"]);
        assert_eq!(titles(&parsed), vec!["parent", "child"]);
        assert_eq!(parents(&parsed), vec![None, Some(0)]);
    }

    #[test]
    fn titles_are_trimmed_both_ends() {
        let parsed = parse_lines(&["  spaced out  "]);
        assert_eq!(titles(&parsed), vec!["spaced out"]);
    }

    #[test]
    fn later_root_recaptures_following_subtasks() {
        let parsed = parse_lines(&["a", "  a1", "b", "  b1", "  b2"]);
        assert_eq!(
            parents(&parsed),
            vec![None, Some(0), None, Some(2), Some(2)]
        );
    }

    #[test]
    fn empty_input_yields_nothing() {
        assert!(parse_lines::<String>(&[]).is_empty());
        assert!(parse_lines(&["", "  ", "\t"]).is_empty());
    }
}
