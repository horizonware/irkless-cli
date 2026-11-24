//! Leap-jump overlay: paints the matched two-char prefix + jump labels on top
//! of the already-drawn sidebar/task list, used by `;`-leap navigation.

use ratatui::style::{Modifier, Style};

use crate::app::App;

impl App {
    pub(crate) fn render_leap_overlay(&mut self, f: &mut ratatui::Frame) {
        let Some(st) = self.modals.leap.as_ref() else {
            return;
        };
        if st.matches.is_empty() {
            return;
        }
        let theme = self.current_theme;
        let match_style = Style::default()
            .bg(theme.warning)
            .fg(theme.bg_app)
            .add_modifier(Modifier::BOLD);
        let label_style = Style::default()
            .bg(theme.error)
            .fg(theme.bg_app)
            .add_modifier(Modifier::BOLD);

        let buf = f.buffer_mut();
        let buf_right = buf.area().right();
        let buf_bottom = buf.area().bottom();

        for m in &st.matches {
            // Paint the 2 matched cells in the match style.
            for dx in 0..2u16 {
                let x = m.screen_x_match + dx;
                if x >= buf_right || m.screen_y >= buf_bottom {
                    continue;
                }
                let cell = &mut buf[(x, m.screen_y)];
                cell.set_style(match_style);
                // Don't rewrite the char — keep what the list widget drew.
            }

            // Paint the label char (only present on multi-match).
            if let Some(label_char) = m.label {
                let x = m.label_cell_x;
                if x < buf_right && m.screen_y < buf_bottom {
                    let cell = &mut buf[(x, m.screen_y)];
                    cell.set_char(label_char);
                    cell.set_style(label_style);
                }
            }
        }
    }
}
