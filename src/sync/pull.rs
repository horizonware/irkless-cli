//! The delta pull: `GET /sync/changes` from the cursor, page by page.
//!
//! The server caps a delta per kind and says so (`truncated`), with the time
//! to ask from next (`nextSince`). The cursor never passes rows that didn't
//! arrive: a cut-off page moves it to `nextSince` at most, and only the last
//! page completes the pull (`serverTime` and the `ETag`). A pull that stops
//! part way, by an error, a crash or a quit, goes on from there next time.

use super::*;
use chrono::{DateTime, FixedOffset};

/// Pages taken in one pull. The next poll goes on from the last one.
pub(super) const MAX_DELTA_PAGES: usize = 100;

/// Where a page leaves the pull.
enum After {
    Complete,
    More(String),
    /// Cut off, without a later time to go on from.
    Stuck,
}

fn instant(time: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(time).ok()
}

fn after(since: &str, page: &SyncData) -> After {
    if !page.truncated {
        return After::Complete;
    }
    let next = page.next_since.as_deref();
    match (next, next.and_then(instant), instant(since)) {
        (Some(next), Some(to), Some(from)) if to > from => After::More(next.to_string()),
        _ => After::Stuck,
    }
}

/// The earlier of two times; one that can't be read doesn't count.
fn earlier(a: String, b: Option<&String>) -> String {
    match b {
        Some(b) if instant(b) < instant(&a) && instant(b).is_some() => b.clone(),
        _ => a,
    }
}

impl SyncService {
    /// Fetch what changed on the server and merge it into the local store. A
    /// page carrying ranks from another bucket (a rebalance that landed since
    /// the status poll) is not merged: it hands over to the rank epoch
    /// resync, as a cut-off page that leads nowhere does to a full snapshot.
    /// Returns whether the store is now current (a deferred resync or a pull
    /// with pages left leaves it stale).
    pub(super) async fn fetch_and_merge(
        &mut self,
        event_tx: &mpsc::Sender<SyncEvent>,
        new_etag: Option<String>,
    ) -> Result<bool> {
        let mut since = self
            .last_sync_time
            .clone()
            .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string());
        // The first page's: what changes while later pages load is sent again.
        let mut server_time: Option<String> = None;

        for _ in 0..MAX_DELTA_PAGES {
            debug!("Fetching changes since {since}");
            let page = self.remote.fetch_changes_since(&since).await?;
            if let Some(bucket) = self.foreign_rank_bucket(&page) {
                info!("[sync] Pulled ranks from bucket {bucket}: rank epoch resync");
                self.pending_epoch = Some(bucket);
                let generation = self.pending_generation;
                return self
                    .resync_snapshot(event_tx, Some(bucket), generation, new_etag)
                    .await;
            }
            let after = after(&since, &page);
            server_time = server_time.or_else(|| page.server_time.clone());
            self.merge_page(event_tx, page).await?;

            match after {
                After::Complete => {
                    if server_time.is_some() {
                        self.last_sync_time = server_time;
                    }
                    if new_etag.is_some() {
                        self.last_etag = new_etag;
                    }
                    self.save_state().await?;
                    return Ok(true);
                }
                After::More(next) => {
                    info!("[sync] Changes cut off by the server: going on from {next}");
                    self.last_sync_time = Some(earlier(next.clone(), server_time.as_ref()));
                    self.save_state().await?;
                    since = next;
                }
                After::Stuck => {
                    warn!("[sync] Changes cut off with nowhere to go on from: full snapshot");
                    return self.resync_snapshot(event_tx, None, None, new_etag).await;
                }
            }
            if self.quitting.load(Ordering::Relaxed) {
                return Ok(false);
            }
        }
        info!("[sync] Still more changes after {MAX_DELTA_PAGES} pages: the next poll goes on");
        Ok(false)
    }

    /// Merge one page of changes and tell the app to reload.
    async fn merge_page(
        &mut self,
        event_tx: &mpsc::Sender<SyncEvent>,
        page: SyncData,
    ) -> Result<()> {
        // The gate follows every pull: a server that stops sending `plans`
        // (a rollback) turns plan features off again.
        self.plans_enabled = page.plans.is_some();
        let plans = page.plans.unwrap_or_default();
        let has_changes = !page.tasks.is_empty()
            || !page.projects.is_empty()
            || !page.areas.is_empty()
            || !page.tags.is_empty()
            || !page.collections.is_empty()
            || !plans.is_empty();

        debug!(
            "[sync] Delta received: {} tasks, {} projects, {} areas, {} tags, {} collections",
            page.tasks.len(),
            page.projects.len(),
            page.areas.len(),
            page.tags.len(),
            page.collections.len()
        );
        if !has_changes {
            debug!("[sync] No changes to merge");
            return Ok(());
        }

        debug!("[sync] Merging server changes into local store...");
        let store = self.store().await;
        let held = store.hold()?;
        if !page.areas.is_empty() {
            store.merge_delta(page.areas)?;
        }
        if !page.projects.is_empty() {
            store.merge_delta(page.projects)?;
        }
        if !page.tags.is_empty() {
            store.merge_delta(page.tags)?;
        }
        if !page.tasks.is_empty() {
            store.merge_delta(page.tasks)?;
            store.strip_deleted_tags()?;
        }
        if !page.collections.is_empty() {
            store.merge_delta(page.collections)?;
        }
        if !plans.is_empty() {
            store.merge_plans_delta(plans)?;
        }
        drop(held);
        drop(store);

        notify_reload(event_tx).await;
        Ok(())
    }
}
