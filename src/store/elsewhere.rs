//! Whether another process has changed the store's files, so that a window
//! shows it.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use super::Store;
use crate::core::entity::EntityKind;

/// Tells one version of a file from the next: each is a new file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    inode: u64,
}

impl Stamp {
    /// `None`: there is no such file.
    fn of(path: &Path) -> Option<Self> {
        let meta = path.metadata().ok()?;
        Some(Self {
            modified: meta.modified().ok(),
            len: meta.len(),
            #[cfg(unix)]
            inode: std::os::unix::fs::MetadataExt::ino(&meta),
        })
    }
}

/// The versions this process has read or written.
#[derive(Debug, Default)]
pub(super) struct Versions(Mutex<Known>);

#[derive(Debug, Default)]
struct Known {
    files: HashMap<EntityKind, Option<Stamp>>,
    /// One was not what this process had left, and the window doesn't know.
    changed: bool,
}

impl Store {
    /// `kind`'s file is about to be read or was just written, by this
    /// process, which has the data lock.
    pub(super) fn note_version(&self, kind: EntityKind, own_write: bool) {
        let stamp = Stamp::of(&self.entity_path(kind));
        let mut known = self
            .versions
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let before = known.files.insert(kind, stamp);
        known.changed |= !own_write && before.is_some_and(|before| before != stamp);
    }

    /// Whether another process has changed something since this was last
    /// asked. Takes no lock: a change that is under way is seen the next time.
    pub(crate) fn take_changed_elsewhere(&self) -> bool {
        let mut known = self
            .versions
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut changed = std::mem::take(&mut known.changed);
        for (kind, seen) in &mut known.files {
            let stamp = Stamp::of(&self.entity_path(*kind));
            changed |= *seen != stamp;
            *seen = stamp;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Task;

    fn task(id: &str) -> Task {
        Task {
            id: id.into(),
            title: id.into(),
            ..Task::default()
        }
    }

    #[test]
    fn only_what_another_process_wrote_counts() {
        let dir = tempfile::TempDir::new().unwrap();
        let open = || Store::new_at(dir.path().to_path_buf()).unwrap();
        let (ours, theirs) = (open(), open());
        ours.load_workspace().unwrap();
        ours.add_entity(task("a")).unwrap();
        assert!(!ours.take_changed_elsewhere());

        theirs.add_entity(task("b")).unwrap();
        // The sync reads it before the window asks.
        ours.load_workspace().unwrap();
        assert!(ours.take_changed_elsewhere());
        assert!(!ours.take_changed_elsewhere(), "once");

        theirs.add_entity(task("c")).unwrap();
        assert!(ours.take_changed_elsewhere());
        let mut batch = ours.batch();
        batch.add(task("d")).unwrap();
        batch.commit().unwrap();
        assert!(!ours.take_changed_elsewhere());
    }
}
