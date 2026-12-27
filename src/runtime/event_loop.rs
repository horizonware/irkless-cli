//! Terminal setup and the shared TUI event loop.

use anyhow::Result;
use log::{debug, error, warn};
use ratatui::crossterm::{
    event::{
        DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, KeyboardEnhancementFlags,
        ModifierKeyCode, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    execute,
    terminal::{
        EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
        supports_keyboard_enhancement,
    },
};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::io::{self, IsTerminal};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Once, OnceLock};
use std::thread::ThreadId;
use tokio::sync::{Mutex, mpsc};

use super::input::Input;
use super::mutations::{
    MutationHandler, leave_exit_note, process_next_mutation_in, take_exit_note,
};
use super::screen::{Screen, cell_pixels, detect_images, image_protocol, take_down_image};
use super::transfer_ui::{TransferUi, TypedAhead};
use crate::app::{App, DECODE_THREAD, PendingMutation, SyncStatus};
use crate::core::keymap::Mod as KeyMod;
use crate::graphics::detect::KeyboardProbe;
use crate::store::Store;
use crate::sync;

/// Unified TUI event loop shared by API, store, and mock modes. However it
/// ends, a token refresh a preview still needs is saved first.
pub(crate) async fn run_event_loop<W: io::Write>(
    app: &mut App,
    terminal: &mut Terminal<CrosstermBackend<W>>,
    input: &mut Input,
    handler: &dyn MutationHandler,
    sync_event_rx: Option<mpsc::Receiver<sync::SyncEvent>>,
    store: Option<Arc<Mutex<Store>>>,
) -> Result<()> {
    let result = run_until_quit(app, terminal, input, handler, sync_event_rx, store).await;
    wind_down(app, handler).await;
    result
}

/// Stop what runs in the background. A stopped download may still be saving a
/// new sign-in, which must not be lost.
async fn wind_down(app: &mut App, handler: &dyn MutationHandler) {
    app.stop_image_preview();
    if let Some(client) = handler.image_client() {
        client.refresh_finished().await;
    }
}

/// Waits for input inline, so sync events are checked each cycle.
async fn run_until_quit<W: io::Write>(
    app: &mut App,
    terminal: &mut Terminal<CrosstermBackend<W>>,
    input: &mut Input,
    handler: &dyn MutationHandler,
    mut sync_event_rx: Option<mpsc::Receiver<sync::SyncEvent>>,
    store: Option<Arc<Mutex<Store>>>,
) -> Result<()> {
    // Only a live sync service can ever clear `sync.in_flight`; deciding this
    // here means no boot path can forget to.
    app.sync.enabled = sync_event_rx.is_some();

    const REDRAW_INTERVAL: std::time::Duration = std::time::Duration::from_secs(300);
    let mut last_full_redraw = std::time::Instant::now();
    let no_color = crate::theme::no_color::no_color_from_env();
    sweep_stale_attachments(app);

    app.image_preview.protocol = image_protocol();
    let mut screen = Screen::new(terminal, no_color);
    let mut typed_ahead = TypedAhead::default();
    loop {
        note_background_panic(app);
        // --- Periodic full redraw to clear visual artifacts ---
        if last_full_redraw.elapsed() >= REDRAW_INTERVAL {
            app.loop_flags.needs_clear = true;
            last_full_redraw = std::time::Instant::now();
        }

        // --- Draw ---
        if app.loop_flags.needs_clear {
            screen.clear(app)?;
            app.loop_flags.needs_clear = false;
        }
        screen.draw(app)?;

        // --- Check for sync events (non-blocking) ---
        if let Some(ref mut rx) = sync_event_rx {
            while let Ok(event) = rx.try_recv() {
                apply_sync_event(app, store.as_ref(), event).await;
            }
        }

        if app.reorder.server_reload_pending {
            let _ = reconcile_server_data_update(app, store.as_ref()).await;
        }

        let now = std::time::Instant::now();
        if let Some(missing) = app.poll_image_preview(now, handler.image_client(), cell_pixels) {
            app.enqueue_mutation(PendingMutation::ReconcileMissingAttachment(missing));
        }

        // After the reload, so the sweep judges the freshly merged rows.
        app.maybe_queue_auto_logbook(std::time::Instant::now(), chrono::Utc::now());

        // --- Poll crossterm events (100ms timeout) ---
        if let Some(event) = input.next(std::time::Duration::from_millis(100))? {
            apply_input(app, &mut typed_ahead, event);
        }

        prepare_quit(app);
        if app.loop_flags.dispatcher_wakeup || app.has_pending_mutations() {
            let mut redraw = |app: &mut App| screen.draw(app);
            let mut next = || input.next(std::time::Duration::ZERO);
            let mut ui = TransferUi::new(&mut redraw, &mut next, &mut typed_ahead);
            let _ = process_next_mutation_in(app, handler, &mut ui).await;
            // Catch tasks that just left the Inbox — handlers may edit
            // `app.data.tasks` in place rather than swapping the whole snapshot.
            app.observe_inbox_departures();
        }

        if app.loop_flags.should_quit && !app.has_pending_mutations() {
            leave_exit_note(app);
            return Ok(());
        }
    }
}

/// Attachment files a crashed run left for the system viewer.
fn sweep_stale_attachments(app: &App) {
    let swept = app.attach.files.sweep_stale(
        crate::app::attachments::temp::STALE_AFTER,
        std::time::SystemTime::now(),
    );
    if swept > 0 {
        log::info!("Removed {swept} stale attachment temp dir(s)");
    }
}

async fn apply_sync_event(
    app: &mut App,
    store: Option<&Arc<Mutex<Store>>>,
    event: sync::SyncEvent,
) {
    match event {
        sync::SyncEvent::ServerDataUpdated => {
            let _ = reconcile_server_data_update(app, store).await;
        }
        sync::SyncEvent::StoreCurrent => app.note_store_current(),
        sync::SyncEvent::TagRejected(message) => {
            app.undo.feedback = Some(format!("Server refused the tag: {message}"));
        }
        sync::SyncEvent::AccountStanding(standing) => {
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
        sync::SyncEvent::PushComplete { synced, failed } => {
            if failed > 0 {
                warn!("[event-loop] Push complete: {synced} synced, {failed} failed");
            } else {
                debug!("[event-loop] Push complete: {synced} synced");
            }
            app.sync.in_flight = false;
            app.sync.status = if failed > 0 {
                SyncStatus::Failed
            } else {
                SyncStatus::Synced
            };
        }
    }
}

fn apply_input(app: &mut App, typed_ahead: &mut TypedAhead, event: Event) {
    match event {
        Event::Key(key) if typed_ahead.swallows(&key, std::time::Instant::now()) => {}
        Event::Key(key) => {
            let before = app.view_key();
            route_key_event(app, key);
            app.note_view_after_key(&before, &key);
        }
        Event::Mouse(mouse) => {
            let before = app.view_key();
            let nav_before = app.nav_key();
            app.handle_mouse_event(mouse);
            app.note_navigation(&nav_before);
            app.note_view_after_mouse(&before, &mouse);
        }
        // Bracketed paste: the text arrives whole and is inserted as
        // text, never replayed as keys (a paste in Normal mode must
        // not run commands). It changes no view, so none is recorded.
        Event::Paste(text) => app.handle_paste(&text),
        _ => {}
    }
}

/// Quit waits for the queue to drain so no write is lost, but a queued read
/// (an attachment open, an image preview, a template fetch) is worthless
/// once the app is going: drop those instead of downloading a file and
/// handing it to a viewer just before the run's temp dir is cleaned up.
fn prepare_quit(app: &mut App) {
    if app.loop_flags.should_quit {
        app.drop_queued_reads();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoreReloadOutcome {
    Applied,
    Deferred,
    /// An earlier reload failed and its back-off hasn't elapsed.
    BackingOff,
    Failed,
    NoStore,
}

/// Status-line notice for the first failed reload of an outage.
const RELOAD_FAILED: &str =
    "Couldn't read your saved data; still retrying (details in irkless.log)";

/// Delay before retry `failures` (1-based): 2 s, doubling, capped at 60 s.
fn reload_backoff(failures: u32) -> std::time::Duration {
    std::time::Duration::from_secs((1u64 << failures.min(6)).min(60))
}

async fn reconcile_server_data_update(
    app: &mut App,
    store: Option<&Arc<Mutex<Store>>>,
) -> StoreReloadOutcome {
    let in_cooldown = app
        .reorder
        .cooldown_until
        .is_some_and(|t| std::time::Instant::now() < t);
    if app.reorder.drag.is_some() || app.has_pending_reorder_drop() || in_cooldown {
        app.reorder.server_reload_pending = true;
        debug!("[event-loop] Deferring ServerDataUpdated — drag/reorder active or cooldown");
        return StoreReloadOutcome::Deferred;
    }

    let Some(store) = store else {
        app.reorder.server_reload_pending = false;
        return StoreReloadOutcome::NoStore;
    };

    if app
        .reorder
        .reload_retry_at
        .is_some_and(|t| std::time::Instant::now() < t)
    {
        app.reorder.server_reload_pending = true;
        return StoreReloadOutcome::BackingOff;
    }

    app.sync.status = SyncStatus::Syncing;
    debug!("[event-loop] Received ServerDataUpdated — reloading from store");
    let workspace = {
        let s = store.lock().await;
        match s.load_workspace() {
            Ok(workspace) => workspace,
            Err(e) => {
                warn!("[event-loop] Failed to reload workspace from store: {e:#}");
                app.sync.status = SyncStatus::Failed;
                app.reorder.server_reload_pending = true;
                app.reorder.reload_failures += 1;
                app.reorder.reload_retry_at =
                    Some(std::time::Instant::now() + reload_backoff(app.reorder.reload_failures));
                if app.reorder.reload_failures == 1 {
                    app.undo.feedback = Some(RELOAD_FAILED.to_string());
                }
                return StoreReloadOutcome::Failed;
            }
        }
    };
    debug!(
        "[event-loop] Reloaded {} tasks from store",
        workspace.tasks.len()
    );
    // Pick up a retention window the sync probe may have learnt meanwhile.
    app.sync.trash_retention_days = store.lock().await.trash_retention_days();
    app.replace_projects(workspace.projects);
    app.data.areas = workspace.areas;
    app.data.tags = workspace.tags;
    let plans_enabled = store.lock().await.plans_enabled();
    app.set_plans(workspace.plans, plans_enabled);
    // After the containers, so departure reasons can name the project/area.
    app.replace_tasks(workspace.tasks);
    // Refresh the read-only collections cache — rules are evaluated locally,
    // so the view recomputes from the fresh tasks on the next render.
    match store.lock().await.load_collections() {
        Ok(collections) => app.set_collections(collections),
        Err(e) => warn!("[event-loop] Failed to reload collections from store: {e}"),
    }
    app.rebuild_sidebar();
    app.sync.status = SyncStatus::Synced;
    app.reorder.server_reload_pending = false;
    app.reorder.reload_failures = 0;
    app.reorder.reload_retry_at = None;
    StoreReloadOutcome::Applied
}

/// Whether the kitty keyboard protocol was successfully pushed at startup.
/// Read by the event loop (which must then cope with release events) and by
/// [`restore_terminal`] (which must pop exactly what was pushed).
static KEYBOARD_ENHANCED: AtomicBool = AtomicBool::new(false);

/// Kitty keyboard protocol flags, and why each is needed:
///
/// * `REPORT_EVENT_TYPES` + `REPORT_ALL_KEYS_AS_ESCAPE_CODES` — together these
///   are the only way a modifier pressed *on its own* produces an event at all,
///   which is what the which-key modifier panel needs.
/// * `REPORT_ALTERNATE_KEYS` — **load-bearing**. Under the other two flags a
///   terminal reports the *unshifted* codepoint, so `Shift+c` arrives as
///   `Char('c') + SHIFT` and every uppercase binding (`C`, `A`, `P`, `H`, `G`,
///   `J`/`K`, …) stops working. crossterm only recovers the shifted character
///   from the alternate-key field this flag asks for.
const KEYBOARD_FLAGS: KeyboardEnhancementFlags = KeyboardEnhancementFlags::REPORT_EVENT_TYPES
    .union(KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS)
    .union(KeyboardEnhancementFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES);

/// Set while the TUI owns the terminal (raw mode, alternate screen, mouse
/// capture, bracketed paste): between [`setup_terminal`] and
/// [`restore_terminal`]. The panic hook restores only while it is set.
static TUI_ACTIVE: AtomicBool = AtomicBool::new(false);

/// The thread that set the terminal up — the one running the event loop. A
/// panic on another thread (a spawned sync task) must not tear the terminal
/// down under a UI that is still running.
static TUI_THREAD: OnceLock<ThreadId> = OnceLock::new();

static PANIC_HOOK: Once = Once::new();

/// Whether bracketed paste was enabled, so [`restore_terminal`] disables it
/// only then (a terminal that refused it would fail the disable too).
static BRACKETED_PASTE: AtomicBool = AtomicBool::new(false);

/// Set by the panic hook when a thread other than the UI one (the sync task
/// on a tokio worker) panics while the TUI is up; the event loop reports it.
static BACKGROUND_PANIC: AtomicBool = AtomicBool::new(false);

/// Status line after a background panic. The only background task besides the
/// image preview (which reports its own failure) is the sync service, so that
/// is what stopped.
const SYNC_STOPPED: &str = "Sync stopped unexpectedly; restart Irkless (details in irkless.log)";

/// Install, once, a panic hook. On the UI thread it hands the terminal back
/// before the panic message prints, then chains to the previous hook —
/// without it a panic leaves the shell in raw mode on the alternate screen.
/// On any other thread while the TUI is up, printing would scribble over the
/// UI, so the panic goes to the log and the event loop is told instead.
fn install_panic_hook() {
    PANIC_HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let tui_active = TUI_ACTIVE.load(Ordering::Relaxed);
            let on_tui_thread = TUI_THREAD.get() == Some(&std::thread::current().id());
            if tui_active && !on_tui_thread {
                let thread = std::thread::current();
                let payload = info.payload();
                let message = payload
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                    .unwrap_or("(non-string panic payload)");
                let location = info
                    .location()
                    .map_or_else(|| "unknown location".to_string(), ToString::to_string);
                error!(
                    "[panic] thread {} panicked at {location}: {message}",
                    thread.name().unwrap_or("<unnamed>")
                );
                // A failed image decode costs one preview, not the sync.
                if thread.name() != Some(DECODE_THREAD) {
                    BACKGROUND_PANIC.store(true, Ordering::Relaxed);
                }
                return;
            }
            if on_tui_thread && tui_active {
                // Best effort: nothing more can be done about a failure here.
                let _ = restore_terminal();
            }
            previous(info);
        }));
    });
}

/// Report a background panic once: redraw from scratch (in case anything
/// reached the screen) and say on the status line that sync stopped.
fn note_background_panic(app: &mut App) {
    if BACKGROUND_PANIC.swap(false, Ordering::Relaxed) {
        app.loop_flags.needs_clear = true;
        app.sync.status = SyncStatus::Failed;
        app.undo.feedback = Some(SYNC_STOPPED.to_string());
    }
}

/// Setup terminal for TUI mode. Read events from the [`Input`] only.
pub(crate) fn setup_terminal() -> Result<(Terminal<CrosstermBackend<io::Stdout>>, Input)> {
    let _ = TUI_THREAD.set(std::thread::current().id());
    install_panic_hook();
    enable_raw_mode()?;
    TUI_ACTIVE.store(true, Ordering::Relaxed);
    let mut stdout = io::stdout();
    if let Err(e) = execute!(stdout, EnterAlternateScreen, EnableMouseCapture) {
        let _ = restore_terminal();
        return Err(e.into());
    }
    // Pasted text arrives as one `Event::Paste` instead of a stream of keys.
    // A terminal without support ignores the request; keys then still arrive
    // as before, so a failure here only costs the paste protection.
    match execute!(stdout, EnableBracketedPaste) {
        Ok(()) => BRACKETED_PASTE.store(true, Ordering::Relaxed),
        Err(e) => warn!("[event-loop] Enabling bracketed paste failed: {e}"),
    }

    // Opt into the kitty keyboard protocol where the terminal supports it, so
    // holding a modifier can raise the hint panel. Support is uneven
    // (kitty/WezTerm/foot/Ghostty yes, Terminal.app no, tmux only with
    // `extended-keys on`), and `Ctrl+K` pins the same panel everywhere, so a
    // refusal here costs nothing. `IRKLESS_NO_KITTY` opts out by hand if a
    // terminal claims support and then misbehaves.
    // The probe writes a query and waits up to 2s for a reply. Real terminals
    // answer the device-attributes half immediately even when they don't speak
    // the kitty protocol, so it costs milliseconds — but with no terminal on
    // the other end nothing ever replies and it would stall for the full
    // timeout, so don't ask.
    let opted_out = std::env::var_os("IRKLESS_NO_KITTY").is_some() || !stdout.is_terminal();
    let asked = std::time::Instant::now();
    let answer = (!opted_out).then(supports_keyboard_enhancement);
    let probe = match answer {
        None => KeyboardProbe::NotSent,
        Some(Ok(_)) => KeyboardProbe::Answered(asked.elapsed()),
        Some(Err(_)) => KeyboardProbe::Unanswered,
    };
    // Before the protocol is on: what is typed meanwhile is plain text then.
    let input = detect_images(probe);
    if matches!(answer, Some(Ok(true))) {
        match execute!(stdout, PushKeyboardEnhancementFlags(KEYBOARD_FLAGS)) {
            Ok(()) => KEYBOARD_ENHANCED.store(true, Ordering::Relaxed),
            Err(e) => warn!("[event-loop] Keyboard enhancement push failed: {e}"),
        }
    }

    let terminal = Terminal::new(CrosstermBackend::new(stdout)).inspect_err(|_| {
        let _ = restore_terminal();
    })?;
    Ok((terminal, input))
}

/// Restore terminal after TUI mode. Best effort: every step runs even when
/// an earlier one fails, and the first failure is returned.
fn restore_terminal() -> Result<()> {
    TUI_ACTIVE.store(false, Ordering::Relaxed);
    let mut first_error = None;
    keep_first(&mut first_error, disable_raw_mode());
    let mut stdout = io::stdout();
    take_down_image(&mut stdout);
    // Pop before leaving the alternate screen, matching the push order.
    if KEYBOARD_ENHANCED.swap(false, Ordering::Relaxed) {
        let _ = execute!(stdout, PopKeyboardEnhancementFlags);
    }
    if BRACKETED_PASTE.swap(false, Ordering::Relaxed) {
        keep_first(&mut first_error, execute!(stdout, DisableBracketedPaste));
    }
    keep_first(&mut first_error, execute!(stdout, LeaveAlternateScreen));
    keep_first(&mut first_error, execute!(stdout, DisableMouseCapture));
    first_error.map_or(Ok(()), |e| Err(e.into()))
}

fn keep_first(first: &mut Option<io::Error>, result: io::Result<()>) {
    if let Err(e) = result {
        first.get_or_insert(e);
    }
}

/// Hand the terminal back whatever the event loop returned, then report the
/// loop's error first (it is the cause; a restore failure is secondary).
pub(crate) fn finish_tui(loop_result: Result<()>) -> Result<()> {
    let restored = restore_terminal();
    if let Some(note) = take_exit_note() {
        eprintln!("{note}");
    }
    loop_result.and(restored)
}

/// Route one key event, accounting for the extra event kinds the kitty
/// protocol delivers.
///
/// Without the protocol only `Press` ever arrives and this is the old
/// behaviour verbatim. With it:
///
/// * modifier keys report their own press/release — the which-key panel's
///   whole reason for enabling the protocol — and are never dispatched as
///   bindings;
/// * `Release` is dropped, or every binding would fire twice;
/// * `Repeat` dispatches, because held-key auto-repeat arrives as `Repeat`
///   instead of a stream of `Press` events once the protocol is on.
fn route_key_event(app: &mut App, key: KeyEvent) {
    if let KeyCode::Modifier(modifier) = key.code {
        let hint = match modifier {
            ModifierKeyCode::LeftControl | ModifierKeyCode::RightControl => Some(KeyMod::Ctrl),
            ModifierKeyCode::LeftAlt | ModifierKeyCode::RightAlt => Some(KeyMod::Alt),
            _ => None,
        };
        // A panel pinned with Ctrl+K owns itself until a keypress dismisses it.
        if let Some(hint) = hint
            && !app.which_key.sticky
        {
            match key.kind {
                KeyEventKind::Press | KeyEventKind::Repeat => app.which_key.modifier = Some(hint),
                KeyEventKind::Release => app.which_key.close_modifier(),
            }
        }
        return;
    }

    match key.kind {
        KeyEventKind::Press | KeyEventKind::Repeat => app.handle_key(normalize_shift(key)),
        KeyEventKind::Release => {}
    }
}

/// Recover the shifted character when the terminal reports the unshifted one.
///
/// `REPORT_ALTERNATE_KEYS` normally makes crossterm do this, but honouring it
/// is up to the terminal (and up to tmux passing it through). Uppercase
/// bindings are load-bearing here — `C A`, `C P`, `G`, `J`/`K` — so rather than
/// trust the flag, fold `SHIFT` + lowercase back into the uppercase char the
/// handlers match on. A no-op when the terminal did the right thing.
fn normalize_shift(key: KeyEvent) -> KeyEvent {
    match key.code {
        KeyCode::Char(c) if c.is_lowercase() && key.modifiers.contains(KeyModifiers::SHIFT) => {
            let mut upper = c.to_uppercase();
            // `char::to_uppercase` is an iterator because some codepoints grow
            // (ß → SS). Those have no single-char form, so leave them alone.
            match (upper.next(), upper.next()) {
                (Some(c), None) => KeyEvent {
                    code: KeyCode::Char(c),
                    modifiers: key.modifiers.difference(KeyModifiers::SHIFT),
                    ..key
                },
                _ => key,
            }
        }
        _ => key,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::models::Task;
    use tempfile::TempDir;

    /// A key event as the kitty protocol would deliver it.
    fn key(code: KeyCode, modifiers: KeyModifiers, kind: KeyEventKind) -> KeyEvent {
        KeyEvent::new_with_kind(code, modifiers, kind)
    }

    fn blank_app() -> App {
        App::new(vec![], vec![], vec![], vec![], None)
    }

    /// The protocol starts reporting releases; dispatching them would fire
    /// every binding twice.
    #[test]
    fn a_background_panic_clears_the_screen_and_says_sync_stopped() {
        let mut app = blank_app();
        note_background_panic(&mut app);
        assert!(app.undo.feedback.is_none(), "nothing to report yet");

        BACKGROUND_PANIC.store(true, Ordering::Relaxed);
        note_background_panic(&mut app);
        assert!(app.loop_flags.needs_clear, "the stray panic text is wiped");
        assert_eq!(app.undo.feedback.as_deref(), Some(SYNC_STOPPED));
        assert_eq!(app.sync.status, SyncStatus::Failed);
        assert!(!BACKGROUND_PANIC.load(Ordering::Relaxed), "reported once");
    }

    /// A terminal that has gone away.
    struct Gone;

    impl io::Write for Gone {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }

    #[tokio::test]
    async fn a_running_token_refresh_is_saved_even_when_the_loop_fails() {
        use crate::api::test_server::{expired_client_for, serve_status_after, token_of};
        let reply = r#"{"access_token":"fresh","expires_in":3600}"#;
        let (base, received, answer) = serve_status_after("200 OK", reply).await;
        let (client, _tokens) = expired_client_for(base);
        let client = Arc::new(client);
        let tmp = TempDir::new().unwrap();
        let handler = crate::runtime::StoreHandler {
            store: Arc::new(Mutex::new(Store::new_at(tmp.path().to_path_buf()).unwrap())),
            sync_cmd_tx: mpsc::channel(1).0,
            client: Some(Arc::clone(&client)),
        };
        let refresh = Arc::clone(&client);
        tokio::spawn(async move { refresh.refresh_token_if_due().await });
        received.await.unwrap();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            answer.send(()).unwrap();
        });

        let options = ratatui::TerminalOptions {
            viewport: ratatui::Viewport::Fixed(ratatui::layout::Rect::new(0, 0, 80, 24)),
        };
        let mut terminal = Terminal::with_options(CrosstermBackend::new(Gone), options).unwrap();
        let ended = run_event_loop(
            &mut blank_app(),
            &mut terminal,
            &mut Input::new(None, []),
            &handler,
            None,
            None,
        )
        .await;

        assert!(ended.is_err(), "the terminal is gone");
        assert_eq!(token_of(&client).as_deref(), Some("fresh"));
    }

    /// `Enter` on an attachment then `q`: the queued open is a read, so
    /// quitting drops it (no download, no system viewer racing the temp dir
    /// cleanup) and keeps every queued write.
    #[test]
    fn quitting_drops_queued_reads_and_keeps_writes() {
        use crate::app::PendingMutation;
        use crate::core::attachments::AttachParent;
        let mut app = blank_app();
        let att = crate::models::Attachment {
            id: "a1".to_string(),
            filename: Some("report.pdf".to_string()),
            file_path: None,
            thumbnail_path: None,
            mime_type: None,
            size: None,
            expires_at: None,
            expired_at: None,
        };
        app.enqueue_mutation(PendingMutation::OpenAttachment(
            AttachParent::Task("t1".to_string()),
            att,
        ));
        app.enqueue_mutation(PendingMutation::ToggleFlag("t1".to_string()));
        app.enqueue_mutation(PendingMutation::FetchTemplateOf("t1".to_string()));

        prepare_quit(&mut app);
        assert!(app.has_pending_mutations(), "not quitting: nothing dropped");

        app.loop_flags.should_quit = true;
        prepare_quit(&mut app);
        assert!(matches!(
            app.take_next_mutation(),
            Some(PendingMutation::ToggleFlag(_))
        ));
        assert!(!app.has_pending_mutations(), "both reads dropped");
    }

    #[test]
    fn release_events_are_not_dispatched() {
        let mut app = blank_app();
        route_key_event(
            &mut app,
            key(KeyCode::Char('?'), KeyModifiers::NONE, KeyEventKind::Press),
        );
        assert!(app.show_help, "press should have opened help");

        app.show_help = false;
        route_key_event(
            &mut app,
            key(
                KeyCode::Char('?'),
                KeyModifiers::NONE,
                KeyEventKind::Release,
            ),
        );
        assert!(!app.show_help, "release must not dispatch");
    }

    /// Held-key auto-repeat arrives as `Repeat` once the protocol is on, so
    /// dropping it would stop held `j`/`k` from scrolling.
    #[test]
    fn repeat_events_are_dispatched() {
        let mut app = blank_app();
        route_key_event(
            &mut app,
            key(KeyCode::Char('?'), KeyModifiers::NONE, KeyEventKind::Repeat),
        );
        assert!(app.show_help);
    }

    #[test]
    fn holding_a_modifier_opens_and_closes_the_hint_panel() {
        let mut app = blank_app();
        route_key_event(
            &mut app,
            key(
                KeyCode::Modifier(ModifierKeyCode::LeftControl),
                KeyModifiers::CONTROL,
                KeyEventKind::Press,
            ),
        );
        assert_eq!(app.which_key.modifier, Some(KeyMod::Ctrl));

        route_key_event(
            &mut app,
            key(
                KeyCode::Modifier(ModifierKeyCode::LeftControl),
                KeyModifiers::CONTROL,
                KeyEventKind::Release,
            ),
        );
        assert_eq!(app.which_key.modifier, None);
    }

    /// A panel pinned with `Ctrl+K` outlives the Ctrl release that follows it.
    #[test]
    fn a_pinned_panel_survives_the_modifier_release() {
        let mut app = blank_app();
        route_key_event(
            &mut app,
            key(
                KeyCode::Char('k'),
                KeyModifiers::CONTROL,
                KeyEventKind::Press,
            ),
        );
        assert!(app.which_key.sticky, "Ctrl+K should pin the panel");

        route_key_event(
            &mut app,
            key(
                KeyCode::Modifier(ModifierKeyCode::LeftControl),
                KeyModifiers::CONTROL,
                KeyEventKind::Release,
            ),
        );
        assert_eq!(app.which_key.modifier, Some(KeyMod::Ctrl));
    }

    /// Modifier keys are hints, never bindings.
    #[test]
    fn modifier_keys_are_never_dispatched_as_bindings() {
        let mut app = blank_app();
        app.show_help = false;
        route_key_event(
            &mut app,
            key(
                KeyCode::Modifier(ModifierKeyCode::LeftShift),
                KeyModifiers::SHIFT,
                KeyEventKind::Press,
            ),
        );
        assert!(!app.show_help);
        assert_eq!(
            app.which_key.modifier, None,
            "Shift has no bindings to hint"
        );
    }

    /// The protocol reports the *unshifted* codepoint unless the terminal
    /// honours `REPORT_ALTERNATE_KEYS`. Every uppercase binding depends on this
    /// being folded back — `C` here arms the create chord.
    #[test]
    fn shifted_letters_reach_handlers_as_uppercase() {
        let mut app = blank_app();
        route_key_event(
            &mut app,
            key(KeyCode::Char('c'), KeyModifiers::SHIFT, KeyEventKind::Press),
        );
        assert!(app.chord.c, "Shift+c must arm the C chord");
    }

    #[test]
    fn normalize_shift_leaves_everything_else_alone() {
        // Already uppercase — the terminal honoured REPORT_ALTERNATE_KEYS.
        let upper = key(KeyCode::Char('C'), KeyModifiers::NONE, KeyEventKind::Press);
        assert_eq!(normalize_shift(upper).code, KeyCode::Char('C'));
        // Ctrl+letter keeps its modifier and its case.
        let ctrl = key(
            KeyCode::Char('z'),
            KeyModifiers::CONTROL,
            KeyEventKind::Press,
        );
        let out = normalize_shift(ctrl);
        assert_eq!(out.code, KeyCode::Char('z'));
        assert!(out.modifiers.contains(KeyModifiers::CONTROL));
        // Non-letters have no uppercase form to fold to.
        let digit = key(KeyCode::Char('3'), KeyModifiers::SHIFT, KeyEventKind::Press);
        assert_eq!(normalize_shift(digit).code, KeyCode::Char('3'));
    }

    fn task(id: &str, title: &str) -> Task {
        Task {
            id: id.to_string(),
            title: title.to_string(),
            is_in_inbox: true,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn server_data_update_defers_during_reorder_cooldown_then_applies() {
        let tmp = TempDir::new().unwrap();
        let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
        store
            .merge_snapshot(vec![task("t1", "From store")])
            .unwrap();
        let store = Arc::new(Mutex::new(store));
        let mut app = App::new(
            vec![],
            vec![],
            vec![task("t1", "Current app")],
            vec![],
            Some(tmp.path().to_path_buf()),
        );
        app.reorder.cooldown_until =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(60));

        let deferred = reconcile_server_data_update(&mut app, Some(&store)).await;

        assert_eq!(deferred, StoreReloadOutcome::Deferred);
        assert!(app.reorder.server_reload_pending);
        assert_eq!(app.data.tasks[0].title, "Current app");

        app.reorder.cooldown_until = None;
        let applied = reconcile_server_data_update(&mut app, Some(&store)).await;

        assert_eq!(applied, StoreReloadOutcome::Applied);
        assert!(!app.reorder.server_reload_pending);
        assert_eq!(app.data.tasks[0].title, "From store");
        assert!(matches!(app.sync.status, SyncStatus::Synced));
    }

    #[test]
    fn reload_backoff_doubles_then_caps() {
        let secs: Vec<u64> = (1..=8).map(|n| reload_backoff(n).as_secs()).collect();
        assert_eq!(secs, [2, 4, 8, 16, 32, 60, 60, 60]);
    }

    #[tokio::test]
    async fn failed_reload_reports_once_backs_off_then_recovers() {
        let tmp = TempDir::new().unwrap();
        let store = Store::new_at(tmp.path().to_path_buf()).unwrap();
        store
            .merge_snapshot(vec![task("t1", "From store")])
            .unwrap();
        // A directory where tasks.json should be: every read of it fails.
        let tasks_file = tmp.path().join("tasks.json");
        let saved = std::fs::read(&tasks_file).unwrap();
        std::fs::remove_file(&tasks_file).unwrap();
        std::fs::create_dir(&tasks_file).unwrap();
        let store = Arc::new(Mutex::new(store));
        let mut app = App::new(
            vec![],
            vec![],
            vec![],
            vec![],
            Some(tmp.path().to_path_buf()),
        );

        let first = reconcile_server_data_update(&mut app, Some(&store)).await;
        assert_eq!(first, StoreReloadOutcome::Failed);
        assert_eq!(app.undo.feedback.as_deref(), Some(RELOAD_FAILED));
        assert!(app.reorder.server_reload_pending);
        assert!(app.reorder.reload_retry_at.is_some());

        // The very next tick must not hammer the store.
        app.undo.feedback = None;
        let next = reconcile_server_data_update(&mut app, Some(&store)).await;
        assert_eq!(next, StoreReloadOutcome::BackingOff);
        assert_eq!(app.reorder.reload_failures, 1);

        // Due again: still failing, but the notice is not repeated.
        app.reorder.reload_retry_at = Some(std::time::Instant::now());
        let again = reconcile_server_data_update(&mut app, Some(&store)).await;
        assert_eq!(again, StoreReloadOutcome::Failed);
        assert_eq!(app.reorder.reload_failures, 2);
        assert!(app.undo.feedback.is_none());

        // Fixed on disk: the next due retry applies and clears the back-off.
        std::fs::remove_dir(&tasks_file).unwrap();
        std::fs::write(&tasks_file, saved).unwrap();
        app.reorder.reload_retry_at = Some(std::time::Instant::now());
        let applied = reconcile_server_data_update(&mut app, Some(&store)).await;
        assert_eq!(applied, StoreReloadOutcome::Applied);
        assert_eq!(app.data.tasks[0].title, "From store");
        assert_eq!(app.reorder.reload_failures, 0);
        assert!(app.reorder.reload_retry_at.is_none() && !app.reorder.server_reload_pending);
    }
}
