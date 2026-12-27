//! Keeping the TUI alive while the dispatcher waits for a file transfer.
//!
//! Mutations run inside the event loop, one at a time. Most finish at once;
//! an upload or download can take minutes. [`wait_or_cancel`] runs one next to
//! a [`Foreground`], which keeps drawing and reads the keys that end it. Other
//! input is ignored meanwhile, so nothing piles up to be replayed afterwards.

use std::pin::pin;
use std::sync::Mutex;
use std::time::Duration;

use crate::app::App;

/// How often the screen is drawn and the keyboard read during a transfer.
const TICK: Duration = Duration::from_millis(100);

/// What the user wants to happen to the transfer that is running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wish {
    Continue,
    Cancel,
    /// Cancel it and leave the app.
    Quit,
}

/// The screen and keyboard, as far as a running transfer needs them.
pub(crate) trait Foreground {
    /// Draw once and take the input that has arrived. Must not block.
    fn tick(&mut self, app: &mut App) -> Wish;
}

/// Run `call` with `status` on the status line. `None`: the user cancelled
/// it, and `call` was dropped where it stood.
pub(super) async fn wait_or_cancel<T>(
    app: &mut App,
    ui: &mut dyn Foreground,
    status: &str,
    call: impl Future<Output = T>,
) -> Option<T> {
    let mut call = pin!(call);
    loop {
        tokio::select! {
            // A finished transfer wins over a cancel in the same tick.
            biased;
            done = &mut call => return Some(done),
            () = tokio::time::sleep(TICK) => {}
        }
        app.undo.feedback = Some(status.to_string());
        match ui.tick(app) {
            Wish::Continue => {}
            Wish::Cancel => return None,
            Wish::Quit => {
                app.loop_flags.should_quit = true;
                return None;
            }
        }
    }
}

static EXIT_NOTE: Mutex<Option<String>> = Mutex::new(None);

/// Keep `note` for the shell: the app is quitting, so its status line is not
/// going to be read.
pub(super) fn leave_exit_note(note: &str) {
    match EXIT_NOTE.lock() {
        Ok(mut slot) => *slot = Some(note.to_string()),
        Err(_) => log::warn!("Exit note lost, its lock is poisoned: {note}"),
    }
}

/// What to print once the terminal is back.
pub(crate) fn take_exit_note() -> Option<String> {
    match EXIT_NOTE.lock() {
        Ok(mut slot) => slot.take(),
        Err(_) => {
            log::warn!("The exit note can't be read: its lock is poisoned");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::dispatch::process_next_mutation_in;
    use super::super::{MutationHandler, StoreHandler};
    use super::*;
    use crate::api::test_server::{client_for, serve_nothing, serve_once};
    use crate::app::PendingMutation;
    use crate::core::attachments::AttachParent;
    use crate::models::{Attachment, Task};
    use crate::store::Store;
    use std::sync::Arc;

    /// Answers `wish` on the third tick and records the status line it drew.
    struct FakeUi {
        wish: Wish,
        drawn: Vec<String>,
    }

    impl FakeUi {
        const fn new(wish: Wish) -> Self {
            Self {
                wish,
                drawn: Vec::new(),
            }
        }
    }

    impl Foreground for FakeUi {
        fn tick(&mut self, app: &mut App) -> Wish {
            self.drawn
                .push(app.undo.feedback.clone().unwrap_or_default());
            if self.drawn.len() == 3 {
                self.wish
            } else {
                Wish::Continue
            }
        }
    }

    struct Fixture {
        app: App,
        handler: StoreHandler,
        dir: tempfile::TempDir,
        _tokens: tempfile::TempDir,
        _rx: tokio::sync::mpsc::Receiver<crate::sync::SyncCommand>,
    }

    fn fixture(base: String) -> Fixture {
        let task = Task {
            id: "t1".to_string(),
            title: "Task".to_string(),
            is_in_inbox: true,
            ..Default::default()
        };
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("report.pdf"), b"pdf").unwrap();
        let store = Store::new_at(dir.path().join("store")).unwrap();
        store.merge_snapshot(vec![task.clone()]).unwrap();
        let (client, tokens) = client_for(base);
        let (sync_cmd_tx, rx) = tokio::sync::mpsc::channel(8);
        Fixture {
            app: App::new(vec![], vec![], vec![task], vec![], None),
            handler: StoreHandler {
                store: Arc::new(tokio::sync::Mutex::new(store)),
                sync_cmd_tx,
                client: Some(client),
            },
            dir,
            _tokens: tokens,
            _rx: rx,
        }
    }

    impl Fixture {
        fn queue_upload(&mut self) {
            self.app.enqueue_mutation(PendingMutation::UploadAttachment(
                AttachParent::Task("t1".to_string()),
                self.dir.path().join("report.pdf"),
            ));
        }

        async fn stored(&self) -> Task {
            let store = self.handler.store.lock().await;
            store.load_workspace().unwrap().tasks.remove(0)
        }
    }

    /// Bounded, so a transfer that ignores its cancel fails the test.
    async fn step(app: &mut App, handler: &dyn MutationHandler, ui: &mut FakeUi) {
        let step = process_next_mutation_in(app, handler, ui);
        tokio::time::timeout(Duration::from_secs(20), step)
            .await
            .expect("the transfer must end when it is cancelled");
    }

    #[tokio::test]
    async fn a_stalled_upload_keeps_drawing_and_can_be_cancelled() {
        let (base, _server) = serve_nothing().await;
        let mut f = fixture(base);
        f.queue_upload();
        f.app
            .enqueue_mutation(PendingMutation::ToggleFlag("t1".to_string()));
        let mut ui = FakeUi::new(Wish::Cancel);

        step(&mut f.app, &f.handler, &mut ui).await;

        assert_eq!(ui.drawn, vec!["Uploading (Esc cancels): report.pdf"; 3]);
        assert_eq!(
            f.app.undo.feedback.as_deref(),
            Some("Cancelled; may have arrived: report.pdf")
        );
        assert!(!f.app.loop_flags.should_quit);
        assert!(f.app.data.tasks[0].attachments.is_empty());
        assert!(f.stored().await.attachments.is_empty());

        // The queue goes on where it was.
        step(&mut f.app, &f.handler, &mut ui).await;
        assert!(f.app.data.tasks[0].is_flagged);
        assert!(!f.app.has_pending_mutations());
    }

    #[tokio::test]
    async fn quitting_during_an_upload_cancels_it_and_leaves_a_note() {
        let (base, _server) = serve_nothing().await;
        let mut f = fixture(base);
        f.queue_upload();

        step(&mut f.app, &f.handler, &mut FakeUi::new(Wish::Quit)).await;

        assert!(f.app.loop_flags.should_quit);
        assert!(!f.app.has_pending_mutations(), "nothing holds the quit up");
        let note = take_exit_note().unwrap();
        assert!(note.contains("may still have arrived"), "{note}");
        assert_eq!(take_exit_note(), None, "printed once");
    }

    #[tokio::test]
    async fn an_upload_that_finishes_is_cached_as_before() {
        let (base, _server) =
            serve_once("201 Created", r#"{"id":"a1","filename":"report.pdf"}"#).await;
        let mut f = fixture(base);
        f.queue_upload();

        step(&mut f.app, &f.handler, &mut FakeUi::new(Wish::Continue)).await;

        assert_eq!(f.app.data.tasks[0].attachments[0].id, "a1");
        assert_eq!(f.stored().await.attachments[0].id, "a1");
        let said = f.app.undo.feedback.clone().unwrap();
        assert!(!said.contains("Uploading"), "{said}");
    }

    #[tokio::test]
    async fn a_stalled_download_can_be_cancelled() {
        let (base, _server) = serve_nothing().await;
        let mut f = fixture(base);
        let attachment: Attachment =
            serde_json::from_str(r#"{"id":"a1","filename":"notes.md"}"#).unwrap();
        f.app.enqueue_mutation(PendingMutation::OpenAttachment(
            AttachParent::Task("t1".to_string()),
            attachment,
        ));
        let mut ui = FakeUi::new(Wish::Cancel);

        // The first step only announces it.
        step(&mut f.app, &f.handler, &mut ui).await;
        step(&mut f.app, &f.handler, &mut ui).await;

        assert_eq!(ui.drawn, vec!["Opening (Esc cancels): notes.md"; 3]);
        assert_eq!(f.app.undo.feedback.as_deref(), Some("Download cancelled"));
        assert!(!f.app.has_pending_mutations());
    }
}
