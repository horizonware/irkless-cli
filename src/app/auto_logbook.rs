//! Auto-move to Logbook, App half (`cli-auto-logbook`): remember a sync
//! poll's "store is current" signal and turn it into a queued
//! [`PendingMutation::AutoLogbook`] once it is safe and due. The sweep itself
//! is pure domain (`commands::sweep_stale_logbook`) run by the handlers.

use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use super::{App, PendingMutation};
use crate::config::AppConfig;
use crate::core::commands;

/// At most one automatic sweep an hour (web `AUTO_LOGBOOK_INTERVAL_MS`).
pub(crate) const AUTO_LOGBOOK_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// The preference plus the run state. Lives on `SyncUi`: the sweep is driven
/// by sync polls.
#[derive(Debug, Clone, Default)]
pub(crate) struct AutoLogbookUi {
    /// `config.json` `auto_logbook` (off by default).
    pub enabled: bool,
    /// `config.json` `auto_logbook_days`, already normalised to 1–365.
    pub days: u32,
    /// When the last sweep was due and checked. In memory only, as per tab on
    /// the web: a restart may sweep again at the next confirmed poll.
    pub last_run: Option<Instant>,
    /// A poll confirmed the store is current and nothing has acted on it yet.
    pub contact_pending: bool,
}

impl AutoLogbookUi {
    pub(crate) const fn from_config(cfg: &AppConfig) -> Self {
        Self {
            enabled: cfg.auto_logbook,
            days: cfg.auto_logbook_days,
            last_run: None,
            contact_pending: false,
        }
    }
}

impl App {
    /// A sync poll confirmed the local store is current with the server
    /// (`SyncEvent::StoreCurrent`, the web's "server contact").
    pub(crate) const fn note_store_current(&mut self) {
        if self.sync.auto_logbook.enabled {
            self.sync.auto_logbook.contact_pending = true;
        }
    }

    /// A store reload, drag or reorder drop is live: the cache may be stale
    /// or about to change, so the sweep must neither queue nor run.
    pub(crate) fn auto_logbook_blocked(&self) -> bool {
        self.reorder.server_reload_pending
            || self.reorder.drag.is_some()
            || self.has_pending_reorder_drop()
    }

    /// A queued sweep reached dispatch while blocked: drop it and run it
    /// again at the first moment it is safe (no hourly wait).
    pub(crate) const fn rearm_auto_logbook(&mut self) {
        self.sync.auto_logbook.contact_pending = true;
        self.sync.auto_logbook.last_run = None;
    }

    /// Queue the auto sweep when every condition holds; returns whether it
    /// was queued. The conditions:
    /// - the preference is on and a poll confirmed the store is current;
    /// - any pending store reload has been applied. Handlers compute from
    ///   this cache, and a stale row must never overwrite a fresher merged
    ///   one. Until then the signal is kept;
    /// - the last sweep was over an hour ago;
    /// - the account may edit. A lapsed account's refusal notice would
    ///   otherwise appear for a write the user didn't ask for;
    /// - at least one row qualifies. An empty write would raise
    ///   `sync.in_flight` with no push behind it.
    pub(crate) fn maybe_queue_auto_logbook(&mut self, now: Instant, wall: DateTime<Utc>) -> bool {
        let auto = &self.sync.auto_logbook;
        if !auto.enabled || !auto.contact_pending {
            return false;
        }
        if self.auto_logbook_blocked() {
            return false;
        }
        self.sync.auto_logbook.contact_pending = false;
        let due = self
            .sync
            .auto_logbook
            .last_run
            .is_none_or(|at| now.duration_since(at) >= AUTO_LOGBOOK_INTERVAL);
        if !due || self.sync.account.notice().is_some() {
            return false;
        }
        self.sync.auto_logbook.last_run = Some(now);
        let days = self.sync.auto_logbook.days;
        let workspace = self.data.full_workspace();
        if !commands::has_stale_completions(&workspace.tasks, &workspace.projects, wall, days) {
            return false;
        }
        self.enqueue_mutation(PendingMutation::AutoLogbook(days));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::account::AccountStanding;
    use crate::models::Task;

    fn wall() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-26T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn old_done(id: &str) -> Task {
        Task {
            id: id.to_string(),
            title: id.to_string(),
            is_completed: true,
            completed_at: Some((wall() - chrono::Duration::days(30)).to_rfc3339()),
            ..Task::default()
        }
    }

    fn app_with(tasks: Vec<Task>, enabled: bool) -> App {
        let mut app = App::new(vec![], vec![], tasks, vec![], None);
        app.sync.auto_logbook = AutoLogbookUi {
            enabled,
            days: 7,
            ..AutoLogbookUi::default()
        };
        app
    }

    fn queued(app: &mut App) -> usize {
        let mut n = 0;
        while let Some(m) = app.take_next_mutation() {
            assert!(matches!(m, PendingMutation::AutoLogbook(7)));
            n += 1;
        }
        n
    }

    #[test]
    fn off_by_default() {
        let app = App::new(vec![], vec![], vec![], vec![], None);
        assert!(!app.sync.auto_logbook.enabled);
        assert_eq!(app.sync.auto_logbook.days, 7);
    }

    #[test]
    fn off_never_queues() {
        let mut app = app_with(vec![old_done("t")], false);
        app.note_store_current();
        assert!(!app.maybe_queue_auto_logbook(Instant::now(), wall()));
        assert_eq!(queued(&mut app), 0);
    }

    #[test]
    fn nothing_queues_without_a_confirmed_poll() {
        let mut app = app_with(vec![old_done("t")], true);
        assert!(!app.maybe_queue_auto_logbook(Instant::now(), wall()));
        assert_eq!(queued(&mut app), 0);
    }

    #[test]
    fn a_confirmed_poll_queues_one_sweep() {
        let mut app = app_with(vec![old_done("t")], true);
        app.note_store_current();
        assert!(app.maybe_queue_auto_logbook(Instant::now(), wall()));
        assert_eq!(queued(&mut app), 1);
        assert!(!app.sync.auto_logbook.contact_pending);
    }

    #[test]
    fn at_most_once_an_hour() {
        let mut app = app_with(vec![old_done("t")], true);
        let start = Instant::now();
        app.note_store_current();
        assert!(app.maybe_queue_auto_logbook(start, wall()));

        app.note_store_current();
        let almost = start + AUTO_LOGBOOK_INTERVAL - Duration::from_secs(60);
        assert!(!app.maybe_queue_auto_logbook(almost, wall()));
        assert!(
            !app.sync.auto_logbook.contact_pending,
            "a poll inside the hour is spent, not kept"
        );

        app.note_store_current();
        assert!(app.maybe_queue_auto_logbook(start + AUTO_LOGBOOK_INTERVAL, wall()));
        assert_eq!(queued(&mut app), 2);
    }

    #[test]
    fn a_pending_reload_holds_the_signal_until_it_lands() {
        let mut app = app_with(vec![old_done("t")], true);
        app.reorder.server_reload_pending = true;
        app.note_store_current();
        assert!(!app.maybe_queue_auto_logbook(Instant::now(), wall()));
        assert!(app.sync.auto_logbook.contact_pending, "kept for later");
        assert!(app.sync.auto_logbook.last_run.is_none(), "not stamped");

        app.reorder.server_reload_pending = false;
        assert!(app.maybe_queue_auto_logbook(Instant::now(), wall()));
        assert_eq!(queued(&mut app), 1);
    }

    #[test]
    fn nothing_queues_when_no_row_qualifies() {
        let recent = Task {
            completed_at: Some((wall() - chrono::Duration::days(2)).to_rfc3339()),
            ..old_done("recent")
        };
        let mut app = app_with(vec![recent], true);
        app.note_store_current();
        assert!(!app.maybe_queue_auto_logbook(Instant::now(), wall()));
        assert_eq!(queued(&mut app), 0);
    }

    #[test]
    fn a_lapsed_account_queues_nothing() {
        let mut app = app_with(vec![old_done("t")], true);
        app.sync.account = AccountStanding::Locked;
        app.note_store_current();
        assert!(!app.maybe_queue_auto_logbook(Instant::now(), wall()));
        assert_eq!(queued(&mut app), 0);
    }

    #[test]
    fn the_preference_comes_from_config() {
        let cfg = AppConfig {
            auto_logbook: true,
            auto_logbook_days: 30,
            ..AppConfig::default()
        };
        let auto = AutoLogbookUi::from_config(&cfg);
        assert!(auto.enabled);
        assert_eq!(auto.days, 30);
    }
}
