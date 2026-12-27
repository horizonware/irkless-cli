//! Right-hand preview of the attach picker: name, kind, size, modified date
//! and whether the entry can be attached. Metadata only — no file contents.

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    symbols,
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};

use crate::app::App;
use crate::app::attachments::PathPromptState;
use crate::app::attachments::save::shown_name;
use crate::core::attachments::MAX_ATTACHMENT_BYTES;
use crate::models::Attachment;

impl App {
    /// What is being saved: its name on the server and its size.
    fn saved_file_lines(&self, attachment: &Attachment) -> Vec<Line<'static>> {
        let t = self.current_theme;
        let mut lines = vec![Line::from(Span::styled(
            format!(" {}", shown_name(attachment)),
            Style::default()
                .fg(t.text_primary)
                .add_modifier(Modifier::BOLD),
        ))];
        if let Some(size) = attachment.size.and_then(|n| u64::try_from(n).ok()) {
            lines.push(Line::from(Span::styled(
                format!(" {}", human_size(size)),
                Style::default().fg(t.text_secondary),
            )));
        }
        lines
    }

    pub(super) fn render_attach_preview(
        &self,
        f: &mut ratatui::Frame,
        prompt: &PathPromptState,
        area: Rect,
    ) {
        let t = self.current_theme;
        let block = Block::default()
            .borders(Borders::TOP | Borders::LEFT)
            // Meets the list's top rule as a `┬`.
            .border_set(symbols::border::Set {
                top_left: symbols::line::HORIZONTAL_DOWN,
                ..symbols::border::PLAIN
            })
            .border_style(Style::default().fg(t.border_primary));
        if let Some(save) = &prompt.save {
            f.render_widget(
                Paragraph::new(self.saved_file_lines(&save.attachment))
                    .wrap(Wrap { trim: false })
                    .block(block),
                area,
            );
            return;
        }
        let Some(entry) = prompt.selected_entry() else {
            f.render_widget(
                Paragraph::new(Span::styled(
                    " No matches",
                    Style::default().fg(t.text_tertiary),
                ))
                .block(block),
                area,
            );
            return;
        };
        let mut lines = vec![Line::from(Span::styled(
            format!(" {}", entry.name),
            Style::default()
                .fg(t.text_primary)
                .add_modifier(Modifier::BOLD),
        ))];
        let secondary = Style::default().fg(t.text_secondary);
        if entry.is_dir {
            lines.push(Line::from(Span::styled(" Folder", secondary)));
        } else {
            lines.push(Line::from(Span::styled(
                format!(" {} · {}", kind(&entry.name), human_size(entry.size)),
                secondary,
            )));
        }
        if let Some(modified) = entry.modified {
            let local: chrono::DateTime<chrono::Local> = modified.into();
            lines.push(Line::from(Span::styled(
                format!(" modified {}", local.format("%-d %b %Y %H:%M")),
                secondary,
            )));
        }
        lines.push(Line::default());
        lines.push(if entry.is_dir {
            Line::from(Span::styled(
                " → or Enter opens it",
                Style::default().fg(t.text_tertiary),
            ))
        } else if entry.size > MAX_ATTACHMENT_BYTES {
            Line::from(Span::styled(
                " ✗ over 100 MiB",
                Style::default().fg(t.error),
            ))
        } else {
            Line::from(Span::styled(
                " ✓ under 100 MiB",
                Style::default().fg(t.success),
            ))
        });
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .block(block),
            area,
        );
    }
}

/// A file's kind from its extension.
fn kind(name: &str) -> String {
    let ext = std::path::Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase());
    let Some(ext) = ext else {
        return "File".to_string();
    };
    match ext.as_str() {
        "pdf" => "PDF",
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "bmp" | "svg" => "Image",
        "txt" | "md" | "markdown" => "Text",
        "csv" => "CSV",
        "json" => "JSON",
        "doc" | "docx" | "odt" | "rtf" => "Document",
        "xls" | "xlsx" | "ods" | "numbers" => "Spreadsheet",
        "ppt" | "pptx" | "odp" | "key" => "Presentation",
        "zip" => "Zip archive",
        other => return format!("{} file", other.to_uppercase()),
    }
    .to_string()
}

/// `512 B`, `212 KB`, `3.4 MB` (binary units, as the 100 MiB cap).
fn human_size(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * 1024;
    if bytes < KIB {
        format!("{bytes} B")
    } else if bytes < MIB {
        format!("{} KB", bytes.div_ceil(KIB))
    } else {
        // Tenths of a MiB, rounded half up, without float casts.
        let tenths = (bytes * 10 + MIB / 2) / MIB;
        format!("{}.{} MB", tenths / 10, tenths % 10)
    }
}

#[cfg(test)]
mod tests {
    use super::{human_size, kind};

    #[test]
    fn kinds_come_from_the_extension() {
        assert_eq!(kind("receipt.PDF"), "PDF");
        assert_eq!(kind("photo.jpeg"), "Image");
        assert_eq!(kind("data.parquet"), "PARQUET file");
        assert_eq!(kind("Makefile"), "File");
    }

    #[test]
    fn sizes_read_like_a_file_manager() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(212 * 1024), "212 KB");
        assert_eq!(human_size(1025), "2 KB");
        assert_eq!(human_size(10 * 1024 * 1024), "10.0 MB");
        assert_eq!(human_size(3 * 1024 * 1024 + 400 * 1024), "3.4 MB");
    }
}
