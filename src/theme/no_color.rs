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

/// Draw one frame of the app without colour. Colour is stripped afterwards,
/// so which theme draws it makes no visible difference; the default theme
/// does, because its highlight backgrounds are distinct from its pane
/// backgrounds (some themes reuse a pane colour for the selection, which
/// would leave nothing to turn into reversed). The user's theme is put back
/// straight after.
pub(crate) fn draw_without_colour(app: &mut crate::app::App, f: &mut ratatui::Frame) {
    let theme = app.current_theme;
    app.current_theme = super::get_theme(super::DEFAULT_THEME_ID);
    app.ui(f);
    let plain = plain_backgrounds(app.current_theme);
    strip_colours(f.buffer_mut(), &plain, Some(app.current_theme.border_focus));
    app.current_theme = theme;
}

/// The backgrounds a theme paints panes with. Any other background marks a
/// highlight: `bg_selected`, and `bg_surface`, which the task list, pickers
/// and the status bar use as their highlight.
pub(crate) const fn plain_backgrounds(theme: &Theme) -> [Color; 2] {
    [theme.bg_app, theme.bg_sidebar]
}

/// Drop every colour from a drawn frame. `plain_bgs` are the pane backgrounds;
/// a cell on any other non-default background is a highlight and becomes
/// reversed. A box-drawing cell in `focus_border` colour (the focused pane's
/// border) becomes bold, so the focused pane still shows.
pub(crate) fn strip_colours(buf: &mut Buffer, plain_bgs: &[Color], focus_border: Option<Color>) {
    for cell in &mut buf.content {
        let mut modifier = cell.modifier;
        if cell.bg != Color::Reset && !plain_bgs.contains(&cell.bg) {
            modifier.insert(Modifier::REVERSED);
        }
        if focus_border.is_some_and(|c| c == cell.fg) && is_box_drawing(cell.symbol()) {
            modifier.insert(Modifier::BOLD);
        }
        // `Style::reset()` clears fg, bg and the underline colour, and every
        // modifier, so the kept modifiers go back on afterwards.
        cell.set_style(Style::reset());
        cell.modifier = modifier;
    }
}

/// A border glyph (Unicode Box Drawing block, U+2500–U+257F).
fn is_box_drawing(symbol: &str) -> bool {
    symbol
        .chars()
        .next()
        .is_some_and(|c| ('\u{2500}'..='\u{257F}').contains(&c))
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

        strip_colours(&mut buf, &plain_backgrounds(theme), None);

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

    /// `draw_without_colour` relies on this: in the default theme every
    /// highlight background differs from the pane backgrounds and from the
    /// unfocused border colour.
    #[test]
    fn the_default_theme_keeps_highlights_apart_from_panes() {
        let t = super::super::get_theme(super::super::DEFAULT_THEME_ID);
        let plain = plain_backgrounds(t);
        assert!(!plain.contains(&t.bg_surface));
        assert!(!plain.contains(&t.bg_selected));
        assert_ne!(t.border_focus, t.border_primary);
    }

    #[test]
    fn a_highlight_background_becomes_reversed() {
        let theme = crate::theme::default_theme();
        let mut buf = Buffer::empty(Rect::new(0, 0, 2, 1));
        buf.set_string(0, 0, "s", Style::default().bg(theme.bg_selected));
        buf.set_string(1, 0, "p", Style::default().bg(theme.bg_sidebar));

        strip_colours(&mut buf, &plain_backgrounds(theme), None);

        assert!(buf.content[0].modifier.contains(Modifier::REVERSED));
        assert!(!buf.content[1].modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn with_no_plain_backgrounds_any_background_is_a_highlight() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 2, 1));
        buf.set_string(0, 0, "t", Style::default().bg(Color::Magenta));
        buf.set_string(1, 0, "u", Style::default());

        strip_colours(&mut buf, &[], None);

        assert!(buf.content[0].modifier.contains(Modifier::REVERSED));
        assert!(!buf.content[1].modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn the_focused_border_turns_bold_and_text_in_its_colour_does_not() {
        let focus = Color::Rgb(9, 9, 9);
        let mut buf = Buffer::empty(Rect::new(0, 0, 3, 1));
        buf.set_string(0, 0, "\u{2500}", Style::default().fg(focus));
        buf.set_string(1, 0, "x", Style::default().fg(focus));
        buf.set_string(2, 0, "\u{2502}", Style::default().fg(Color::Rgb(1, 1, 1)));

        strip_colours(&mut buf, &[], Some(focus));

        assert!(buf.content[0].modifier.contains(Modifier::BOLD));
        assert!(!buf.content[1].modifier.contains(Modifier::BOLD));
        assert!(!buf.content[2].modifier.contains(Modifier::BOLD));
    }
}
