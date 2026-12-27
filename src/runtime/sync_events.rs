//! What the TUI does with each event from the sync service.

use log::{debug, warn};
use std::sync::Arc;
use tokio::sync::Mutex;

use super::event_loop::reconcile_server_data_update;
use crate::app::App;
use crate::store::Store;
use crate::sync::SyncEvent;

pub(super) async fn apply_sync_event(
    app: &mut App,
    store: Option<&Arc<Mutex<Store>>>,
    event: SyncEvent,
) {
    match event {
        SyncEvent::ServerDataUpdated => {
            let _ = reconcile_server_data_update(app, store).await;
        }
        SyncEvent::StoreCurrent => app.note_store_current(),
        SyncEvent::SetAside => {
            if let Some(store) = store
                && let Some(notice) = store.lock().await.take_set_aside_notice()
            {
                warn!("[event-loop] Told: {notice}");
                // The same sync may just have said something about the push.
                let push_words = app.sync.push_words.take();
                let shown = app
                    .undo
                    .feedback
                    .take()
                    .filter(|w| push_words.as_ref() == Some(w));
                app.undo.feedback = Some(match shown {
                    Some(words) => format!("{notice} · {words}"),
                    None => notice,
                });
            }
        }
        SyncEvent::Session(loss) => app.sync.session_loss = loss,
        SyncEvent::AccountStanding(standing) => {
            let was_grace = app.sync.account.in_grace();
            app.undo.feedback = Some(standing.notice().unwrap_or_else(|| {
                if was_grace {
                    "Payment received: your subscription is active".to_string()
                } else {
                    "Subscription active: editing and sync are back".to_string()
                }
            }));
            app.sync.account = standing;
        }
        SyncEvent::PushComplete {
            synced,
            failed,
            refused,
        } => note_push(app, synced, failed, &refused),
    }
}

/// Show how a push pass went. The status keeps saying "Sync failed" while
/// rows are unsynced; the words appear once: when some start waiting for
/// another try, and when there are more that only the user can fix. A lapsed
/// account and a lost session have their own notice.
fn note_push(app: &mut App, synced: usize, failed: usize, refused: &[String]) {
    let unsynced = failed + refused.len();
    if unsynced > 0 {
        warn!("[event-loop] Push complete: {synced} synced, {unsynced} not");
    } else {
        debug!("[event-loop] Push complete: {synced} synced");
    }
    if app.sync.account.allows_writes() && app.sync.session_loss.is_none() {
        let mut words = Vec::new();
        if refused.len() > app.sync.refused {
            words.push(refused_words(refused));
        }
        if failed > 0 && app.sync.unsynced == 0 {
            words.push(retried_words(failed));
        }
        if !words.is_empty() {
            warn!("[event-loop] Told: {}", words.join(" · "));
            app.sync.push_words = Some(words.join(" · "));
            app.undo.feedback.clone_from(&app.sync.push_words);
        }
    }
    app.sync.unsynced = unsynced;
    app.sync.refused = refused.len();
    app.sync.status = app.sync.settled_status();
}

fn retried_words(failed: usize) -> String {
    let what = if failed == 1 {
        "1 change isn't".to_string()
    } else {
        format!("{failed} changes aren't")
    };
    format!("{what} synced yet; saved on this computer and will be retried")
}

/// What is stuck, why, and the way out: the first one is named, so that
/// fixing it brings up the next.
fn refused_words(refused: &[String]) -> String {
    let first = refused.first().map(String::as_str).unwrap_or_default();
    match refused.len() {
        1 => format!("Can't sync {first}. It is only on this computer: edit or delete it"),
        n => format!(
            "Can't sync {n} changes, first {first}. They are only on this computer: \
             edit or delete them"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::SyncStatus;
    use crate::core::account::AccountStanding;
    use crate::core::account::SessionLoss;
    use tempfile::TempDir;

    fn app() -> App {
        App::new(vec![], vec![], vec![], vec![], None)
    }

    #[tokio::test]
    async fn a_push_that_left_rows_behind_shows_until_a_pass_clears_them() {
        let tmp = TempDir::new().unwrap();
        let store = Arc::new(Mutex::new(Store::new_at(tmp.path().to_path_buf()).unwrap()));
        let mut app = app();
        let push = |synced, failed| SyncEvent::PushComplete {
            synced,
            failed,
            refused: vec![],
        };

        apply_sync_event(&mut app, Some(&store), push(2, 1)).await;
        assert_eq!(app.sync.status, SyncStatus::Failed);
        let words = app.undo.feedback.take().unwrap();
        assert!(words.starts_with("1 change isn't synced"), "{words}");

        // A reload doesn't hide it, and the words are not repeated.
        apply_sync_event(&mut app, Some(&store), SyncEvent::ServerDataUpdated).await;
        assert_eq!(app.sync.status, SyncStatus::Failed);
        apply_sync_event(&mut app, Some(&store), push(0, 2)).await;
        assert_eq!(app.undo.feedback, None);

        apply_sync_event(&mut app, Some(&store), push(2, 0)).await;
        assert_eq!(app.sync.status, SyncStatus::Synced);
    }

    #[tokio::test]
    async fn rows_a_lapsed_account_holds_do_not_replace_its_notice() {
        let mut app = app();
        app.sync.account = AccountStanding::ReadOnly { until: None };
        let held = SyncEvent::PushComplete {
            synced: 0,
            failed: 3,
            refused: vec![],
        };
        apply_sync_event(&mut app, None, held).await;
        assert_eq!(app.undo.feedback, None);
        assert_eq!(app.sync.status, SyncStatus::Failed);
    }

    #[tokio::test]
    async fn a_refused_tag_and_other_set_aside_changes_are_told_together() {
        let tmp = TempDir::new().unwrap();
        let store = Arc::new(Mutex::new(Store::new_at(tmp.path().to_path_buf()).unwrap()));
        let mut app = app();
        {
            let store = store.lock().await;
            store.note_refused_tag("Name taken".to_string());
            store.note_set_aside(1);
        }

        apply_sync_event(&mut app, Some(&store), SyncEvent::SetAside).await;

        let words = app.undo.feedback.clone().unwrap();
        for part in ["the tag: Name taken", "1 change", "set_aside.jsonl"] {
            assert!(words.contains(part), "{words}");
        }
        // A second signal has nothing to add.
        apply_sync_event(&mut app, Some(&store), SyncEvent::SetAside).await;
        assert_eq!(app.undo.feedback, Some(words));
    }

    #[tokio::test]
    async fn a_refused_change_says_which_why_and_what_to_do() {
        let mut app = app();
        let push = |failed, refused: &[&str]| SyncEvent::PushComplete {
            synced: 0,
            failed,
            refused: refused.iter().map(|r| (*r).to_string()).collect(),
        };

        apply_sync_event(&mut app, None, push(0, &["“Milk”: Title too long"])).await;
        let words = app.undo.feedback.take().unwrap();
        for part in ["“Milk”: Title too long", "edit or delete it"] {
            assert!(words.contains(part), "{words}");
        }
        assert!(!words.contains("retried"), "{words}");
        assert_eq!(app.sync.status, SyncStatus::Failed);

        apply_sync_event(&mut app, None, push(0, &["“Milk”: Title too long"])).await;
        assert_eq!(app.undo.feedback, None, "told once");

        apply_sync_event(&mut app, None, push(1, &["“Milk”: Too long", "“Tea”: No"])).await;
        let words = app.undo.feedback.take().unwrap();
        assert!(words.contains("2 changes, first “Milk”"), "{words}");
    }

    /// Both come out of one sync: the second must not hide the first.
    #[tokio::test]
    async fn set_aside_words_join_the_ones_about_the_push() {
        let tmp = TempDir::new().unwrap();
        let store = Arc::new(Mutex::new(Store::new_at(tmp.path().to_path_buf()).unwrap()));
        let mut app = app();
        let push = SyncEvent::PushComplete {
            synced: 0,
            failed: 2,
            refused: vec![],
        };
        apply_sync_event(&mut app, Some(&store), push).await;
        store.lock().await.note_set_aside(1);

        apply_sync_event(&mut app, Some(&store), SyncEvent::SetAside).await;

        let words = app.undo.feedback.unwrap();
        assert!(
            words.contains("1 change couldn't be synced") && words.contains("2 changes aren't")
        );
    }

    /// The status bar says so until the session is back, and the push that
    /// failed because of it adds nothing.
    #[tokio::test]
    async fn a_lost_session_shows_in_the_status_bar_until_it_is_back() {
        use ratatui::{Terminal, backend::TestBackend};
        let screen = |app: &mut App| {
            let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
            terminal.draw(|f| app.ui(f)).unwrap();
            let cells = terminal.backend().buffer().content().iter();
            let text: String = cells.map(|c| c.symbol()).collect();
            // The bar wraps in its narrow pane: compare word by word.
            text.split([' ', '│'])
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        let shows = |screen: &[String], words: &str| {
            words
                .split(' ')
                .all(|word| screen.iter().any(|s| s == word))
        };
        let words = SessionLoss::SignedOut.label();
        let mut app = app();
        assert!(!shows(&screen(&mut app), words));

        apply_sync_event(
            &mut app,
            None,
            SyncEvent::Session(Some(SessionLoss::SignedOut)),
        )
        .await;
        let push = SyncEvent::PushComplete {
            synced: 0,
            failed: 1,
            refused: vec![],
        };
        apply_sync_event(&mut app, None, push).await;
        assert_eq!(app.undo.feedback, None);
        assert!(shows(&screen(&mut app), words));
        // Words about something else don't push it out, nor the other way.
        let refused = refused_words(&["“Milk”: Title is too long".to_string()]);
        app.undo.feedback = Some(refused.clone());
        let both = screen(&mut app);
        assert!(shows(&both, words) && shows(&both, &refused), "{both:?}");
        app.undo.feedback = None;

        apply_sync_event(&mut app, None, SyncEvent::Session(None)).await;
        assert!(!shows(&screen(&mut app), words));
    }
}
