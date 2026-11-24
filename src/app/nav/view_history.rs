//! `[` / `]` view history (`cli-view-history`; web frontend 896d389).
//!
//! An in-memory list of **settled** views visited this session, keyed by the
//! same `(SidebarView, sidebar_item_key)` identity Back-from-Trash records.
//! One hook runs after every handled event and records when the task pane
//! has focus, or when a non-browsing event changed the view (a number key, a
//! goto key, a click). Moving the sidebar cursor with `j`/`k` is browsing
//! and records nothing (Ryan, 2026-09-21). Stepping restores through
//! [`App::restore_view`] and is never recorded: after a step the current
//! view *is* the entry under the cursor. Not persisted — a new process (and
//! so a sign-out or another profile) starts empty.

use ratatui::crossterm::event::{KeyCode, KeyEvent, MouseEvent, MouseEventKind};

use crate::app::nav::trash_nav::sidebar_item_key;
use crate::app::{App, ViewBeforeTrash};

/// History cap (web parity).
pub(crate) const HISTORY_CAP: usize = 50;

/// A view identity: the sidebar view and its selected row's key.
pub(crate) type ViewKey = ViewBeforeTrash;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct ViewHistory {
    entries: Vec<ViewKey>,
    cursor: usize,
}

impl ViewHistory {
    pub(crate) fn current(&self) -> Option<&ViewKey> {
        self.entries.get(self.cursor)
    }

    #[cfg(test)]
    pub(crate) fn entries(&self) -> &[ViewKey] {
        &self.entries
    }

    /// Record `key` as the newest entry: a repeat of the current entry is
    /// dropped, anything forward of the cursor is discarded, and the oldest
    /// entry goes once the cap is passed. `true` when something was added.
    pub(crate) fn record(&mut self, key: ViewKey) -> bool {
        if self.current() == Some(&key) {
            return false;
        }
        if !self.entries.is_empty() {
            self.entries.truncate(self.cursor + 1);
        }
        self.entries.push(key);
        if self.entries.len() > HISTORY_CAP {
            self.entries.remove(0);
        }
        self.cursor = self.entries.len() - 1;
        true
    }

    /// Indices to try for a step, nearest first. When the current view is
    /// not the entry under the cursor (the user browsed away without
    /// settling), Back first returns to that entry.
    fn step_candidates(&self, back: bool, here: Option<&ViewKey>) -> Vec<usize> {
        if self.entries.is_empty() {
            return Vec::new();
        }
        if back {
            let from = if here == self.current() {
                self.cursor
            } else {
                self.cursor + 1
            };
            (0..from).rev().collect()
        } else {
            (self.cursor + 1..self.entries.len()).collect()
        }
    }
}

/// Keys that only move the sidebar cursor: browsing, never history.
const fn is_browse_key(key: &KeyEvent) -> bool {
    matches!(
        key.code,
        KeyCode::Char('j' | 'k' | 'g' | 'G')
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Home
            | KeyCode::End
            | KeyCode::PageUp
            | KeyCode::PageDown
    )
}

impl App {
    /// The current view identity (`None` item for rows without a key).
    pub(crate) fn view_key(&self) -> ViewKey {
        ViewKey {
            view: self.sidebar.view.clone(),
            item: self
                .sidebar
                .items
                .get(self.sidebar.index)
                .and_then(sidebar_item_key),
        }
    }

    /// Post-key hook: see the module docs.
    pub(crate) fn note_view_after_key(&mut self, before: &ViewKey, key: &KeyEvent) {
        self.note_view(before, is_browse_key(key));
    }

    /// Post-mouse hook: a wheel scroll browses; a click settles.
    pub(crate) fn note_view_after_mouse(&mut self, before: &ViewKey, mouse: &MouseEvent) {
        let browse = matches!(
            mouse.kind,
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown | MouseEventKind::Moved
        );
        self.note_view(before, browse);
    }

    fn note_view(&mut self, before: &ViewKey, browse: bool) {
        // Entry 0: the view the session started on.
        if self.sidebar.history.current().is_none() {
            self.sidebar.history.record(before.clone());
        }
        let here = self.view_key();
        let settled = self.selected_column != 0 || (!browse && &here != before);
        if settled {
            self.sidebar.history.record(here);
        }
    }

    /// `[` (back) / `]` (forward): restore the nearest entry whose row still
    /// exists, keeping the focused pane. Never recorded.
    pub(crate) fn step_view_history(&mut self, back: bool) {
        let here = self.view_key();
        let candidates = self.sidebar.history.step_candidates(back, Some(&here));
        for i in candidates {
            let Some(entry) = self.sidebar.history.entries.get(i).cloned() else {
                continue;
            };
            if self.restore_view(&entry, true) {
                self.sidebar.history.cursor = i;
                return;
            }
        }
        self.undo.feedback = Some(
            if back {
                "No earlier view"
            } else {
                "No later view"
            }
            .to_string(),
        );
    }
}

#[cfg(test)]
mod tests;
