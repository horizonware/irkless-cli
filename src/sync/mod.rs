//! Background sync service for bidirectional API synchronization.
//!
//! Polls `HEAD /api/sync/status` (ETag-based) for server changes,
//! fetches deltas, and pushes locally modified entities to the API.
//!
//! Rank contract (change `update-cli-rank-contract`): a pushed task, project
//! or area is replaced by the server's returned copy (the server may have
//! repaired its rank), and a new `X-Irkless-Rank-Epoch` on the status poll
//! triggers a resync — freeze rank generation, push everything, load a full
//! snapshot (rows with unpushed changes kept), remember the epoch.
//!
//! A new `X-Irkless-Data-Generation` (Parity hazard 9: the server removed rows
//! a delta can't express, e.g. the tutorial dataset) takes the same resync, so
//! the removed rows leave the store instead of lingering until restart.
//!
//! Account standing (`billing-entitlement-guide`, see `account`): a 402 from
//! the write gate stops the push for good — read-only keeps pulling, locked
//! stops syncing — until the billing summary reports the account full again.

use anyhow::Result;
use log::{debug, error, info, warn};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Poll;
use tokio::sync::Mutex;
use tokio::sync::mpsc;

mod account;
pub(crate) mod payload;
mod push;
mod queue;
mod recovery;
mod session;
mod validation;

use crate::api::wire::SyncData;
use crate::api::{Client, SyncStatusProbe};
use crate::core::account::{AccountStanding, SessionLoss};
use crate::core::entity::EntityKind;
use crate::core::rank::epoch::{RankGate, parse_rank_epoch, rank_bucket_of};
use crate::core::sync_metadata::{PersistentSyncState, STORE_SHAPE};
use crate::core::workspace::WorkspaceData;
use crate::store::Store;
use payload::UpsertPayload;

/// Interval between sync cycles in seconds.
const SYNC_INTERVAL_SECS: u64 = 30;

/// Resyncs in a row that rows which did not get through may put off.
const MAX_RESYNCS_DEFERRED: u32 = 2;

/// How long the sync may go on once the app has stopped taking input: the
/// cycle that is running, if any, and the final push together, and the rest of
/// a sign-in renewal at most. What isn't sent by then goes the next time.
/// Before that, the app waits for its queued changes. Each wait for a push is
/// bounded (`PushGate`), but there can be several: up to a request's time limit
/// for roughly every 20 entries queued, as a pass holds off for two seconds only.
const QUIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Messages from the sync task to the TUI.
#[derive(Debug)]
pub(crate) enum SyncEvent {
    /// Server data was merged — TUI should reload from store.
    ServerDataUpdated,
    /// A push pass ended: how many rows landed, how many will be tried again
    /// (offline, a busy server, a held account), and each one only the user
    /// can fix (refused, invalid): its name and why.
    PushComplete {
        synced: usize,
        failed: usize,
        refused: Vec<String>,
    },
    /// Changes were set aside, or couldn't be: the store has the words
    /// ([`Store::take_set_aside_notice`]).
    SetAside,
    /// The session was lost, or is back (`None`).
    Session(Option<SessionLoss>),
    /// The account's standing changed (a 402, or the billing summary).
    AccountStanding(AccountStanding),
    /// This poll confirmed the local store is current with the server (a
    /// matching `ETag`, a clean delta merge or a completed resync) — the
    /// web's "server contact". The auto-logbook sweep waits for it.
    StoreCurrent,
}

/// Tell the TUI to reload from the store after a merge. A closed channel
/// means the TUI is shutting down; log it and carry on.
async fn notify_reload(event_tx: &mpsc::Sender<SyncEvent>) {
    if let Err(e) = event_tx.send(SyncEvent::ServerDataUpdated).await {
        error!("[sync] Failed to send ServerDataUpdated: {e}");
    }
}

/// Tell the TUI the store is current. Sent every poll, so a full channel
/// just drops it (never blocks the sync loop); the next poll sends another.
fn notify_store_current(event_tx: &mpsc::Sender<SyncEvent>) {
    if let Err(e) = event_tx.try_send(SyncEvent::StoreCurrent) {
        debug!("[sync] StoreCurrent not delivered: {e}");
    }
}

/// Messages from the TUI to the sync task.
#[derive(Debug)]
pub(crate) enum SyncCommand {
    /// An entity was modified locally — trigger a push on next cycle.
    EntityChanged,
    /// Shutdown the sync loop.
    Shutdown,
}

/// How a cycle that listened for commands ended.
enum CycleEnd {
    /// Ran to its end; `changed`: a local change came in meanwhile.
    Done { changed: bool },
    /// The app is quitting; everything must be over by `deadline`.
    Quit { deadline: tokio::time::Instant },
}

#[async_trait::async_trait]
pub(crate) trait RemoteSyncApi: Send + Sync {
    async fn check_sync_status(&self) -> Result<SyncStatusProbe>;
    async fn fetch_changes_since(&self, since: &str) -> Result<SyncData>;
    /// `GET /sync/full` — the whole workspace. An answer without all of it
    /// is an error, so every full merge goes through here.
    async fn fetch_full_snapshot(&self) -> Result<SyncData>;
    /// `GET /users/me/billing` → the account's standing (`None`: unknown).
    async fn fetch_account_standing(&self) -> Result<Option<AccountStanding>>;
    async fn delete_entity(&self, kind: EntityKind, id: &str) -> Result<()>;
    /// `PUT` upsert; returns the server's stored entity when it sent one.
    async fn upsert_entity(
        &self,
        kind: EntityKind,
        id: &str,
        data: UpsertPayload,
    ) -> Result<Option<serde_json::Value>>;
    /// Whether a request is renewing the sign-in: see [`until`].
    fn is_refreshing(&self) -> bool {
        false
    }
}

/// `work`, dropped at the deadline (`None`), but never while it renews the
/// sign-in: the server may have replaced the refresh token already, and losing
/// the new one signs the user out. That request has its own time limit.
async fn until<T>(
    deadline: tokio::time::Instant,
    remote: &dyn RemoteSyncApi,
    work: impl Future<Output = T>,
) -> Option<T> {
    let mut work = std::pin::pin!(work);
    if let Ok(done) = tokio::time::timeout_at(deadline, &mut work).await {
        return Some(done);
    }
    if !remote.is_refreshing() {
        return None;
    }
    std::future::poll_fn(|cx| match work.as_mut().poll(cx) {
        Poll::Ready(done) => Poll::Ready(Some(done)),
        Poll::Pending if remote.is_refreshing() => Poll::Pending,
        Poll::Pending => Poll::Ready(None),
    })
    .await
}

#[async_trait::async_trait]
impl RemoteSyncApi for Client {
    fn is_refreshing(&self) -> bool {
        Self::is_refreshing(self)
    }

    async fn check_sync_status(&self) -> Result<SyncStatusProbe> {
        Self::check_sync_status(self).await
    }

    async fn fetch_changes_since(&self, since: &str) -> Result<SyncData> {
        Self::fetch_changes_since(self, since).await
    }

    async fn fetch_full_snapshot(&self) -> Result<SyncData> {
        Self::fetch_sync_data(self).await?.require_full()
    }

    async fn fetch_account_standing(&self) -> Result<Option<AccountStanding>> {
        Self::fetch_account_standing(self).await
    }

    async fn delete_entity(&self, kind: EntityKind, id: &str) -> Result<()> {
        Self::delete_entity(self, kind, id).await
    }

    async fn upsert_entity(
        &self,
        kind: EntityKind,
        id: &str,
        data: UpsertPayload,
    ) -> Result<Option<serde_json::Value>> {
        Self::upsert_entity::<serde_json::Value, _>(self, kind, id, data)
            .await
            .map(Some)
    }
}

/// Background sync service that runs as a tokio task.
pub(crate) struct SyncService {
    store: Arc<Mutex<Store>>,
    remote: Arc<dyn RemoteSyncApi>,
    /// [`Self::load_state`] failed.
    state_unknown: bool,
    last_etag: Option<String>,
    last_sync_time: Option<String>,
    /// Trash retention window last advertised by the server, if ever.
    trash_retention_days: Option<u32>,
    /// The rank epoch the local data was last synchronised with.
    rank_epoch: Option<char>,
    /// A newer epoch seen on the status poll, awaiting a resync.
    pending_epoch: Option<char>,
    /// The data generation the local data was last synchronised with.
    data_generation: Option<u64>,
    /// A new data generation seen on the status poll, awaiting a resync.
    pending_generation: Option<u64>,
    /// The [`STORE_SHAPE`] the cached rows were pulled in; older → one
    /// full-snapshot resync.
    store_shape: u32,
    /// Shared with the TUI: held while a rank epoch resync runs.
    rank_gate: RankGate,
    /// The plans capability gate (`cli-plans` D1): the last pull carried a
    /// `plans` key. Off → plans are neither merged nor pushed.
    plans_enabled: bool,
    /// What the account may do; anything but full stops the push.
    account: AccountStanding,
    /// A 402 the last push pass hit (`push_changes` takes `&self`), awaiting
    /// `sync_cycle`.
    account_refusal: std::sync::Mutex<Option<AccountStanding>>,
    /// The last status poll's `ETag` matched ours: the store is current.
    etag_matched: bool,
    /// The TUI was last told of unsynced rows (or couldn't be told how a
    /// pass went), so the next pass reports even if it had nothing to do.
    push_trouble: AtomicBool,
    /// Whether the session is lost, and whether the TUI knows.
    session: std::sync::Mutex<session::SessionWatch>,
    /// Rows whose requests ended earlier passes: they go last, or wait.
    late_rows: std::sync::Mutex<queue::LateRows>,
    /// How long one request of a push pass may take.
    request_timeout: std::time::Duration,
    /// How long a pass may go on starting requests.
    pass_timeout: std::time::Duration,
    /// Resyncs put off in a row because rows did not get through.
    resyncs_deferred: u32,
    /// The app has quit: only what is left to push still matters.
    quitting: Arc<AtomicBool>,
    /// [`QUIT_TIMEOUT`], shorter in tests.
    quit_timeout: std::time::Duration,
}

impl SyncService {
    pub(crate) fn new(store: Arc<Mutex<Store>>, remote: Arc<dyn RemoteSyncApi>) -> Self {
        Self {
            store,
            remote,
            state_unknown: false,
            last_etag: None,
            last_sync_time: None,
            trash_retention_days: None,
            rank_epoch: None,
            pending_epoch: None,
            data_generation: None,
            pending_generation: None,
            store_shape: STORE_SHAPE,
            rank_gate: RankGate::new(),
            plans_enabled: false,
            account: AccountStanding::Full,
            account_refusal: std::sync::Mutex::new(None),
            etag_matched: false,
            push_trouble: AtomicBool::new(false),
            session: std::sync::Mutex::default(),
            late_rows: std::sync::Mutex::default(),
            request_timeout: push::REQUEST_TIMEOUT,
            pass_timeout: push::PASS_TIMEOUT,
            resyncs_deferred: 0,
            quitting: Arc::default(),
            quit_timeout: QUIT_TIMEOUT,
        }
    }

    /// Start from the standing launch read (billing summary / startup 402).
    #[must_use]
    pub(crate) fn with_account(mut self, standing: AccountStanding) -> Self {
        self.account = standing;
        self
    }

    /// Share the TUI's rank gate so a resync freezes its rank generation.
    #[must_use]
    pub(crate) fn with_rank_gate(mut self, gate: RankGate) -> Self {
        self.rank_gate = gate;
        self
    }

    /// Load persistent sync state from disk. Nothing is synced before that
    /// has worked: saving the defaults would lose what the file says.
    pub(crate) async fn load_state(&mut self) -> Result<()> {
        let store = self.store.lock().await;
        let state = store.load_sync_state()?;
        self.last_etag = state.last_etag;
        self.last_sync_time = state.last_sync_time;
        self.trash_retention_days = state.trash_retention_days;
        self.rank_epoch = state.rank_epoch.as_deref().and_then(parse_rank_epoch);
        self.plans_enabled = state.plans_enabled;
        self.data_generation = state.data_generation;
        // No cursor yet (a fresh store, or a start-up merge that failed)
        // counts as an old shape: the server refuses a delta that reaches
        // back too far, so the first pull must be the full snapshot.
        self.store_shape = if self.last_sync_time.is_some() {
            state.store_shape
        } else {
            0
        };
        self.state_unknown = false;
        Ok(())
    }

    /// Save persistent sync state to disk.
    async fn save_state(&self) -> Result<()> {
        let store = self.store.lock().await;
        store.save_sync_state(&PersistentSyncState {
            last_etag: self.last_etag.clone(),
            last_sync_time: self.last_sync_time.clone(),
            last_full_fetch: None,
            trash_retention_days: self.trash_retention_days,
            rank_epoch: self.rank_epoch.map(String::from),
            plans_enabled: self.plans_enabled,
            data_generation: self.data_generation,
            store_shape: self.store_shape,
            // The store fills in whose data it is.
            ..PersistentSyncState::default()
        })
    }

    /// Record the data generation a status poll reported: the first one is
    /// adopted (nothing to compare, no resync); a different one marks a
    /// resync as pending.
    async fn observe_data_generation(&mut self, reported: Option<u64>) -> Result<()> {
        let Some(reported) = reported else {
            return Ok(());
        };
        match self.data_generation {
            None => {
                info!("[sync] Data generation {reported}");
                self.data_generation = Some(reported);
                self.save_state().await?;
            }
            Some(known) if known != reported => {
                info!("[sync] Data generation moved {known} → {reported}: resync pending");
                self.pending_generation = Some(reported);
            }
            Some(_) => self.pending_generation = None,
        }
        Ok(())
    }

    /// Record the epoch a status poll reported. The first epoch ever seen is
    /// simply remembered (nothing to compare); a different one marks a
    /// resync as pending (spec "CLI Rank Epoch Resync").
    async fn observe_rank_epoch(&mut self, reported: Option<char>) -> Result<()> {
        let Some(reported) = reported else {
            return Ok(());
        };
        match self.rank_epoch {
            None => {
                info!("[sync] Rank epoch {reported}");
                self.rank_epoch = Some(reported);
                self.save_state().await?;
            }
            Some(known) if known != reported => {
                info!("[sync] Rank epoch moved {known} → {reported}: resync pending");
                self.pending_epoch = Some(reported);
            }
            Some(_) => self.pending_epoch = None,
        }
        Ok(())
    }

    /// The bucket of the first pulled task / project / area rank outside the
    /// remembered epoch — a rebalance that landed between the status reply
    /// and the pull — or `None`.
    fn foreign_rank_bucket(&self, data: &SyncData) -> Option<char> {
        let known = self.rank_epoch?;
        data.tasks
            .iter()
            .map(|t| t.order.as_deref())
            .chain(data.projects.iter().map(|p| p.order.as_deref()))
            .chain(data.areas.iter().map(|a| a.order.as_deref()))
            .filter_map(rank_bucket_of)
            .find(|bucket| *bucket != known)
    }

    /// Full resync, for a new rank epoch and / or data generation, or rows
    /// cached in an older [`STORE_SHAPE`]: freeze
    /// rank generation → push every pending change → only once that landed,
    /// merge a full snapshot (rows with unpushed changes are kept or set
    /// aside by the merge; synced rows it lacks are dropped) → remember the
    /// epoch and generation → release. Rows that may still get through defer
    /// the resync to the next poll with local data untouched, but only
    /// [`MAX_RESYNCS_DEFERRED`] times in a row, unless the account holds them;
    /// rows the server refused or that fail validation don't. They would hold
    /// every later pull back for good, and the merge loses none of them. Returns whether the resync completed.
    async fn resync_snapshot(
        &mut self,
        event_tx: &mpsc::Sender<SyncEvent>,
        epoch: Option<char>,
        generation: Option<u64>,
        new_etag: Option<String>,
    ) -> Result<bool> {
        let Some(_freeze) = self.rank_gate.freeze() else {
            debug!("[sync] Resync already running");
            return Ok(false);
        };
        info!(
            "[sync] Resync (rank epoch {:?} → {epoch:?}, data generation {:?} → {generation:?}): \
             pushing pending changes first",
            self.rank_epoch, self.data_generation
        );
        let tally = self.push_changes(event_tx).await?;
        self.adopt_account_refusal(event_tx).await;
        let held = !self.account.allows_writes();
        if tally.put_off > 0 || self.quitting.load(Ordering::Relaxed) {
            debug!("[sync] Resync put off: an undo waits, or the app has quit");
            return Ok(false);
        }
        if tally.failed > 0 && (held || self.resyncs_deferred < MAX_RESYNCS_DEFERRED) {
            self.resyncs_deferred += 1;
            warn!(
                "[sync] Resync deferred: {} pending change(s) did not reach the server",
                tally.failed
            );
            return Ok(false);
        }
        if tally.unsynced() > 0 {
            info!(
                "[sync] Resync goes ahead over {} unsynced change(s)",
                tally.unsynced()
            );
        }
        let Some(snapshot) = self.unless_asked(self.remote.fetch_full_snapshot()).await else {
            info!("[sync] Resync given up: quitting waits for it");
            return Ok(false);
        };
        let snapshot = snapshot?;
        {
            let store = self.store.lock().await;
            let SyncData {
                tasks,
                projects,
                areas,
                tags,
                collections,
                plans,
                server_time,
                ..
            } = snapshot;
            // A tag refused by the push above: its embedded copies too.
            if tally.rejected_tags > 0 {
                store.refresh_embedded_tags(&tags)?;
            }
            store.merge_workspace_from_server(WorkspaceData {
                areas,
                projects,
                tasks,
                tags,
                plans: Vec::new(),
            })?;
            store.merge_snapshot(collections)?;
            self.plans_enabled = plans.is_some();
            if let Some(plans) = plans {
                store.merge_plans_snapshot(plans)?;
            }
            if let Some(server_time) = server_time {
                self.last_sync_time = Some(server_time);
            }
        }
        if let Some(etag) = new_etag {
            self.last_etag = Some(etag);
        }
        if let Some(epoch) = epoch {
            self.rank_epoch = Some(epoch);
            self.pending_epoch = None;
        }
        if let Some(generation) = generation {
            self.data_generation = Some(generation);
            self.pending_generation = None;
        }
        self.store_shape = STORE_SHAPE;
        self.resyncs_deferred = 0;
        self.save_state().await?;
        info!("[sync] Resynced (rank epoch {epoch:?}, data generation {generation:?})");
        notify_reload(event_tx).await;
        Ok(true)
    }

    /// Adopt a retention window advertised by the server: persist it and
    /// hand it to the store so the next workspace load sweeps with it.
    async fn adopt_trash_retention(&mut self, days: u32) -> Result<()> {
        if self.trash_retention_days == Some(days) {
            return Ok(());
        }
        info!("[sync] Server trash retention window: {days} days");
        self.trash_retention_days = Some(days);
        self.store.lock().await.set_trash_retention_days(days);
        self.save_state().await
    }

    /// Check if the server has changes via HEAD /api/sync/status.
    ///
    /// Returns the new `ETag` when the server changed. The cached `ETag` is only
    /// updated after the corresponding fetch/merge succeeds, so failed merges
    /// are retried on the next cycle.
    async fn check_for_changes(&mut self) -> Result<Option<String>> {
        debug!("[sync] Checking for server changes (HEAD /api/sync/status)...");
        let probe = self.remote.check_sync_status().await?;
        self.note_session_works();
        if let Some(days) = probe.trash_retention_days {
            self.adopt_trash_retention(days).await?;
        }
        self.observe_rank_epoch(probe.rank_epoch).await?;
        self.observe_data_generation(probe.data_generation).await?;
        let etag = probe.etag;
        self.etag_matched =
            matches!((&self.last_etag, &etag), (Some(last), Some(current)) if last == current);
        debug!(
            "[sync] Server ETag: {:?}, local ETag: {:?}",
            etag, self.last_etag
        );

        match (&self.last_etag, &etag) {
            (Some(last), Some(current)) if last == current => {
                debug!("[sync] ETags match — no server changes");
                Ok(None)
            }
            (_, Some(new_etag)) => {
                info!("[sync] ETag changed to {new_etag:?} — server has updates");
                Ok(Some(new_etag.clone()))
            }
            (_, None) => {
                debug!("[sync] No ETag from server");
                Ok(None)
            }
        }
    }

    /// Fetch delta from server and merge into local store. A delta carrying
    /// ranks from another bucket (a rebalance that landed since the status
    /// poll) is not merged: it hands over to the rank epoch resync. Returns
    /// whether the store is now current (a deferred resync leaves it stale).
    async fn fetch_and_merge(
        &mut self,
        event_tx: &mpsc::Sender<SyncEvent>,
        new_etag: Option<String>,
    ) -> Result<bool> {
        let since = self
            .last_sync_time
            .as_deref()
            .unwrap_or("1970-01-01T00:00:00Z");
        debug!("Fetching changes since {since}");

        let sync_data = self.remote.fetch_changes_since(since).await?;
        if let Some(bucket) = self.foreign_rank_bucket(&sync_data) {
            info!("[sync] Pulled ranks from bucket {bucket}: rank epoch resync");
            self.pending_epoch = Some(bucket);
            let generation = self.pending_generation;
            return self
                .resync_snapshot(event_tx, Some(bucket), generation, new_etag)
                .await;
        }
        // The gate follows every pull: a server that stops sending `plans`
        // (a rollback) turns plan features off again.
        self.plans_enabled = sync_data.plans.is_some();
        let plans = sync_data.plans.unwrap_or_default();
        let has_changes = !sync_data.tasks.is_empty()
            || !sync_data.projects.is_empty()
            || !sync_data.areas.is_empty()
            || !sync_data.tags.is_empty()
            || !sync_data.collections.is_empty()
            || !plans.is_empty();

        debug!(
            "[sync] Delta received: {} tasks, {} projects, {} areas, {} tags, {} collections",
            sync_data.tasks.len(),
            sync_data.projects.len(),
            sync_data.areas.len(),
            sync_data.tags.len(),
            sync_data.collections.len()
        );

        if has_changes {
            debug!("[sync] Merging server changes into local store...");
            let store = self.store.lock().await;
            if !sync_data.areas.is_empty() {
                store.merge_delta(sync_data.areas)?;
            }
            if !sync_data.projects.is_empty() {
                store.merge_delta(sync_data.projects)?;
            }
            if !sync_data.tags.is_empty() {
                store.merge_delta(sync_data.tags)?;
            }
            if !sync_data.tasks.is_empty() {
                store.merge_delta(sync_data.tasks)?;
                store.strip_deleted_tags()?;
            }
            if !sync_data.collections.is_empty() {
                store.merge_delta(sync_data.collections)?;
            }
            if !plans.is_empty() {
                store.merge_plans_delta(plans)?;
            }
            drop(store);

            notify_reload(event_tx).await;
        } else {
            debug!("[sync] No changes to merge");
        }

        if let Some(server_time) = sync_data.server_time {
            self.last_sync_time = Some(server_time);
        }
        if let Some(etag) = new_etag {
            self.last_etag = Some(etag);
        }

        self.save_state().await?;
        Ok(true)
    }

    /// Run the sync loop until a Shutdown command is received.
    pub(crate) async fn run(
        mut self,
        mut cmd_rx: mpsc::Receiver<SyncCommand>,
        event_tx: mpsc::Sender<SyncEvent>,
    ) {
        info!("Sync service started ({SYNC_INTERVAL_SECS}s interval)");

        if let Err(e) = self.load_state().await {
            warn!("Failed to load sync state: {e:#}");
            self.state_unknown = true;
        }

        let mut changed = false;
        loop {
            // A change made during the last cycle starts the next at once.
            if !changed {
                let interval = tokio::time::Duration::from_secs(SYNC_INTERVAL_SECS);
                tokio::select! {
                    () = tokio::time::sleep(interval) => {}
                    cmd = cmd_rx.recv() => {
                        if !matches!(cmd, Some(SyncCommand::EntityChanged)) {
                            let deadline = tokio::time::Instant::now() + self.quit_timeout;
                            return self.final_push(&event_tx, deadline).await;
                        }
                        debug!("Entity changed, pushing...");
                    }
                }
            }
            changed = match self.cycle_until_quit(&mut cmd_rx, &event_tx).await {
                CycleEnd::Done { changed } => changed,
                CycleEnd::Quit { deadline } => return self.final_push(&event_tx, deadline).await,
            };
        }
    }

    /// Run a sync cycle while listening for commands. Quitting lets a push
    /// that is running go on until the deadline, and drops the rest: like a
    /// crash, that loses nothing, and no pull renews the sign-in for nothing.
    async fn cycle_until_quit(
        &mut self,
        cmd_rx: &mut mpsc::Receiver<SyncCommand>,
        event_tx: &mpsc::Sender<SyncEvent>,
    ) -> CycleEnd {
        let quit_timeout = self.quit_timeout;
        let remote = self.remote.clone();
        let quitting = self.quitting.clone();
        let gate = self.store.lock().await.push_gate().clone();
        let mut changed = false;
        let cycle = self.sync_cycle(event_tx);
        tokio::pin!(cycle);
        loop {
            tokio::select! {
                () = &mut cycle => return CycleEnd::Done { changed },
                cmd = cmd_rx.recv() => {
                    if matches!(cmd, Some(SyncCommand::EntityChanged)) {
                        changed = true;
                        continue;
                    }
                    quitting.store(true, Ordering::Relaxed);
                    let now = tokio::time::Instant::now();
                    let deadline = now + quit_timeout;
                    let ends = if gate.is_up() { deadline } else { now };
                    if until(ends, remote.as_ref(), cycle).await.is_none() {
                        warn!("[sync] Quit while a sync was running; it was cut off");
                    }
                    return CycleEnd::Quit { deadline };
                }
            }
        }
    }

    /// The push on quit, cut off at the deadline.
    async fn final_push(&self, event_tx: &mpsc::Sender<SyncEvent>, deadline: tokio::time::Instant) {
        info!("Sync service shutting down");
        if tokio::time::Instant::now() >= deadline {
            return;
        }
        // The app is gone: nothing waits for this push.
        self.store.lock().await.push_gate().thank();
        match until(deadline, self.remote.as_ref(), self.push_changes(event_tx)).await {
            Some(Ok(_)) => {}
            Some(Err(e)) => warn!("Final push failed: {e}"),
            None => warn!("Final push cut off: the server is too slow"),
        }
    }

    async fn sync_cycle(&mut self, event_tx: &mpsc::Sender<SyncEvent>) {
        if self.may_sync().await {
            self.push_and_pull(event_tx).await;
        }
        self.report_session(event_tx);
        self.signal_set_aside(event_tx).await;
    }

    /// One sync cycle: push local changes, then poll the status — a new rank
    /// epoch hands over to the resync, a new `ETag` to the delta pull. A
    /// lapsed account re-reads its standing first; a locked one stops there.
    async fn push_and_pull(&mut self, event_tx: &mpsc::Sender<SyncEvent>) {
        self.refresh_account(event_tx).await;
        if !self.account.allows_pull() {
            debug!("[sync] Account locked: sync paused");
            return;
        }
        if self.quitting.load(Ordering::Relaxed) {
            return;
        }
        let pushed = self.push_changes(event_tx).await;
        // What is left of the time belongs to the final push; the next start
        // pulls anyway.
        if self.quitting.load(Ordering::Relaxed) {
            return;
        }
        self.adopt_account_refusal(event_tx).await;
        match pushed {
            Ok(tally) if tally.rejected > 0 => self.recover_refused(event_tx, tally).await,
            Ok(_) => {}
            Err(e) => warn!("Push failed: {e}"),
        }

        match self.check_for_changes().await {
            // A new rank epoch or data generation replaces the delta pull
            // with a resync.
            Ok(new_etag) if self.pending_epoch.is_some() || self.pending_generation.is_some() => {
                let (epoch, generation) = (self.pending_epoch, self.pending_generation);
                match self
                    .resync_snapshot(event_tx, epoch, generation, new_etag)
                    .await
                {
                    Ok(true) => notify_store_current(event_tx),
                    Ok(false) => {}
                    Err(e) => {
                        self.note_session_error(&e);
                        warn!("Resync failed (retried next poll): {e}");
                    }
                }
            }
            // Rows cached in an older shape: a resync too, but one that
            // can't land yet (a push still pending, a held account) must not
            // stop the delta pulls; it is retried next poll.
            Ok(new_etag) if self.store_shape < STORE_SHAPE => {
                match self
                    .resync_snapshot(event_tx, None, None, new_etag.clone())
                    .await
                {
                    Ok(true) => notify_store_current(event_tx),
                    Ok(false) => self.pull_if_changed(event_tx, new_etag).await,
                    Err(e) => {
                        self.note_session_error(&e);
                        warn!("Store-shape resync failed (retried next poll): {e}");
                        self.pull_if_changed(event_tx, new_etag).await;
                    }
                }
            }
            Ok(new_etag) => self.pull_if_changed(event_tx, new_etag).await,
            Err(e) if self.adopt_read_refusal(event_tx, &e).await => {}
            Err(e) => {
                self.note_session_error(&e);
                debug!("Check for changes failed (offline?): {e}");
            }
        }
    }

    /// The status poll's outcome without a resync: a new `ETag` pulls the
    /// delta; none means the store is current if the `ETag` matched.
    async fn pull_if_changed(
        &mut self,
        event_tx: &mpsc::Sender<SyncEvent>,
        new_etag: Option<String>,
    ) {
        match new_etag {
            Some(new_etag) => match self.fetch_and_merge(event_tx, Some(new_etag)).await {
                Ok(true) => notify_store_current(event_tx),
                Ok(false) => {}
                Err(e) => {
                    self.note_session_error(&e);
                    warn!("Fetch/merge failed: {e}");
                }
            },
            None => {
                debug!("No server changes");
                if self.etag_matched {
                    notify_store_current(event_tx);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
