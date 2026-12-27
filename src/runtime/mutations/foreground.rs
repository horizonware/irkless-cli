//! Keeping the TUI alive while the dispatcher waits for a file transfer.
//!
//! Mutations run inside the event loop, one at a time. Most finish at once;
//! an upload or download can take minutes. [`wait_or_cancel`] runs one next to
//! a [`Foreground`], which keeps drawing and reads the keys that end it. Other
//! input is ignored meanwhile, so nothing piles up to be replayed afterwards.

use std::future::poll_fn;
use std::pin::pin;
use std::sync::Mutex;
use std::task::Poll;
use std::time::Duration;

use crate::api::Client;
use crate::app::App;
use crate::core::sanitize::sanitize_line;

/// How often the screen is drawn and the keyboard read during a transfer.
const TICK: Duration = Duration::from_millis(100);

/// What the user wants to happen to the transfer that is running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wish {
    Continue,
    /// Cancel it and stay in the app.
    Cancel,
    /// Leave the app: see [`Transfer::finishing`].
    Quit,
}

/// The screen and keyboard, as far as a running transfer needs them.
pub(crate) trait Foreground {
    /// Draw once and take the input that has arrived. Must not block.
    fn tick(&mut self, app: &mut App) -> Wish;
}

/// How a transfer shows itself and what quitting does to it.
pub(super) struct Transfer<'a> {
    /// The status line while it runs.
    pub(super) status: &'a str,
    /// The status line once the user has asked to quit: the transfer finishes
    /// first, and asking again cancels it. `None`: quitting cancels at once.
    pub(super) finishing: Option<&'a str>,
    /// The client it goes through.
    pub(super) client: Option<&'a Client>,
}

/// Run `call` as `transfer` describes. `None`: it was cancelled, and `call`
/// was dropped where it stood. `should_quit` then says whether the app is
/// leaving too. A token refresh the transfer needed is never cut short: the
/// cancel takes effect as soon as it has been saved.
pub(super) async fn wait_or_cancel<T>(
    app: &mut App,
    ui: &mut dyn Foreground,
    transfer: Transfer<'_>,
    call: impl Future<Output = T>,
) -> Option<T> {
    let mut call = pin!(call);
    let refreshing = || transfer.client.is_some_and(Client::is_refreshing);
    let mut cancelled = false;
    loop {
        // Looked at after every poll, so a cancelled transfer goes no further
        // than the refresh.
        let step = poll_fn(|cx| match call.as_mut().poll(cx) {
            Poll::Ready(done) => Poll::Ready(Some(done)),
            Poll::Pending if cancelled && !refreshing() => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        });
        tokio::select! {
            // A finished transfer wins over a cancel in the same tick.
            biased;
            ended = step => return ended,
            () = tokio::time::sleep(TICK) => {}
        }
        let status = match transfer.finishing {
            _ if cancelled => "Cancelling…",
            Some(finishing) if app.loop_flags.should_quit => finishing,
            _ => transfer.status,
        };
        app.undo.feedback = Some(status.to_string());
        match ui.tick(app) {
            Wish::Continue => {}
            Wish::Cancel => {
                app.loop_flags.should_quit = false;
                app.attach.exit_notes.clear();
                cancelled = true;
            }
            Wish::Quit => {
                let again = app.loop_flags.should_quit;
                app.loop_flags.should_quit = true;
                cancelled |= again || transfer.finishing.is_none();
            }
        }
        if cancelled && !refreshing() {
            return None;
        }
    }
}

static EXIT_NOTE: Mutex<Option<String>> = Mutex::new(None);

/// One printable line per note: they name files and quote the server.
fn exit_text(notes: &[String]) -> String {
    let lines: Vec<String> = notes.iter().map(|note| sanitize_line(note)).collect();
    lines.join("\n")
}

/// Hand what the app wants to say after it closed to the shell.
pub(crate) fn leave_exit_note(app: &mut App) {
    if app.attach.exit_notes.is_empty() {
        return;
    }
    let note = exit_text(&std::mem::take(&mut app.attach.exit_notes));
    match EXIT_NOTE.lock() {
        Ok(mut slot) => *slot = Some(note),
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
    use crate::api::test_server::{client_for, serve_nothing, serve_once, serve_status_after};
    use crate::api::token_store::{AuthSession, TokenStore};
    use crate::app::PendingMutation;
    use crate::core::attachments::AttachParent;
    use crate::environment::Environment;
    use crate::models::{Attachment, Task};
    use crate::store::Store;
    use std::sync::Arc;

    /// Answers with `wishes`, one per tick from the third on, and records the
    /// status line it drew.
    struct FakeUi {
        wishes: Vec<Wish>,
        drawn: Vec<String>,
    }

    impl FakeUi {
        fn new(wishes: &[Wish]) -> Self {
            Self {
                wishes: [&[Wish::Continue; 2], wishes].concat(),
                drawn: Vec::new(),
            }
        }
    }

    impl Foreground for FakeUi {
        fn tick(&mut self, app: &mut App) -> Wish {
            self.drawn
                .push(app.undo.feedback.clone().unwrap_or_default());
            let wish = self.wishes.get(self.drawn.len() - 1);
            wish.copied().unwrap_or(Wish::Continue)
        }
    }

    const FINISHING: &str = "Finishing upload, then quitting. Esc cancels, q quits now";

    struct Fixture {
        app: App,
        handler: StoreHandler,
        dir: tempfile::TempDir,
        tokens: tempfile::TempDir,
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
        for name in ["report.pdf", "second.pdf"] {
            std::fs::write(dir.path().join(name), b"pdf").unwrap();
        }
        let store = Store::new_at(dir.path().join("store")).unwrap();
        store.merge_snapshot(vec![task.clone()]).unwrap();
        let (client, tokens) = client_for(base);
        let (sync_cmd_tx, rx) = tokio::sync::mpsc::channel(8);
        Fixture {
            app: App::new(vec![], vec![], vec![task], vec![], None),
            handler: StoreHandler {
                store: Arc::new(tokio::sync::Mutex::new(store)),
                sync_cmd_tx,
                client: Some(Arc::new(client)),
            },
            dir,
            tokens,
            _rx: rx,
        }
    }

    impl Fixture {
        fn queue_upload(&mut self, name: &str) {
            self.app.enqueue_mutation(PendingMutation::UploadAttachment(
                AttachParent::Task("t1".to_string()),
                self.dir.path().join(name),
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
        f.queue_upload("report.pdf");
        f.app
            .enqueue_mutation(PendingMutation::ToggleFlag("t1".to_string()));
        let mut ui = FakeUi::new(&[Wish::Cancel]);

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
    async fn quitting_lets_the_upload_finish_first() {
        let (base, received, answer) =
            serve_status_after("201 Created", r#"{"id":"a1","filename":"report.pdf"}"#).await;
        let mut f = fixture(base);
        f.queue_upload("report.pdf");
        let mut ui = FakeUi::new(&[Wish::Quit]);

        let ((), ()) = tokio::join!(step(&mut f.app, &f.handler, &mut ui), async {
            received.await.unwrap();
            tokio::time::sleep(TICK * 8).await;
            answer.send(()).unwrap();
        });

        assert_eq!(ui.drawn[2], "Uploading (Esc cancels): report.pdf");
        assert_eq!(ui.drawn[3], FINISHING);
        assert!(f.app.loop_flags.should_quit);
        assert_eq!(f.stored().await.attachments[0].id, "a1");
        assert!(f.app.attach.exit_notes.is_empty());
    }

    #[tokio::test]
    async fn an_upload_that_fails_while_quitting_is_named_in_the_shell() {
        let (base, _received, answer) =
            serve_status_after("422 Unprocessable Entity", r#"{"message":"Too big"}"#).await;
        answer.send(()).unwrap();
        let mut f = fixture(base);
        f.queue_upload("report.pdf");
        f.app.loop_flags.should_quit = true;

        step(&mut f.app, &f.handler, &mut FakeUi::new(&[])).await;

        assert_eq!(
            f.app.attach.exit_notes,
            ["Not attached: report.pdf: Too big"]
        );
    }

    #[tokio::test]
    async fn quitting_twice_gives_up_on_every_queued_upload_and_names_them() {
        let (base, _server) = serve_nothing().await;
        let mut f = fixture(base);
        f.queue_upload("report.pdf");
        f.queue_upload("second.pdf");
        f.app
            .enqueue_mutation(PendingMutation::ToggleFlag("t1".to_string()));

        let mut ui = FakeUi::new(&[Wish::Quit, Wish::Quit]);
        step(&mut f.app, &f.handler, &mut ui).await;

        assert!(f.app.loop_flags.should_quit);
        assert_eq!(
            f.app.attach.exit_notes,
            [
                "Upload cancelled; the file may still have arrived: report.pdf",
                "Not uploaded: second.pdf"
            ]
        );
        // Changes that aren't uploads are still written before the exit.
        step(&mut f.app, &f.handler, &mut ui).await;
        assert!(f.app.data.tasks[0].is_flagged);
        assert!(!f.app.has_pending_mutations());

        leave_exit_note(&mut f.app);
        let note = take_exit_note().unwrap();
        assert!(
            note.contains("report.pdf\nNot uploaded: second.pdf"),
            "{note}"
        );
        assert_eq!(take_exit_note(), None, "printed once");
    }

    #[test]
    fn exit_notes_are_printed_one_safe_line_each() {
        let notes = [
            "Not attached: a\u{1b}[2J.pdf\nforged",
            "Not uploaded: b.pdf",
        ];
        assert_eq!(
            exit_text(&notes.map(String::from)),
            "Not attached: a.pdf forged\nNot uploaded: b.pdf"
        );
    }

    #[tokio::test]
    async fn cancelling_also_drops_the_pending_quit() {
        let (base, _server) = serve_nothing().await;
        let mut f = fixture(base);
        f.queue_upload("report.pdf");
        f.queue_upload("second.pdf");

        let mut ui = FakeUi::new(&[Wish::Quit, Wish::Cancel]);
        step(&mut f.app, &f.handler, &mut ui).await;

        assert!(!f.app.loop_flags.should_quit);
        assert!(f.app.attach.exit_notes.is_empty());
        assert!(f.app.has_pending_mutations(), "the second upload goes on");
    }

    /// The server has spent the old refresh token by the time the user
    /// cancels; the new one must still be saved, and nothing is uploaded.
    #[tokio::test]
    async fn cancelling_during_a_token_refresh_still_saves_the_new_token() {
        let (base, received, answer) = serve_status_after(
            "200 OK",
            r#"{"access_token":"a2","id_token":"i2","refresh_token":"second","expires_in":3600}"#,
        )
        .await;
        let mut f = fixture(base);
        let store = TokenStore::at(f.tokens.path().to_path_buf());
        let due = AuthSession {
            email: "me@example.com".to_string(),
            access_token: "a1".to_string(),
            id_token: Some("i1".to_string()),
            refresh_token: Some("first".to_string()),
            expires_at: 0,
        };
        store.save_auth_session(&Environment::Qa, &due).unwrap();
        crate::api::token_store::load_client_auth(
            f.handler.client.as_ref().unwrap(),
            &Environment::Qa,
        )
        .unwrap();
        f.queue_upload("report.pdf");
        let mut ui = FakeUi::new(&[Wish::Cancel]);

        let ((), ()) = tokio::join!(step(&mut f.app, &f.handler, &mut ui), async {
            received.await.unwrap();
            tokio::time::sleep(TICK * 8).await;
            answer.send(()).unwrap();
        });

        assert_eq!(ui.drawn[3], "Cancelling…", "still drawing meanwhile");
        let saved = store.load_auth_session(&Environment::Qa).unwrap().unwrap();
        assert_eq!(saved.refresh_token.as_deref(), Some("second"));
        let said = f.app.undo.feedback.clone().unwrap();
        assert!(said.starts_with("Cancelled"), "{said}");
        assert!(f.app.data.tasks[0].attachments.is_empty());
    }

    #[tokio::test]
    async fn an_upload_that_finishes_is_cached_as_before() {
        let (base, _server) =
            serve_once("201 Created", r#"{"id":"a1","filename":"report.pdf"}"#).await;
        let mut f = fixture(base);
        f.queue_upload("report.pdf");

        step(&mut f.app, &f.handler, &mut FakeUi::new(&[Wish::Continue])).await;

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
        let mut ui = FakeUi::new(&[Wish::Cancel]);

        // The first step only announces it.
        step(&mut f.app, &f.handler, &mut ui).await;
        step(&mut f.app, &f.handler, &mut ui).await;

        assert_eq!(ui.drawn, vec!["Opening (Esc cancels): notes.md"; 3]);
        assert_eq!(f.app.undo.feedback.as_deref(), Some("Download cancelled"));
        assert!(!f.app.has_pending_mutations());
    }
}
