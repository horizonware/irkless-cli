//! Links in task notes: find the first web or mail link in free text, and
//! name the system command that opens one. Pure: nothing here spawns.

/// The schemes a notes link may open with. Anything else (`file:`, app
/// schemes) is left alone.
const SCHEMES: [&str; 3] = ["https://", "http://", "mailto:"];

/// Characters that end a link inside prose or Markdown: whitespace, and the
/// brackets and quotes that wrap it.
fn ends_link(c: char) -> bool {
    c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`' | '(' | ')' | '[' | ']')
}

/// The first `http(s)://` or `mailto:` link in `text`, without the sentence
/// punctuation after it. A Markdown `[label](url)` yields its url.
pub(crate) fn first_link(text: &str) -> Option<&str> {
    let lower = text.to_ascii_lowercase();
    let start = SCHEMES
        .iter()
        .filter_map(|scheme| {
            lower.match_indices(scheme).map(|(i, _)| i).find(|&i| {
                // A scheme glued to a word before it (`xhttps://`) isn't a link.
                text[..i]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !c.is_alphanumeric())
            })
        })
        .min()?;
    let rest = &text[start..];
    let end = rest.find(ends_link).unwrap_or(rest.len());
    let link = rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
    let scheme_len = SCHEMES
        .iter()
        .find(|s| link.to_ascii_lowercase().starts_with(*s))
        .map_or(0, |s| s.len());
    (link.len() > scheme_len).then_some(link)
}

/// The program and arguments that open `url` with the system handler. The
/// url is one argument, never shell text: Windows uses `rundll32` rather
/// than `cmd /c start`, which would parse `&` and `^` inside the url.
pub(crate) fn opener_command(url: &str) -> (&'static str, Vec<String>) {
    if cfg!(target_os = "macos") {
        ("open", vec![url.to_string()])
    } else if cfg!(windows) {
        (
            "rundll32",
            vec!["url.dll,FileProtocolHandler".to_string(), url.to_string()],
        )
    } else {
        ("xdg-open", vec![url.to_string()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_bare_link_in_prose() {
        assert_eq!(
            first_link("See https://example.com/a?b=1 for details."),
            Some("https://example.com/a?b=1")
        );
    }

    #[test]
    fn markdown_links_yield_their_url() {
        assert_eq!(
            first_link("Read [the spec](https://example.com/spec), then reply."),
            Some("https://example.com/spec")
        );
    }

    #[test]
    fn the_earliest_link_wins_whatever_its_scheme() {
        assert_eq!(
            first_link("mail mailto:a@b.co or visit http://x.io"),
            Some("mailto:a@b.co")
        );
    }

    #[test]
    fn trailing_punctuation_and_wrappers_are_dropped() {
        assert_eq!(first_link("(http://x.io/p)."), Some("http://x.io/p"));
        assert_eq!(first_link("<https://x.io>"), Some("https://x.io"));
        assert_eq!(first_link("go to https://x.io!"), Some("https://x.io"));
    }

    #[test]
    fn no_link_or_a_bare_scheme_is_none() {
        assert_eq!(first_link("no links here"), None);
        assert_eq!(first_link("just https:// and nothing"), None);
        assert_eq!(first_link("file:///etc/passwd"), None);
        assert_eq!(first_link("xhttps://glued.example"), None);
    }

    #[test]
    fn schemes_match_in_any_case() {
        assert_eq!(first_link("HTTPS://X.IO/A"), Some("HTTPS://X.IO/A"));
    }

    #[test]
    fn the_url_is_a_single_argument() {
        let url = "https://x.io/?a=1&b=^2";
        let (_, args) = opener_command(url);
        assert_eq!(args.last().map(String::as_str), Some(url));
    }
}
