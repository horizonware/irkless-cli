//! Minimal markdown styling for notes displayed in the info pane.

use crate::app::App;
use crate::theme::Theme;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

impl App {
    pub(crate) fn parse_markdown_line<'a>(line: &'a str, theme: &'static Theme) -> Line<'a> {
        let mut spans = Vec::new();
        let mut current_pos = 0;
        let chars: Vec<char> = line.chars().collect();

        while current_pos < chars.len() {
            let mut handled = false;

            if current_pos < chars.len() - 1
                && chars[current_pos] == '*'
                && chars[current_pos + 1] == '*'
            {
                if let Some(end_pos) = Self::find_markdown_end(&chars, current_pos + 2, "**") {
                    let bold_text: String = chars[current_pos + 2..end_pos].iter().collect();
                    spans.push(Span::styled(
                        bold_text,
                        Style::default()
                            .fg(theme.warning)
                            .add_modifier(Modifier::BOLD),
                    ));
                    current_pos = end_pos + 2;
                    handled = true;
                }
            } else if chars[current_pos] == '*' {
                if let Some(end_pos) = Self::find_markdown_end(&chars, current_pos + 1, "*") {
                    let italic_text: String = chars[current_pos + 1..end_pos].iter().collect();
                    spans.push(Span::styled(
                        italic_text,
                        Style::default()
                            .fg(theme.info)
                            .add_modifier(Modifier::ITALIC),
                    ));
                    current_pos = end_pos + 1;
                    handled = true;
                }
            } else if chars[current_pos] == '`'
                && let Some(end_pos) = Self::find_markdown_end(&chars, current_pos + 1, "`")
            {
                let code_text: String = chars[current_pos + 1..end_pos].iter().collect();
                spans.push(Span::styled(
                    format!("`{code_text}`"),
                    Style::default().fg(theme.error),
                ));
                current_pos = end_pos + 1;
                handled = true;
            }

            if !handled {
                let mut regular_text = String::new();
                while current_pos < chars.len()
                    && chars[current_pos] != '*'
                    && chars[current_pos] != '`'
                {
                    regular_text.push(chars[current_pos]);
                    current_pos += 1;
                }

                if regular_text.is_empty() && current_pos < chars.len() {
                    regular_text.push(chars[current_pos]);
                    current_pos += 1;
                }

                if !regular_text.is_empty() {
                    spans.push(Span::styled(
                        format!("  {regular_text}"),
                        Style::default().fg(theme.text_primary),
                    ));
                }
            }
        }

        if spans.is_empty() {
            Line::from(format!("  {line}"))
        } else {
            Line::from(spans)
        }
    }

    pub(crate) fn find_markdown_end(chars: &[char], start: usize, pattern: &str) -> Option<usize> {
        let pattern_chars: Vec<char> = pattern.chars().collect();
        let pattern_len = pattern_chars.len();

        if start + pattern_len > chars.len() {
            return None;
        }

        for i in start..=(chars.len() - pattern_len) {
            let slice: Vec<char> = chars[i..i + pattern_len].to_vec();
            if slice == pattern_chars {
                return Some(i);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::default_theme;

    #[test]
    fn test_find_markdown_end_double_star() {
        let chars: Vec<char> = "hello** world".chars().collect();
        assert_eq!(App::find_markdown_end(&chars, 0, "**"), Some(5));
    }

    #[test]
    fn test_find_markdown_end_backtick() {
        let chars: Vec<char> = "code` rest".chars().collect();
        assert_eq!(App::find_markdown_end(&chars, 0, "`"), Some(4));
    }

    #[test]
    fn test_find_markdown_end_not_found() {
        let chars: Vec<char> = "no closing star".chars().collect();
        assert_eq!(App::find_markdown_end(&chars, 0, "**"), None);
    }

    #[test]
    fn test_find_markdown_end_at_boundary() {
        let chars: Vec<char> = "**".chars().collect();
        assert_eq!(App::find_markdown_end(&chars, 0, "**"), Some(0));
    }

    #[test]
    fn test_find_markdown_end_short_input() {
        let chars: Vec<char> = "*".chars().collect();
        assert_eq!(App::find_markdown_end(&chars, 0, "**"), None);
    }

    #[test]
    fn test_parse_plain_text() {
        let theme = default_theme();
        let line = App::parse_markdown_line("Hello world", theme);
        assert!(!line.spans.is_empty());
    }

    #[test]
    fn test_parse_bold_text() {
        let theme = default_theme();
        let line = App::parse_markdown_line("**bold**", theme);
        assert!(!line.spans.is_empty());
        let bold_span = &line.spans[0];
        assert_eq!(bold_span.content.as_ref(), "bold");
    }

    #[test]
    fn test_parse_code_text() {
        let theme = default_theme();
        let line = App::parse_markdown_line("`code`", theme);
        assert!(!line.spans.is_empty());
        let code_span = &line.spans[0];
        assert_eq!(code_span.content.as_ref(), "`code`");
    }

    #[test]
    fn test_parse_mixed_markdown() {
        let theme = default_theme();
        let line = App::parse_markdown_line("before **bold** after", theme);
        assert!(line.spans.len() >= 3);
    }

    #[test]
    fn test_parse_empty_line() {
        let theme = default_theme();
        let line = App::parse_markdown_line("", theme);
        assert_eq!(line.to_string(), "  ");
    }

    #[test]
    fn test_parse_unmatched_delimiter() {
        let theme = default_theme();
        let line = App::parse_markdown_line("hello * world", theme);
        assert!(!line.spans.is_empty());
    }
}
