//! The attachment text viewer (`InputMode::AttachmentViewer`, `att-viewers`):
//! a centred read-only popup over the sanitised, wrapped file text, with the
//! scroll position and keys in its borders. Keys and state live in
//! `app/attachments/viewer.rs`; only the visible rows are drawn, so a 1 MiB
//! file costs one page per frame.

use ratatui::{
    Frame,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

use crate::app::App;
use crate::app::attachments::viewer::truncated_note;

impl App {
    pub(crate) fn render_attachment_viewer(&mut self, f: &mut Frame) {
        let t = self.current_theme;
        let area = Self::centered_rect(85, 85, f.area());
        let Some(viewer) = self.attach.viewer.as_mut() else {
            return;
        };
        f.render_widget(Clear, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                format!(" {} ", viewer.title),
                Style::default()
                    .fg(t.accent_primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_bottom(Line::from(" j/k · PgDn/PgUp · g/G · Esc close ").centered())
            .border_style(Style::default().fg(t.accent_primary))
            .style(Style::default().bg(t.bg_app));
        let inner = block.inner(area);
        // The cut note takes the last row, so it is always on screen.
        let text_height = inner.height.saturating_sub(u16::from(viewer.truncated));
        viewer.layout(inner.width, text_height);
        let rows = viewer.row_count();
        let position = if rows == 0 {
            " empty ".to_string()
        } else {
            let last = (viewer.top() + viewer.visible().len()).min(rows);
            format!(" {}–{last} of {rows} ", viewer.top() + 1)
        };
        let block = block.title(Line::from(position).right_aligned());
        f.render_widget(block, area);

        let text = Style::default().fg(t.text_primary);
        let mut lines: Vec<Line> = viewer
            .visible()
            .iter()
            .map(|row| Line::from(Span::styled(row.clone(), text)))
            .collect();
        if viewer.truncated {
            lines.resize(usize::from(text_height), Line::default());
            lines.push(Line::from(Span::styled(
                truncated_note(),
                Style::default().fg(t.warning),
            )));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use crate::app::App;
    use crate::app::attachments::viewer::ViewerState;
    use crate::core::attachment_open::prepare_text;

    fn screen(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|f| app.render_attachment_viewer(f))
            .expect("draw the attachment viewer");
        terminal
            .backend()
            .buffer()
            .content()
            .chunks(width as usize)
            .map(|row| {
                row.iter()
                    .map(ratatui::buffer::Cell::symbol)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn app_with(text: &[u8]) -> App {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        let doc = prepare_text(text).unwrap();
        app.attach.viewer = Some(ViewerState::new("notes.md", doc));
        app
    }

    #[test]
    fn the_viewer_draws_title_text_and_position() {
        let mut app = app_with(b"# Heading\nfirst line\n\x1b[31mred\x1b[0m");
        let out = screen(&mut app, 60, 12);
        assert!(out.contains("notes.md"), "{out}");
        assert!(out.contains("# Heading"), "{out}");
        assert!(out.contains("red"), "{out}");
        assert!(!out.contains("[31m"), "escapes are stripped: {out}");
        assert!(out.contains("1–3 of 3"), "{out}");
        insta::assert_snapshot!(out);
    }

    #[test]
    fn long_lines_wrap_and_tiny_frames_do_not_panic() {
        let mut app = app_with("x".repeat(100).as_bytes());
        let out = screen(&mut app, 40, 10);
        assert!(out.contains("of 4"), "100 chars wrap into 4 rows: {out}");
        let _ = screen(&mut app, 4, 3);
        let _ = screen(&mut app, 1, 1);

        let mut app = app_with(b"");
        assert!(screen(&mut app, 40, 10).contains("empty"));
    }

    #[test]
    fn a_cut_file_says_so_on_the_last_row() {
        let mut bytes = b"start\n".to_vec();
        bytes.resize(crate::core::attachment_open::TEXT_CAP_BYTES + 10, b'a');
        let mut app = app_with(&bytes);
        let out = screen(&mut app, 80, 12);
        assert!(out.contains("truncated"), "{out}");
        assert!(out.contains("start"), "{out}");
    }
}
