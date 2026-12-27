//! Another account signed in on this profile while the window was open.

use super::handler_tests::{harness, store_task};
use super::*;
use crate::app::{App, PendingMutation};
use crate::core::account::SessionLoss;
use crate::runtime::mutations::process_next_mutation;

fn name_owner(dir: &std::path::Path, owner: &str) {
    let state = serde_json::json!({"owner": owner});
    std::fs::write(dir.join("sync_state.json"), state.to_string()).unwrap();
}

/// `harness`, with the store opened for `ann`.
fn anns_window() -> (StoreHandler, App, tempfile::TempDir) {
    let (mut h, mut app, tmp, _rx) = harness();
    name_owner(tmp.path(), "ann");
    let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
    app.sync.store_guard = Some(store.guard().clone());
    h.store = Arc::new(Mutex::new(store));
    (h, app, tmp)
}

async fn flag(h: &StoreHandler, app: &mut App) -> String {
    app.undo.feedback = None;
    app.enqueue_mutation(PendingMutation::ToggleFlag("t1".to_string()));
    assert!(process_next_mutation(app, h).await);
    app.undo.feedback.clone().unwrap_or_default()
}

#[tokio::test]
async fn a_window_whose_data_is_anothers_writes_nothing_and_keeps_its_screen() {
    let (h, mut app, tmp) = anns_window();
    name_owner(tmp.path(), "bob");
    let files = |name: &str| std::fs::read_to_string(tmp.path().join(name)).ok();
    let before = files("tasks.json");

    let words = flag(&h, &mut app).await;

    assert!(words.contains("Not saved"), "{words}");
    assert_eq!(app.sync.session_loss, Some(SessionLoss::OtherAccount));
    assert!(!app.has_pending_mutations(), "quitting isn't held up");
    assert!(!app.data.tasks[0].is_flagged);
    assert_eq!(app.data.tasks[0].title, "Original");
    app.save_workspace();
    app.save_config();
    assert_eq!(files("tasks.json"), before);
    assert_eq!(
        (files("workspace.json"), files("config.json")),
        (None, None)
    );

    // For as long as the window is open, whatever happens to the sign-in.
    app.sync.note_session(None);
    name_owner(tmp.path(), "ann");
    assert!(flag(&h, &mut app).await.contains("Not saved"));
    assert_eq!(files("tasks.json"), before);
}

/// The sign-in changed, the data hasn't yet.
#[tokio::test]
async fn a_window_signed_out_by_another_account_writes_nothing() {
    let (h, mut app, _tmp) = anns_window();
    app.sync.note_session(Some(SessionLoss::OtherAccount));
    assert!(flag(&h, &mut app).await.contains("Not saved"));
    let store = Store::new_at(_tmp.path().to_path_buf()).unwrap();
    assert!(!store.load_workspace().unwrap().tasks[0].is_flagged);
}

#[tokio::test]
async fn a_lost_sign_in_to_the_same_account_does_not_stop_local_work() {
    let (h, mut app, _tmp) = anns_window();
    app.sync.note_session(Some(SessionLoss::SignedOut));
    assert!(!flag(&h, &mut app).await.contains("Not saved"));
    assert!(store_task(&h).unwrap().is_flagged);
}

/// A read, but it ends in an open form.
#[tokio::test]
async fn a_stopped_window_does_not_fetch_a_template_to_edit() {
    let (h, mut app, tmp) = anns_window();
    name_owner(tmp.path(), "bob");
    app.enqueue_mutation(PendingMutation::FetchTemplateOf("t1".to_string()));
    assert!(process_next_mutation(&mut app, &h).await);
    assert!(app.undo.feedback.unwrap().contains("Not saved"));
}
