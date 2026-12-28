//! Small named UI-state groups owned by `App` (profile, task form rects,
//! image preview, chords, which-key, forecast, reorder, sync, loop flags).
//! Split out of `app/mod.rs` (LOC budget); re-exported from `crate::app`.

use chrono::NaiveDate;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use std::time::Instant;

use super::preview_cache::PreviewCache;
use crate::app::display::image_decode::PreviewDecoder;
use crate::app::display::image_preview::PreviewProgress;
use crate::app::{AccountMode, DragState, ForecastInterval, ForecastMode, SyncStatus};
use crate::core::account::SessionLoss;
use crate::core::keymap::Mod as KeyMod;
use crate::graphics::Protocol;

#[derive(Clone, Debug)]
pub(crate) struct ProfileUiState {
    pub slug: String,
    pub name: String,
    pub mode: AccountMode,
    pub environment_label: Option<String>,
    pub username: Option<String>,
}

impl ProfileUiState {
    #[cfg(test)]
    pub(crate) fn default_online() -> Self {
        Self {
            slug: "default".to_string(),
            name: "Default".to_string(),
            mode: AccountMode::Online,
            environment_label: Some("prod".to_string()),
            username: None,
        }
    }

    pub(crate) fn mock() -> Self {
        Self {
            slug: "mock".to_string(),
            name: "Mock".to_string(),
            mode: AccountMode::Mock,
            environment_label: None,
            username: None,
        }
    }
}

/// Per-device display preferences read from `config.json`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DisplayPrefs {
    pub due_date: crate::core::view_prefs::DueDateDisplay,
}

/// Rects of the create/edit task modal's interactive fields, captured at draw
/// time and read back by mouse-hit detection in the input layer.
#[derive(Default, Clone)]
pub(crate) struct TaskFormRects {
    pub popup: Rect,
    pub title: Rect,
    pub location: Rect,
    pub tags: Rect,
    pub defer: Rect,
    pub notes: Rect,
    pub due: Rect,
    pub options: Rect,
    pub location_picker: Rect,
}

/// The image preview in the info pane.
#[derive(Default)]
pub(crate) struct ImagePreviewUi {
    /// How this terminal shows images. `None`: it doesn't, so no previews.
    pub protocol: Option<Protocol>,
    pub cache: PreviewCache,
    pub decoder: PreviewDecoder,
    pub progress: PreviewProgress,
}

/// Pending multi-key chord prefixes (vim-style two-key shortcuts). Each flag
/// is set on the first keypress and consumed (cleared) on the second.
#[derive(Default)]
pub(crate) struct ChordState {
    pub g: bool, // gg → top
    pub m: bool, // mX → mark (md/ms/mt/mw/mi)
    pub z: bool, // zX → fold
    pub c: bool, // CX → create (CA/CP)
}

impl ChordState {
    /// Drop every pending prefix: arming one chord cancels the others, and a
    /// key or click handled outside the chord path cancels them all.
    pub(crate) const fn clear(&mut self) {
        self.g = false;
        self.m = false;
        self.z = false;
        self.c = false;
    }

    /// Drop the armed prefix unless `code` is one of its second keys
    /// (`keymap::is_chord_second_key`). A key some handler claims without
    /// looking at the chord (`t` = Today after `z`) would otherwise leave it
    /// armed to swallow a later key (`z r`).
    pub(crate) fn disarm_unless_second_key(&mut self, code: KeyCode) {
        let Some(prefix) = self.armed_prefix() else {
            return;
        };
        let continues = matches!(code, KeyCode::Char(ch) if crate::core::keymap::is_chord_second_key(prefix, ch));
        if !continues {
            self.clear();
        }
    }

    /// The armed prefix as the character the user pressed, for the which-key
    /// panel and the keymap registry. Only one chord is ever armed at a time —
    /// arming one [`clear`](Self::clear)s the others — so the order here is
    /// arbitrary.
    pub(crate) const fn armed_prefix(&self) -> Option<char> {
        if self.c {
            Some('C')
        } else if self.m {
            Some('m')
        } else if self.g {
            Some('g')
        } else if self.z {
            Some('z')
        } else {
            None
        }
    }
}

/// Which-key hint panel: the bottom-left popup listing what the pending chord
/// prefix (or a held/pinned modifier) can do next.
#[derive(Default)]
pub(crate) struct WhichKeyUi {
    /// When the current chord prefix was armed — the panel waits out a short
    /// delay so fluent two-key sequences never flash a popup.
    pub chord_armed_at: Option<Instant>,
    /// The modifier whose bindings are listed, if the panel is in modifier
    /// mode. Set while the key is held (terminals that support the kitty
    /// keyboard protocol) or by the explicit `Ctrl+K` binding.
    pub modifier: Option<KeyMod>,
    /// True when opened by `Ctrl+K` rather than by holding the modifier: the
    /// panel then stays up until the next keypress dismisses it.
    pub sticky: bool,
}

impl WhichKeyUi {
    /// Close the modifier panel however it was opened.
    pub(crate) const fn close_modifier(&mut self) {
        self.modifier = None;
        self.sticky = false;
    }
}

/// Event-loop control flags: set by handlers, consumed by `run_event_loop`.
#[derive(Default)]
pub(crate) struct LoopFlags {
    pub should_quit: bool,
    pub dispatcher_wakeup: bool,
    pub needs_clear: bool,
}

/// What this window keeps in `workspace.json` and `config.json`.
pub(crate) struct SavedUi {
    /// As last loaded or saved here: tells what this window has changed.
    pub workspace: crate::config::WorkspaceState,
    pub workspace_due: bool,
    pub theme_due: bool,
}

impl SavedUi {
    pub(crate) const fn loaded(workspace: crate::config::WorkspaceState) -> Self {
        Self {
            workspace,
            workspace_due: false,
            theme_due: false,
        }
    }

    pub(crate) const fn is_due(&self) -> bool {
        self.workspace_due || self.theme_due
    }

    pub(crate) const fn done(&mut self) {
        self.workspace_due = false;
        self.theme_due = false;
    }
}

/// Sync-service state the UI reads: the status line, plus the rank gate.
pub(crate) struct SyncUi {
    pub status: SyncStatus,
    /// Rows the last push pass left unsynced: the status stays "Sync failed"
    /// until a pass clears them, reloads included.
    pub unsynced: usize,
    /// Of those, the ones only the user can fix.
    pub refused: usize,
    /// The words about them last put on the status line.
    pub push_words: Option<String>,
    /// What [`App::tell`] last said: the log has all of it.
    ///
    /// [`App::tell`]: crate::app::App::tell
    pub logged_words: Option<String>,
    /// Resolved trash retention window (server header → config → 30). Drives
    /// the live/trashed partition and the "purges in N days" row metadata.
    pub trash_retention_days: u32,
    /// Rank epoch resync gate, shared with the sync service: while it is
    /// frozen, rank-writing actions refuse (spec "CLI Rank Epoch Resync").
    pub rank_gate: crate::core::rank::epoch::RankGate,
    /// The account's standing (`billing-entitlement-guide`): anything but
    /// full refuses local edits at dispatch and labels the status bar.
    pub account: crate::core::account::AccountStanding,
    /// Set while the session is lost: nothing syncs, and the status bar says
    /// so until it is back.
    pub session_loss: Option<SessionLoss>,
    /// Tells whether the store still holds this account's data.
    pub store_guard: Option<crate::store::OwnerGuard>,
    pub last_owner_look: Option<Instant>,
    /// Auto-move to Logbook: the preference and its poll-driven run state.
    pub auto_logbook: crate::app::auto_logbook::AutoLogbookUi,
}

impl SyncUi {
    /// The session was lost, or is back. A window that has met another
    /// account stays stopped: what it shows may be out of date by the time
    /// its own account returns.
    pub(crate) fn note_session(&mut self, loss: Option<SessionLoss>) {
        if !self.is_stopped() {
            self.session_loss = loss;
        }
    }

    /// Notice that the store holds another account's data now. `false`: what
    /// is in it isn't this window's to show or change.
    pub(crate) fn look_at_owner(&mut self) -> bool {
        if !self.store_is_ours() {
            self.session_loss = Some(SessionLoss::OtherAccount);
        }
        !self.is_stopped()
    }

    /// The same for a window nobody is using, every two seconds. Returns
    /// whether it was time to look, and the data is this window's.
    pub(crate) fn look_at_owner_again(&mut self) -> bool {
        const INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);
        if self.last_owner_look.is_none_or(|t| t.elapsed() >= INTERVAL) {
            self.last_owner_look = Some(Instant::now());
            return self.look_at_owner();
        }
        false
    }

    pub(crate) fn store_is_ours(&self) -> bool {
        self.store_guard.as_ref().is_none_or(|g| !g.is_lost())
    }

    /// Another account has taken this window's place: it writes nothing more.
    pub(crate) fn is_stopped(&self) -> bool {
        self.session_loss == Some(SessionLoss::OtherAccount)
    }

    /// The status once nothing is moving.
    pub(crate) const fn settled_status(&self) -> SyncStatus {
        if self.unsynced > 0 {
            SyncStatus::Failed
        } else {
            SyncStatus::Synced
        }
    }
}

/// Mouse double-click memory.
#[derive(Default)]
pub(crate) struct ClickChord {
    pub last_time: Option<Instant>,
    pub last_index: Option<usize>,
}

impl ClickChord {
    /// The rows moved: the next click there is on another item.
    pub(crate) fn forget(&mut self) {
        *self = Self::default();
    }

    /// Record a click on row `index`; `true` when it completes a double
    /// click (same row within 400 ms), which also clears the memory.
    pub(crate) fn register(&mut self, index: usize) -> bool {
        let double = self.last_index == Some(index)
            && self
                .last_time
                .is_some_and(|t| t.elapsed().as_millis() < 400);
        if double {
            *self = Self::default();
        } else {
            self.last_time = Some(Instant::now());
            self.last_index = Some(index);
        }
        double
    }
}

/// Forecast view state: active interval + calendar position + per-day hit-test
/// rects for the date strip.
#[derive(Clone)]
pub(crate) struct ForecastUi {
    pub interval: ForecastInterval,
    pub mode: ForecastMode,
    pub selected_date: Option<NaiveDate>,
    pub calendar_month: NaiveDate,
    pub extend_weeks: u32,                   // extra weeks added via Extend
    pub strip_rects: Vec<(NaiveDate, Rect)>, // hit-test rects for date strip columns
    /// Projected repeats shown (`z r`, `cli-forecast-ghosts`). Per device in
    /// `workspace.json`; default shown, as web.
    pub show_repeats: bool,
}

impl Default for ForecastUi {
    fn default() -> Self {
        Self {
            interval: ForecastInterval::Next14Days,
            mode: ForecastMode::Interval,
            selected_date: None,
            calendar_month: chrono::Local::now().date_naive(),
            extend_weeks: 0,
            strip_rects: Vec::new(),
            show_repeats: true,
        }
    }
}

/// J/K reorder + drag-and-drop state plus the post-commit reload guard.
///
/// `cooldown_until` suppresses sync reloads briefly after a reorder commit
/// so stale server data does not overwrite the local change; if a server
/// update arrives during the cooldown, `server_reload_pending` flags it for
/// reconciliation once safe.
#[derive(Default)]
pub(crate) struct ReorderUi {
    pub area_active: bool,
    pub drag: Option<DragState>,
    /// Visual dimming flag for sidebar reorder — persists across J/K presses,
    /// cleared on the next non-reorder key.
    pub sidebar_dimming: bool,
    pub cooldown_until: Option<std::time::Instant>,
    pub server_reload_pending: bool,
    /// Consecutive failed store reloads; drives the back-off and makes the
    /// status-line notice show once per outage, not once per retry.
    pub reload_failures: u32,
    /// After a failed reload, no retry before this instant.
    pub reload_retry_at: Option<std::time::Instant>,
}
