//! The window goes on while another process has the data files locked.

use std::io::Write;
use std::sync::{Mutex as StdMutex, mpsc as std_mpsc};
use std::time::{Duration, Instant};

use ratatui::layout::Rect;
use ratatui::{TerminalOptions, Viewport};
use tempfile::TempDir;

use super::*;
use crate::file_lock::FileLock;
use crate::models::Task;
use crate::runtime::StoreHandler;

/// What the terminal was sent.
#[derive(Clone, Default)]
struct Sent(Arc<StdMutex<Vec<u8>>>);

impl Write for Sent {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Sent {
    /// How much was drawn since the last call.
    fn take(&self) -> usize {
        std::mem::take(&mut *self.0.lock().unwrap()).len()
    }
}

#[tokio::test]
async fn a_window_draws_and_answers_while_another_process_has_the_files() {
    let dir = TempDir::new().unwrap();
    let task = Task {
        id: "t1".into(),
        title: "Original".into(),
        is_in_inbox: true,
        ..Task::default()
    };
    let store = Store::new_at(dir.path().into()).unwrap();
    store.merge_snapshot(vec![task.clone()]).unwrap();
    let store = Arc::new(Mutex::new(store));
    let (sync_cmd_tx, _sync_cmd_rx) = mpsc::channel(16);
    let handler = StoreHandler {
        store: store.clone(),
        sync_cmd_tx,
        client: None,
    };
    let mut app = App::new(vec![], vec![], vec![task], vec![], Some(dir.path().into()));
    app.goto_gtd_view(&crate::app::SidebarItem::Inbox);
    app.selected_column = 1;
    app.task_list.state.select(Some(0));

    // Another thread is turned away like another process.
    let (held, is_held) = std_mpsc::channel();
    let (release, released) = std_mpsc::channel::<()>();
    let path = dir.path().to_path_buf();
    let other = std::thread::spawn(move || {
        let _held = FileLock::of_data(&path).hold().unwrap();
        held.send(()).unwrap();
        // Lets go by itself in the end, so a window that waits fails the test
        // and doesn't hang it.
        let _ = released.recv_timeout(Duration::from_secs(10));
    });
    is_held.recv().unwrap();

    // Everything that reads or writes the files is due: a sync event, a
    // reload, a change to a task (`f`), and at last quitting.
    let (event_tx, event_rx) = mpsc::channel(4);
    event_tx
        .try_send(sync::SyncEvent::ServerDataUpdated)
        .unwrap();
    app.reorder.server_reload_pending = true;

    // The help opens and closes a few times: each time the window is asked for
    // a key, the last one is on screen.
    let sent = Sent::default();
    let drawn = sent.clone();
    let slowest = Arc::new(StdMutex::new(Duration::ZERO));
    let slowest_seen = slowest.clone();
    let mut keys = "f??????".chars();
    let mut last = Instant::now();
    let mut release = Some(release);
    let mut input = Input::from(move |_| {
        let now = Instant::now();
        if release.is_some() {
            assert!(drawn.take() > 0, "nothing was drawn");
            let mut slowest = slowest_seen.lock().unwrap();
            *slowest = (*slowest).max(now - last);
            last = now;
        }
        let key = keys.next().unwrap_or_else(|| {
            drop(release.take());
            'q'
        });
        Ok(Some(Event::Key(KeyCode::Char(key).into())))
    });
    let options = TerminalOptions {
        viewport: Viewport::Fixed(Rect::new(0, 0, 120, 40)),
    };
    let mut terminal = Terminal::with_options(CrosstermBackend::new(sent), options).unwrap();
    let files = Some(store.clone());
    let looped = run_event_loop(
        &mut app,
        &mut terminal,
        &mut input,
        &handler,
        Some(event_rx),
        files,
    );
    looped.await.unwrap();
    other.join().unwrap();

    let slowest = *slowest.lock().unwrap();
    assert!(slowest < Duration::from_secs(1), "{slowest:?} for a key");
    let stored = store.lock().await.load_workspace().unwrap().tasks;
    assert!(stored[0].is_flagged, "saved once the files were free");
}
