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
                app.undo.feedback = Some(notice);
            }
        }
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
        SyncEvent::PushComplete { synced, failed } => note_push(app, synced, failed),
    }
}

/// Show how a push pass went. The status keeps saying "Sync failed" while
/// rows are unsynced; the words appear once, when that starts. A lapsed
/// account has its own notice.
fn note_push(app: &mut App, synced: usize, failed: usize) {
    if failed > 0 {
        warn!("[event-loop] Push complete: {synced} synced, {failed} failed");
    } else {
        debug!("[event-loop] Push complete: {synced} synced");
    }
    if failed > 0 && app.sync.unsynced == 0 && app.sync.account.allows_writes() {
        let what = if failed == 1 {
            "1 change isn't".to_string()
        } else {
            format!("{failed} changes aren't")
        };
        app.undo.feedback = Some(format!(
            "{what} synced yet; saved on this computer and will be retried"
        ));
    }
    app.sync.unsynced = failed;
    app.sync.status = app.sync.settled_status();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::SyncStatus;
    use crate::core::account::AccountStanding;
    use tempfile::TempDir;

    fn app() -> App {
        App::new(vec![], vec![], vec![], vec![], None)
    }

    #[tokio::test]
    async fn a_push_that_left_rows_behind_shows_until_a_pass_clears_them() {
        let tmp = TempDir::new().unwrap();
        let store = Arc::new(Mutex::new(Store::new_at(tmp.path().to_path_buf()).unwrap()));
        let mut app = app();
        let push = |synced, failed| SyncEvent::PushComplete { synced, failed };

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
}
