//! `NO_COLOR` support (<https://no-color.org>): when the variable is set to a
//! non-empty value the TUI draws without colour. Each frame is drawn as usual,
//! then [`strip_colours`] resets every cell's foreground and background and
//! keeps its modifiers (bold, dim, underline, reversed). A cell drawn on a
//! highlight background (selection, focus, a cursor) becomes reversed, so the
//! selection stays visible once the colour is gone.

use std::ffi::OsStr;

use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier, Style};

use super::Theme;

/// The no-color.org rule: set and non-empty. `NO_COLOR=` (empty) keeps colour.
pub(crate) fn no_color_requested(value: Option<&OsStr>) -> bool {
    value.is_some_and(|v| !v.is_empty())
}

/// [`no_color_requested`] for this process's environment.
pub(crate) fn no_color_from_env() -> bool {
    no_color_requested(std::env::var_os("NO_COLOR").as_deref())
}

/// The backgrounds a theme paints panes with. Any other background marks a
/// highlight.
pub(crate) const fn plain_backgrounds(theme: &Theme) -> [Color; 3] {
    [theme.bg_app, theme.bg_sidebar, theme.bg_surface]
}

/// Drop every colour from a drawn frame. `plain_bgs` are the pane backgrounds;
/// a cell on any other non-default background is a highlight and becomes
/// reversed.
pub(crate) fn strip_colours(buf: &mut Buffer, plain_bgs: &[Color]) {
    for cell in &mut buf.content {
        let mut modifier = cell.modifier;
        if cell.bg != Color::Reset && !plain_bgs.contains(&cell.bg) {
            modifier.insert(Modifier::REVERSED);
        }
        // `Style::reset()` clears fg, bg and the underline colour, and every
        // modifier, so the kept modifiers go back on afterwards.
        cell.set_style(Style::reset());
        cell.modifier = modifier;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;

    #[test]
    fn set_and_non_empty_means_no_colour() {
        assert!(no_color_requested(Some(OsStr::new("1"))));
        assert!(no_color_requested(Some(OsStr::new("anything"))));
        assert!(!no_color_requested(Some(OsStr::new(""))));
        assert!(!no_color_requested(None));
    }

    #[test]
    fn stripping_drops_colours_and_keeps_modifiers() {
        let theme = crate::theme::default_theme();
        let mut buf = Buffer::empty(Rect::new(0, 0, 3, 1));
        buf.set_string(
            0,
            0,
            "a",
            Style::default()
                .fg(theme.accent_primary)
                .bg(theme.bg_app)
                .add_modifier(Modifier::BOLD),
        );
        buf.set_string(1, 0, "b", Style::default().fg(Color::Rgb(1, 2, 3)));
        buf.set_string(
            2,
            0,
            "c",
            Style::default().add_modifier(Modifier::DIM | Modifier::UNDERLINED),
        );

        strip_colours(&mut buf, &plain_backgrounds(theme));

        for cell in &buf.content {
            assert_eq!(cell.fg, Color::Reset);
            assert_eq!(cell.bg, Color::Reset);
        }
        assert_eq!(buf.content[0].modifier, Modifier::BOLD);
        assert_eq!(buf.content[1].modifier, Modifier::empty());
        assert_eq!(
            buf.content[2].modifier,
            Modifier::DIM | Modifier::UNDERLINED
        );
    }

    #[test]
    fn a_highlight_background_becomes_reversed() {
        let theme = crate::theme::default_theme();
        let mut buf = Buffer::empty(Rect::new(0, 0, 2, 1));
        buf.set_string(0, 0, "s", Style::default().bg(theme.bg_selected));
        buf.set_string(1, 0, "p", Style::default().bg(theme.bg_surface));

        strip_colours(&mut buf, &plain_backgrounds(theme));

        assert!(buf.content[0].modifier.contains(Modifier::REVERSED));
        assert!(!buf.content[1].modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn with_no_plain_backgrounds_any_background_is_a_highlight() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 2, 1));
        buf.set_string(0, 0, "t", Style::default().bg(Color::Magenta));
        buf.set_string(1, 0, "u", Style::default());

        strip_colours(&mut buf, &[]);

        assert!(buf.content[0].modifier.contains(Modifier::REVERSED));
        assert!(!buf.content[1].modifier.contains(Modifier::REVERSED));
    }
}
