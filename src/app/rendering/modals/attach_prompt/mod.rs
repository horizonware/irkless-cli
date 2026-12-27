//! The "Attach file" picker: an editable `Path:` line over the folder it
//! names (filtered by the segment being typed) and a preview of the selected
//! entry. Keys are handled in `attachments/prompt.rs`. The same picker, with
//! folders only, asks where to save an attachment.

mod preview;

use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
};

use unicode_width::UnicodeWidthChar;

use crate::app::attachments::PathPromptState;
use crate::app::attachments::browser::MAX_ENTRIES;
use crate::app::{App, RowHit};

/// Smallest popup that still fits a list beside a preview.
const MIN_WIDTH: u16 = 60;
const MIN_HEIGHT: u16 = 14;

impl App {
    pub(crate) fn render_attach_prompt(&mut self, f: &mut ratatui::Frame) {
        let Some(prompt) = self.attach.prompt.as_ref() else {
            return;
        };
        let t = self.current_theme;
        let screen = f.area();
        let sized = Self::centered_rect(80, 70, screen);
        let popup_area = Self::centered_rect_fixed(
            sized.width.max(MIN_WIDTH),
            sized.height.max(MIN_HEIGHT),
            screen,
        );
        f.render_widget(ratatui::widgets::Clear, popup_area);
        let (title, keys) = if prompt.save.is_some() {
            (
                " Save attachment ",
                " ↑↓ folders · Tab complete · → open · ← up · Enter save · Esc cancel ",
            )
        } else {
            (
                " Attach file ",
                " ↑↓ select · Tab complete · → open · ← up · Enter attach · Esc cancel ",
            )
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Span::styled(
                title,
                Style::default()
                    .fg(t.accent_primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_bottom(Line::from(keys).centered())
            .border_style(Style::default().fg(t.accent_primary))
            .style(Style::default().bg(t.bg_app));
        let inner = block.inner(popup_area);
        f.render_widget(block, popup_area);

        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(1),
            ])
            .split(inner);

        // A long path keeps its tail (the file name and cursor) on one line.
        let room = usize::from(inner.width).saturating_sub("Path: ".len() + 1);
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("Path: ", Style::default().fg(t.text_secondary)),
                Span::styled(
                    format!("{}\u{258F}", tail_to_width(&prompt.input, room)),
                    Style::default().fg(t.text_primary),
                ),
            ])),
            rows[0],
        );
        f.render_widget(Paragraph::new(self.attach_status_line(prompt)), rows[1]);

        let body = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
            .split(rows[2]);
        let list_hit = self.render_attach_list(f, prompt, body[0]);
        self.render_attach_preview(f, prompt, body[1]);
        self.rects.attach_list = list_hit;
    }

    /// The refusal, else why the folder can't be listed, else the limits.
    fn attach_status_line(&self, prompt: &PathPromptState) -> Line<'static> {
        let t = self.current_theme;
        let listing = prompt.listing.as_ref();
        if let Some(error) = prompt
            .error
            .clone()
            .or_else(|| listing.and_then(|l| l.error.clone()))
        {
            return Line::from(Span::styled(error, Style::default().fg(t.error)));
        }
        let note = if prompt.save.is_some() {
            "Choose a folder, or type another path. Never replaces a file.".to_string()
        } else if listing.is_some_and(|l| l.truncated) {
            format!("Showing the first {MAX_ENTRIES} entries. Up to 100 MiB. Can't be undone.")
        } else {
            "Up to 100 MiB. Can't be undone.".to_string()
        };
        Line::from(Span::styled(note, Style::default().fg(t.text_tertiary)))
    }

    /// Draws the entry list; returns where its rows landed (row 0 = the
    /// match at the list's scroll offset) for mouse hits.
    fn render_attach_list(
        &self,
        f: &mut ratatui::Frame,
        prompt: &PathPromptState,
        area: Rect,
    ) -> RowHit {
        let t = self.current_theme;
        let matches = prompt.matches();
        let items: Vec<ListItem> = prompt.listing.as_ref().map_or_else(Vec::new, |listing| {
            matches
                .iter()
                .map(|&i| {
                    let entry = &listing.entries[i];
                    let (name, colour) = if entry.is_dir {
                        (format!("{}/", entry.name), t.accent_primary)
                    } else {
                        (entry.name.clone(), t.text_primary)
                    };
                    ListItem::new(Line::from(Span::styled(
                        format!(" {name}"),
                        Style::default().fg(colour),
                    )))
                })
                .collect()
        });
        let empty = items.is_empty();
        let block = Block::default()
            .borders(Borders::TOP)
            .border_style(Style::default().fg(t.border_primary));
        let rows = block.inner(area);
        let list = List::new(items)
            .block(block)
            .highlight_style(Style::default().bg(t.bg_selected))
            .highlight_symbol("›");
        // Stateful so the list scrolls to keep the selection on screen.
        let mut state = ListState::default();
        if !empty && prompt.highlights() {
            state.select(Some(prompt.selected.min(matches.len() - 1)));
        }
        f.render_stateful_widget(list, area, &mut state);
        RowHit {
            area: rows,
            first: state.offset(),
        }
    }
}

/// The end of `s` that fits in `max` columns, led by `…` when cut.
fn tail_to_width(s: &str, max: usize) -> String {
    if unicode_width::UnicodeWidthStr::width(s) <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut kept = Vec::new();
    let mut width = 0;
    for c in s.chars().rev() {
        let cw = c.width().unwrap_or(0);
        if width + cw > max - 1 {
            break;
        }
        width += cw;
        kept.push(c);
    }
    std::iter::once('…').chain(kept.into_iter().rev()).collect()
}

#[cfg(test)]
mod tests {
    use super::tail_to_width;

    #[test]
    fn short_paths_are_untouched() {
        assert_eq!(tail_to_width("~/a.pdf", 20), "~/a.pdf");
    }

    #[test]
    fn long_paths_keep_their_tail_within_the_width() {
        let path = "/private/tmp/some/very/long/folder name/receipt.pdf";
        let shown = tail_to_width(path, 16);
        assert_eq!(shown, "…ame/receipt.pdf");
        assert!(shown.starts_with('…') && shown.ends_with("receipt.pdf"));
        assert_eq!(unicode_width::UnicodeWidthStr::width(shown.as_str()), 16);
    }
}
