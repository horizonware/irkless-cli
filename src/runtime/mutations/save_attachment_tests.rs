use std::path::Path;

use tempfile::TempDir;

use super::super::dispatch::process_next_mutation_in;
use super::super::foreground::Wish;
use super::super::store_handler::handler_tests::harness;
use super::super::{MockHandler, StoreHandler};
use super::*;
use crate::api::test_server::{client_for, serve_nothing, serve_once};
use crate::app::PendingMutation;

struct Keys(Vec<Wish>);

impl Foreground for Keys {
    fn tick(&mut self, _: &mut App) -> Wish {
        self.0.pop().unwrap_or(Wish::Continue)
    }
}

fn attachment() -> Attachment {
    serde_json::from_str(r#"{"id":"a1","filename":"run.sh"}"#).unwrap()
}

/// Queue a save of `attachment()` as `target` and run it. `wishes`: last first.
async fn run(app: &mut App, handler: &dyn MutationHandler, target: &Path, wishes: &[Wish]) {
    app.enqueue_mutation(PendingMutation::SaveAttachment(
        AttachParent::Task("t1".to_string()),
        attachment(),
        target.to_path_buf(),
    ));
    let mut ui = Keys(wishes.to_vec());
    let step = process_next_mutation_in(app, handler, &mut ui);
    let limit = std::time::Duration::from_secs(20);
    tokio::time::timeout(limit, step)
        .await
        .expect("it must end");
}

fn count(dir: &TempDir) -> usize {
    std::fs::read_dir(dir.path()).unwrap().count()
}

fn said(app: &App) -> &str {
    app.undo.feedback.as_deref().unwrap_or_default()
}

async fn online(status: &'static str, body: &'static str) -> (StoreHandler, App, Kept) {
    let (mut handler, app, tmp, rx) = harness();
    let (url, _server) = serve_once(status, body).await;
    let (client, tokens) = client_for(url);
    handler.client = Some(client.into());
    (handler, app, (tmp, tokens, Box::new(rx)))
}

/// Folders and channels that must outlive the test.
type Kept = (TempDir, TempDir, Box<dyn std::any::Any>);

#[tokio::test]
async fn a_download_lands_in_the_folder_and_says_where() {
    let (handler, mut app, _kept) = online("200 OK", "#!/bin/sh").await;
    let dir = TempDir::new().unwrap();
    let target = dir.path().join("run.sh");
    run(&mut app, &handler, &target, &[]).await;

    assert_eq!(std::fs::read(&target).unwrap(), b"#!/bin/sh");
    assert_eq!(count(&dir), 1, "no temp file stays");
    assert!(said(&app).starts_with("Saved: "), "{}", said(&app));
    assert!(said(&app).ends_with("/run.sh"));
}

#[tokio::test]
async fn a_file_that_appeared_meanwhile_is_kept() {
    let (handler, mut app, _kept) = online("200 OK", "new").await;
    let dir = TempDir::new().unwrap();
    let target = dir.path().join("run.sh");
    std::fs::write(&target, "old").unwrap();
    run(&mut app, &handler, &target, &[]).await;

    assert_eq!(std::fs::read(&target).unwrap(), b"old");
    assert_eq!(
        std::fs::read(dir.path().join("run (2).sh")).unwrap(),
        b"new"
    );
    assert!(said(&app).ends_with("/run (2).sh"), "{}", said(&app));
}

#[tokio::test]
async fn a_refusal_or_a_missing_file_saves_nothing() {
    for (status, words) in [
        ("500 Internal Server Error", "Not saved: "),
        ("404 Not Found", "run.sh"),
    ] {
        let (handler, mut app, _kept) = online(status, "{}").await;
        let dir = TempDir::new().unwrap();
        run(&mut app, &handler, &dir.path().join("run.sh"), &[]).await;
        assert_eq!(count(&dir), 0);
        assert!(said(&app).contains(words), "{}", said(&app));
    }
}

#[tokio::test]
async fn esc_cancels_and_quitting_twice_says_so_in_the_shell() {
    for (wishes, quits) in [
        (&[Wish::Cancel][..], false),
        (&[Wish::Quit, Wish::Quit], true),
    ] {
        let (mut handler, mut app, _tmp, _rx) = harness();
        let (url, _server) = serve_nothing().await;
        let (client, _tokens) = client_for(url);
        handler.client = Some(client.into());
        let dir = TempDir::new().unwrap();
        run(&mut app, &handler, &dir.path().join("run.sh"), wishes).await;
        assert_eq!(count(&dir), 0);
        assert_eq!(said(&app), "Cancelled; not saved: run.sh");
        assert_eq!(app.loop_flags.should_quit, quits);
        assert_eq!(app.attach.exit_notes.len(), usize::from(quits));
    }
}

/// Quitting right after `Enter`: the save still runs, unlike an open.
#[tokio::test]
async fn a_queued_save_survives_quitting() {
    let (handler, mut app, _kept) = online("200 OK", "x").await;
    let dir = TempDir::new().unwrap();
    let target = dir.path().join("run.sh");
    app.enqueue_mutation(PendingMutation::FetchTemplateOf("t1".to_string()));
    app.loop_flags.should_quit = true;
    app.enqueue_mutation(PendingMutation::SaveAttachment(
        AttachParent::Task("t1".to_string()),
        attachment(),
        target.clone(),
    ));
    app.drop_queued_reads();
    process_next_mutation_in(&mut app, &handler, &mut Keys(vec![])).await;
    assert!(target.exists());
    assert!(app.attach.exit_notes[0].starts_with("Saved: "));
}

#[tokio::test]
async fn without_a_server_only_a_cached_file_is_saved() {
    let (_, mut app, _tmp, _rx) = harness();
    let dir = TempDir::new().unwrap();
    let target = dir.path().join("run.sh");
    run(&mut app, &MockHandler, &target, &[]).await;
    assert!(said(&app).contains("needs a connection"), "{}", said(&app));
    assert_eq!(count(&dir), 0);

    app.image_preview.cache.insert(
        crate::app::attachments::preview_cache_key("a1"),
        b"cached".to_vec(),
    );
    run(&mut app, &MockHandler, &target, &[]).await;
    assert_eq!(std::fs::read(&target).unwrap(), b"cached");
}

/// Lets the write begin with the first tick, then presses `Esc`: once the file
/// is there, or before it can be.
struct LateEsc {
    write: Option<std::sync::mpsc::Sender<()>>,
    lands: Option<std::path::PathBuf>,
}

impl Foreground for LateEsc {
    fn tick(&mut self, _: &mut App) -> Wish {
        let Some(write) = self.write.take() else {
            return Wish::Continue;
        };
        if let Some(target) = &self.lands {
            write.send(()).unwrap();
            for _ in 0..2_000 {
                if target.exists() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        } else {
            // Released only after the cancel has taken effect.
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(300));
                let _ = write.send(());
            });
        }
        Wish::Cancel
    }
}

#[test]
fn esc_during_the_write_reports_what_became_of_the_file() {
    for lands in [true, false] {
        // One thread for files, busy until the first tick.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            let (_, mut app, _tmp, _rx) = harness();
            let dir = TempDir::new().unwrap();
            let target = dir.path().join("run.sh");
            app.image_preview.cache.insert(
                crate::app::attachments::preview_cache_key("a1"),
                b"cached".to_vec(),
            );
            let (write, ready) = std::sync::mpsc::channel();
            tokio::task::spawn_blocking(move || ready.recv());
            app.enqueue_mutation(PendingMutation::SaveAttachment(
                AttachParent::Task("t1".to_string()),
                attachment(),
                target.clone(),
            ));
            let mut ui = LateEsc {
                write: Some(write),
                lands: lands.then(|| target.clone()),
            };
            process_next_mutation_in(&mut app, &MockHandler, &mut ui).await;

            assert_eq!(target.exists(), lands);
            let expected = if lands {
                "Saved: "
            } else {
                "Cancelled; not saved: run.sh"
            };
            assert!(said(&app).starts_with(expected), "{}", said(&app));
            assert_eq!(count(&dir), usize::from(lands), "no temp file stays");
        });
    }
}

/// Another account signed in on the profile: only what is here already can
/// still be saved. A download would need the sign-in that was replaced.
#[tokio::test]
async fn a_stopped_window_saves_and_opens_only_what_it_has() {
    use crate::core::account::SessionLoss;
    let (handler, mut app, _kept) = online("200 OK", "from the server").await;
    let dir = TempDir::new().unwrap();
    let target = dir.path().join("run.sh");
    app.sync.note_session(Some(SessionLoss::OtherAccount));

    run(&mut app, &handler, &target, &[]).await;
    assert!(said(&app).starts_with("Can't download"), "{}", said(&app));
    assert!(said(&app).contains("another account"), "{}", said(&app));
    assert_eq!((count(&dir), app.attach.exit_notes.len()), (0, 0));

    app.undo.feedback = None;
    let parent = AttachParent::Task("t1".to_string());
    app.enqueue_mutation(PendingMutation::OpenAttachment(parent, attachment()));
    process_next_mutation_in(&mut app, &handler, &mut Keys(vec![])).await;
    assert!(said(&app).starts_with("Can't download"), "{}", said(&app));
    assert!(!app.has_pending_mutations());

    let key = crate::app::attachments::preview_cache_key("a1");
    app.image_preview.cache.insert(key, b"cached".to_vec());
    run(&mut app, &handler, &target, &[]).await;
    assert_eq!(std::fs::read(&target).unwrap(), b"cached");

    // Quitting: the shell says it, since nobody reads the status line.
    app.image_preview.cache = Default::default();
    app.loop_flags.should_quit = true;
    run(&mut app, &handler, &dir.path().join("b.sh"), &[]).await;
    assert!(app.attach.exit_notes[0].starts_with("Can't download"));
}
