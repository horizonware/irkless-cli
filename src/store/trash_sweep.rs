//! Trash eviction on the local store: the age-concealment sweep run on every
//! workspace load, and the Empty Trash follow-up. Split out of `store.rs`
//! (over its size budget); both only ever drop rows locally and never queue a
//! `DELETE` — the server purges on its own clock.

use super::{Store, StoredEntity, SyncState, WithSync};
use crate::models::{Project, Task};
use crate::query::trash;
use anyhow::Result;

impl Store {
    /// Both sweeps at once, returning the number of rows removed.
    #[cfg(test)]
    pub(crate) fn sweep_expired_trash(&self, now: chrono::DateTime<chrono::Utc>) -> Result<usize> {
        let tasks = self.load_swept_tasks(now)?.1;
        let projects = self.load_swept_projects(now)?.1;
        Ok(tasks + projects)
    }

    /// Age concealment (D8): drop trashed tasks/projects whose `trashed_at`
    /// is older than the retention window from the local store **without**
    /// queueing a `DELETE`. Only `Synced` rows are eligible: the CLI stamps a
    /// provisional `trashed_at` the moment it trashes, so a row trashed
    /// offline must stay until its push has landed, or the server would
    /// never learn of the trash (D-11). Unstamped rows are never swept either.
    ///
    /// Returns the tasks file after the sweep, from the one parse that swept
    /// it, plus the number of rows removed.
    pub(super) fn load_swept_tasks(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<(Vec<WithSync<Task>>, usize)> {
        let days = self.trash_retention_days;
        self.load_swept(|e: &WithSync<Task>| {
            is_sweepable(
                e,
                e.entity.is_trashed,
                e.entity.trashed_at.as_deref(),
                now,
                days,
            )
        })
    }

    /// `load_swept_tasks` for the projects file.
    pub(super) fn load_swept_projects(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<(Vec<WithSync<Project>>, usize)> {
        let days = self.trash_retention_days;
        self.load_swept(|e: &WithSync<Project>| {
            is_sweepable(
                e,
                e.entity.is_trashed,
                e.entity.trashed_at.as_deref(),
                now,
                days,
            )
        })
    }

    /// Drop every trashed task and project from the local store without
    /// queueing a `DELETE` for any of them — the Empty Trash follow-up once
    /// the server has already removed them. Returns the number removed.
    pub(crate) fn remove_all_trashed(&self) -> Result<usize> {
        let _held = self.hold()?;
        let tasks = self.sweep_kind::<Task>(|e| e.entity.is_trashed)?;
        let projects = self.sweep_kind::<Project>(|e| e.entity.is_trashed)?;
        Ok(tasks + projects)
    }

    fn sweep_kind<T: StoredEntity>(&self, doomed: impl Fn(&WithSync<T>) -> bool) -> Result<usize> {
        Ok(self.load_swept(doomed)?.1)
    }

    /// Load one entity file, drop the `doomed` rows and rewrite the file only
    /// when something went. Returns the kept rows and the number removed.
    fn load_swept<T: StoredEntity>(
        &self,
        doomed: impl Fn(&WithSync<T>) -> bool,
    ) -> Result<(Vec<WithSync<T>>, usize)> {
        let _held = self.hold()?;
        let mut entities: Vec<WithSync<T>> = self.load()?;
        let before = entities.len();
        entities.retain(|e| !doomed(e));
        let removed = before - entities.len();
        if removed > 0 {
            self.save(&entities)?;
        }
        Ok((entities, removed))
    }
}

/// The eviction predicate: trashed, fully synced, and stamped past the window.
fn is_sweepable<T>(
    row: &WithSync<T>,
    is_trashed: bool,
    trashed_at: Option<&str>,
    now: chrono::DateTime<chrono::Utc>,
    days: u32,
) -> bool {
    is_trashed
        && row.sync.sync_state == SyncState::Synced
        && trash::is_expired(trashed_at, now, days)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{make_task, test_store};
    use super::*;

    fn trashed(id: &str, age_days: i64) -> WithSync<Task> {
        let mut t = WithSync::new_synced(make_task(id, id));
        t.entity.is_trashed = true;
        t.entity.trashed_at =
            Some((chrono::Utc::now() - chrono::Duration::days(age_days)).to_rfc3339());
        t
    }

    #[test]
    fn load_workspace_keeps_trashed_rows_but_sweeps_expired_ones() {
        let (store, _tmp) = test_store();
        let live = WithSync::new_synced(make_task("live", "Live"));
        let fresh = trashed("fresh", 3);
        let mut unstamped = WithSync::new_synced(make_task("unstamped", "Unstamped"));
        unstamped.entity.is_trashed = true;
        unstamped.sync.mark_updated();
        let expired = trashed("expired", 31);
        store.save(&[live, fresh, unstamped, expired]).unwrap();

        let ws = store.load_workspace().unwrap();
        let ids: Vec<&str> = ws.tasks.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(
            ids,
            ["live", "fresh", "unstamped"],
            "trashed rows flow, expired gone"
        );

        // Gone from disk too, and nothing queued for sync: no Deleted tombstone.
        let on_disk: Vec<WithSync<Task>> = store.load::<Task>().unwrap();
        assert!(on_disk.iter().all(|e| e.entity.id != "expired"));
        assert!(
            on_disk
                .iter()
                .all(|e| e.sync.sync_state != SyncState::Deleted),
            "sweep must never queue a DELETE"
        );
        let pending: Vec<WithSync<Task>> = store.get_needing_sync().unwrap();
        assert_eq!(pending.len(), 1, "only the unstamped local trash is dirty");
        assert_eq!(pending[0].entity.id, "unstamped");
    }

    #[test]
    fn a_partial_load_sweeps_what_it_reads_and_skips_the_rest() {
        let (store, tmp) = test_store();
        store
            .save(&[
                WithSync::new_synced(make_task("live", "Live")),
                trashed("old", 31),
            ])
            .unwrap();
        // Unreadable on purpose: a tasks-only load must never open it.
        std::fs::write(tmp.path().join("projects.json"), "{").unwrap();
        let tasks_only = crate::core::workspace::WorkspaceKinds {
            tasks: true,
            projects: false,
            areas: false,
            tags: false,
            plans: false,
        };

        let ws = store.load_workspace_kinds(tasks_only).unwrap();

        let ids: Vec<&str> = ws.tasks.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["live"], "the age sweep still runs on a partial load");
        let on_disk: Vec<WithSync<Task>> = store.load::<Task>().unwrap();
        assert_eq!(on_disk.len(), 1, "and the swept row is gone from disk");
        assert!(ws.projects.is_empty() && ws.areas.is_empty() && ws.tags.is_empty());
        assert!(
            store.load_workspace().is_err(),
            "a full load does read projects"
        );
    }

    #[test]
    fn sweep_honours_configured_retention_window() {
        let (mut store, _tmp) = test_store();
        store.save(&[trashed("t1", 10)]).unwrap();

        assert_eq!(store.sweep_expired_trash(chrono::Utc::now()).unwrap(), 0);
        store.set_trash_retention_days(7);
        assert_eq!(store.sweep_expired_trash(chrono::Utc::now()).unwrap(), 1);
        assert!(store.load_workspace().unwrap().tasks.is_empty());
    }

    #[test]
    fn offline_trash_past_the_window_survives_until_pushed() {
        let (store, _tmp) = test_store();
        let mut offline = trashed("offline", 45);
        offline.sync.mark_updated();
        let mut created = trashed("created", 45);
        created.sync = crate::core::sync_metadata::SyncMetadata::new_created();
        let mut project = WithSync::new_synced(Project {
            id: "p1".to_string(),
            ..Project::default()
        });
        project.entity.is_trashed = true;
        project.entity.trashed_at =
            Some((chrono::Utc::now() - chrono::Duration::days(45)).to_rfc3339());
        project.sync.mark_updated();
        store.save(&[offline, created]).unwrap();
        store.save(&[project]).unwrap();

        let ws = store.load_workspace().unwrap();
        assert_eq!(ws.tasks.len(), 2, "unpushed trashes are never swept");
        assert_eq!(ws.projects.len(), 1);

        // Push acknowledged → synced → the next load conceals them.
        store.mark_synced::<Task>("offline").unwrap();
        store.mark_synced::<Project>("p1").unwrap();
        let ws = store.load_workspace().unwrap();
        let ids: Vec<&str> = ws.tasks.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["created"]);
        assert!(ws.projects.is_empty());
    }

    #[test]
    fn remove_all_trashed_ignores_sync_state() {
        let (store, _tmp) = test_store();
        let mut dirty = trashed("dirty", 1);
        dirty.sync.mark_updated();
        let live = WithSync::new_synced(make_task("live", "Live"));
        store.save(&[dirty, trashed("clean", 1), live]).unwrap();
        assert_eq!(store.remove_all_trashed().unwrap(), 2);
        let on_disk: Vec<WithSync<Task>> = store.load::<Task>().unwrap();
        assert_eq!(on_disk.len(), 1);
    }
}
