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

/// Most rows the bar takes from the pane above it.
const MAX_ROWS: u16 = 10;

impl App {
    /// What leads the bar and has to be read in full: a lost session for as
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

    /// Rows the bar needs in a pane `width` columns wide.
    pub(super) fn status_bar_rows(&self, width: u16) -> u16 {
        let words: String = self
            .status_lead()
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        wrapped_rows(&words, usize::from(width)).clamp(1, MAX_ROWS)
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
        spans.splice(0..0, self.status_lead());
        let line = Line::from(spans);
        let mut bar =
            Paragraph::new(line).style(Style::default().bg(self.current_theme.bg_surface));
        if area.height > 1 {
            bar = bar.wrap(Wrap { trim: true });
        }
        f.render_widget(bar, area);
    }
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
