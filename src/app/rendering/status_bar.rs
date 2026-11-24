//! Profile status bar painted along the bottom of the frame. Shows the
//! active profile, online/offline/mock mode, the sync state, and a
//! short-lived undo/redo feedback message when present.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use super::super::{AccountMode, App, SyncStatus};

impl App {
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
        // Transient undo/redo feedback takes the lead position when present.
        if let Some(msg) = &self.undo.feedback {
            spans.insert(
                0,
                Span::styled(
                    format!(" {msg} ·"),
                    Style::default()
                        .fg(self.current_theme.info)
                        .add_modifier(Modifier::BOLD),
                ),
            );
        }
        let line = Line::from(spans);
        f.render_widget(
            Paragraph::new(line).style(Style::default().bg(self.current_theme.bg_surface)),
            area,
        );
    }
}
