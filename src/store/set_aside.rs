//! Unsynced changes the store can't keep in place (the server refused the
//! write, or no longer has the row) are copied to a private JSON Lines file
//! beside the data before the row is dropped, so they can be recovered by
//! hand: one record per line, holding the whole row.
//!
//! The file is only ever appended to. Once it has grown past
//! [`MAX_BYTES`] it takes nothing more, and the rows stay in the store
//! instead: bounded, without discarding anything.

use super::{RefusedOutcome, Store, StoredEntity, WithSync, unchanged_since_push};
use crate::fs_security::set_private_file_permissions;
use anyhow::{Context, Result};
use serde::Serialize;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

const FILE_NAME: &str = "set_aside.jsonl";

/// Size at which the file is full. One batch may overshoot it, so a merge
/// that sets many rows aside at once is never split.
pub(super) const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Record<'a> {
    set_aside_at: &'a str,
    kind: &'a str,
    reason: &'a str,
    row: serde_json::Value,
}

/// The status-line / stderr words for `count` changes set aside in `path`.
fn set_aside_notice(count: usize, path: &Path) -> String {
    let what = if count == 1 {
        "1 change".to_string()
    } else {
        format!("{count} changes")
    };
    format!("{what} couldn't be synced; a copy is in {}", path.display())
}

impl Store {
    pub(crate) fn set_aside_path(&self) -> PathBuf {
        self.data_dir.join(FILE_NAME)
    }

    /// Copy `rows` to the set-aside file. `Ok(true)`: they are all in it, and
    /// the caller may drop them. `Ok(false)`: the file is full; like an error,
    /// the caller must keep the rows. A row already in the file is not
    /// written twice.
    pub(super) fn set_aside<T: StoredEntity>(
        &self,
        rows: &[WithSync<T>],
        reason: &str,
    ) -> Result<bool> {
        let path = self.set_aside_path();
        let existing = match fs::read(&path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
            Err(e) => {
                return Err(e).with_context(|| format!("Failed to read {}", path.display()));
            }
        };
        let now = chrono::Utc::now().to_rfc3339();
        let mut lines = String::new();
        // A hand edit or a cut-off write may have left no final newline.
        if !existing.is_empty() && !existing.ends_with('\n') {
            lines.push('\n');
        }
        let mut added = 0;
        for row in rows {
            let row = serde_json::to_value(row).context("Failed to serialize a set-aside row")?;
            if existing.contains(&row.to_string()) {
                continue;
            }
            let record = Record {
                set_aside_at: &now,
                kind: T::KIND.as_store_name(),
                reason,
                row,
            };
            lines.push_str(
                &serde_json::to_string(&record).context("Failed to serialize a set-aside row")?,
            );
            lines.push('\n');
            added += 1;
        }
        if added == 0 {
            return Ok(true);
        }
        if existing.len() >= MAX_BYTES {
            log::warn!(
                "{} is full; keeping {added} unsynced {} in the store",
                path.display(),
                T::KIND.as_store_name()
            );
            return Ok(false);
        }
        append_private(&path, &lines)
            .with_context(|| format!("Failed to write {}", path.display()))?;
        log::warn!(
            "Set aside {added} unsynced {} in {}: {reason}",
            T::KIND.as_store_name(),
            path.display()
        );
        Ok(true)
    }

    /// Take a row whose push the server refused out of the store, once it is
    /// copied to the set-aside file. Only while it is still what was pushed:
    /// a newer local write has not been refused yet, so it stays.
    pub(crate) fn set_aside_refused<T: StoredEntity>(
        &self,
        pushed: &T,
        reason: &str,
    ) -> Result<RefusedOutcome> {
        let mut entities: Vec<WithSync<T>> = self.load()?;
        let Some(pos) = entities.iter().position(|e| e.entity.id() == pushed.id()) else {
            return Ok(RefusedOutcome::Missing);
        };
        if !unchanged_since_push(&entities[pos], pushed)?
            || !self.set_aside(
                &entities[pos..=pos],
                &format!("refused by the server: {reason}"),
            )?
        {
            return Ok(RefusedOutcome::Kept);
        }
        entities.remove(pos);
        self.save(&entities)?;
        Ok(RefusedOutcome::SetAside)
    }

    /// Count `n` set-aside changes the user has yet to be told about.
    pub(crate) fn note_set_aside(&self, n: usize) {
        self.set_aside_unreported.fetch_add(n, Ordering::Relaxed);
    }

    /// The changes set aside since the last call; the caller tells the user.
    pub(crate) fn take_set_aside_count(&self) -> usize {
        self.set_aside_unreported.swap(0, Ordering::Relaxed)
    }

    /// [`set_aside_notice`] for the changes nobody has been told about yet.
    pub(crate) fn take_set_aside_notice(&self) -> Option<String> {
        match self.take_set_aside_count() {
            0 => None,
            n => Some(set_aside_notice(n, &self.set_aside_path())),
        }
    }
}

/// Append to `path`, private from its creation on, and flush it to disk: the
/// caller drops its own copy next.
fn append_private(path: &Path, text: &str) -> Result<()> {
    let mut options = OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    set_private_file_permissions(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests;
