//! Profile status bar painted along the bottom of the frame. Shows the
//! active profile, online/offline/mock mode, the sync state, and a
//! short-lived feedback message when present. The pane is narrow, so the bar
//! grows for words that don't fit on one row.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
};

use super::super::{AccountMode, App, SyncStatus};

/// Most rows the bar takes, whatever the size of its pane, and the share of
/// the pane it takes at most.
const MAX_ROWS: u16 = 10;
const PANE_SHARE: u16 = 3;

/// What stands for the rest of words that don't fit.
const CUT: &str = "… (all of it: irkless.log)";

impl App {
    /// What leads the bar and should be read in full: a lost session for as
    /// long as it lasts, then the transient feedback.
    fn status_lead(&self) -> Vec<Span<'_>> {
        let bold = |text: &str, colour| {
            let style = Style::default().fg(colour).add_modifier(Modifier::BOLD);
            Span::styled(format!(" {text} ·"), style)
        };
        let lost = self.sync.session_loss.map(|loss| loss.label());
        let feedback = self.undo.feedback.as_deref();
        lost.map(|words| bold(words, self.current_theme.error))
            .into_iter()
            .chain(feedback.map(|words| bold(words, self.current_theme.info)))
            .collect()
    }

    /// Rows the bar takes at the bottom of `pane`.
    pub(super) fn status_bar_rows(&self, pane: Rect) -> u16 {
        let most = (pane.height / PANE_SHARE).clamp(1, MAX_ROWS);
        rows_of(&self.status_lead(), usize::from(pane.width)).clamp(1, most)
    }

    pub(super) fn render_profile_status_bar(&self, f: &mut Frame, area: Rect) {
        if area.height == 0 {
            return;
        }

        let (mode_label, mode_style) = match self.profile.mode {
            AccountMode::Offline => (
                "Offline".to_string(),
                Style::default().fg(self.current_theme.text_tertiary),
            ),
            AccountMode::Mock => (
                "Mock".to_string(),
                Style::default().fg(self.current_theme.info),
            ),
            AccountMode::Online => {
                let env = self.profile.environment_label.as_deref().unwrap_or("prod");
                (
                    format!("Online {env}"),
                    Style::default().fg(self.current_theme.info),
                )
            }
        };
        let (sync_label, sync_style) = match self.sync.status {
            SyncStatus::Offline => (
                "Local only",
                Style::default().fg(self.current_theme.text_tertiary),
            ),
            SyncStatus::Mock => (
                "No sync",
                Style::default().fg(self.current_theme.text_tertiary),
            ),
            #[cfg(test)]
            SyncStatus::Connecting => (
                "Connecting",
                Style::default().fg(self.current_theme.warning),
            ),
            SyncStatus::Synced => ("Synced", Style::default().fg(self.current_theme.success)),
            SyncStatus::Syncing => ("Syncing", Style::default().fg(self.current_theme.warning)),
            SyncStatus::Failed => ("Sync failed", Style::default().fg(self.current_theme.error)),
        };
        // A lapsed account outranks the sync state: say why nothing pushes.
        let (sync_label, sync_style) = match self.sync.account.label() {
            Some(label) => (label, Style::default().fg(self.current_theme.warning)),
            None => (sync_label, sync_style),
        };
        // A lost session leads the bar; here it only must not say "Synced".
        let (sync_label, sync_style) = match self.sync.session_loss {
            Some(_) => ("Not syncing", Style::default().fg(self.current_theme.error)),
            None => (sync_label, sync_style),
        };
        let username = self
            .profile
            .username
            .as_deref()
            .map(|name| format!(" · {name}"))
            .unwrap_or_default();
        let mut spans = vec![
            Span::styled(
                " Profile ",
                Style::default().fg(self.current_theme.text_tertiary),
            ),
            Span::styled(
                self.profile.name.clone(),
                Style::default()
                    .fg(self.current_theme.text_primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" ({}) · ", self.profile.slug),
                Style::default().fg(self.current_theme.text_tertiary),
            ),
            Span::styled(mode_label, mode_style),
            Span::styled(
                username,
                Style::default().fg(self.current_theme.text_secondary),
            ),
            Span::styled(" · ", Style::default().fg(self.current_theme.text_tertiary)),
            Span::styled(sync_label, sync_style),
        ];
        // A failed payment still syncs: warn beside the sync state.
        if self.sync.account.in_grace() {
            spans.push(Span::styled(
                " · Payment due",
                Style::default().fg(self.current_theme.warning),
            ));
        }
        // Marked tasks (`add-cli-multi-select`) lead, unless feedback does.
        if self.undo.feedback.is_none() && !self.marks.is_empty() {
            let range = if self.marks.range_active() {
                " · V range"
            } else {
                ""
            };
            spans.insert(
                0,
                Span::styled(
                    format!(" {} selected{range} · Esc clears ·", self.marks.len()),
                    Style::default()
                        .fg(self.current_theme.warning)
                        .add_modifier(Modifier::BOLD),
                ),
            );
        }
        spans.splice(0..0, fitted(self.status_lead(), area));
        let line = Line::from(spans);
        let mut bar =
            Paragraph::new(line).style(Style::default().bg(self.current_theme.bg_surface));
        if area.height > 1 {
            bar = bar.wrap(Wrap { trim: true });
        }
        f.render_widget(bar, area);
    }
}

/// Cut the last of `lead` until it fits `area`, and say where the rest is.
fn fitted(mut lead: Vec<Span<'_>>, area: Rect) -> Vec<Span<'_>> {
    let (width, height) = (usize::from(area.width), area.height);
    if height <= 1 || rows_of(&lead, width) <= height {
        return lead;
    }
    while let Some(last) = lead.pop() {
        let mut words: Vec<char> = last.content.chars().collect();
        while words.pop().is_some() {
            let short: String = words.iter().collect();
            lead.push(Span::styled(
                format!("{}{CUT}", short.trim_end()),
                last.style,
            ));
            if rows_of(&lead, width) <= height {
                return lead;
            }
            lead.pop();
        }
    }
    lead
}

fn rows_of(lead: &[Span<'_>], width: usize) -> u16 {
    let words: String = lead.iter().map(|span| span.content.as_ref()).collect();
    wrapped_rows(&words, width)
}

/// Rows `text` takes when wrapped at words; a word wider than a row is split.
fn wrapped_rows(text: &str, width: usize) -> u16 {
    if width == 0 {
        return 1;
    }
    let (mut rows, mut used) = (1, 0);
    for word in text.split_whitespace() {
        let wide = Span::raw(word).width();
        if used > 0 && used + 1 + wide > width {
            rows += 1;
            used = 0;
        }
        used += wide + usize::from(used > 0);
        while used > width {
            rows += 1;
            used -= width;
        }
    }
    u16::try_from(rows).unwrap_or(u16::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn bar(app: &App, width: u16, pane_height: u16) -> (u16, String) {
        let pane = Rect::new(0, 0, width, pane_height);
        let rows = app.status_bar_rows(pane);
        let mut terminal = Terminal::new(TestBackend::new(width, rows)).unwrap();
        terminal
            .draw(|f| app.render_profile_status_bar(f, f.area()))
            .unwrap();
        let cells = terminal.backend().buffer().content().iter();
        (rows, cells.map(|c| c.symbol()).collect())
    }

    #[test]
    fn a_long_notice_leaves_the_pane_most_of_its_rows() {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.undo.feedback = Some(format!("Notice {}end", "of many words ".repeat(40)));

        for (width, height, most) in [(40, 60, 10), (18, 22, 7), (8, 10, 3), (4, 4, 1), (1, 1, 1)] {
            let (rows, text) = bar(&app, width, height);
            assert!(rows <= most, "{width}x{height}: {rows}");
            if width >= 18 {
                assert!(text.contains("Notice"), "{text}");
                assert!(text.contains("irkless.log)"), "{text}");
            }
        }
    }

    #[test]
    fn a_notice_that_fits_is_shown_whole() {
        let mut app = App::new(vec![], vec![], vec![], vec![], None);
        app.undo.feedback = Some("Notice of nine words that wraps to the end".to_string());

        let (rows, text) = bar(&app, 20, 22);

        assert_eq!(rows, 3);
        assert!(
            text.contains("end ·") && !text.contains("irkless.log"),
            "{text}"
        );
    }
}
