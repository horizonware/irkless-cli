//! Unsynced changes the store can't keep in place (the server refused the
//! write, or no longer has the row) are copied to a private JSON Lines file
//! beside the data before the row is dropped, so they can be recovered by
//! hand: one record per line, holding the whole row.
//!
//! The file is only ever appended to. Once it has grown past
//! [`MAX_BYTES`] it takes nothing more, and the rows stay in the store
//! instead: bounded, without discarding anything. The same goes for a file
//! that can't be read or written; the user is told why, once.
//!
//! Every process tells its user about what it added itself. Another one may
//! have added to the file in between: that is not marked as told, so should it
//! crash first, the next start still says so (at worst twice).

use super::{RefusedOutcome, Store, StoredEntity, WithSync, unchanged_since_push};
use crate::fs_security::set_private_file_permissions;
use anyhow::{Context, Result};
use serde::Serialize;
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::MutexGuard;

pub(super) const FILE_NAME: &str = "set_aside.jsonl";

/// Beside it: how many of its bytes the user has been told about, so that a
/// crash before the words were shown doesn't lose them.
pub(super) const SEEN_FILE_NAME: &str = "set_aside.seen";

/// Size at which the file is full. One batch may overshoot it, so a merge
/// that sets many rows aside at once is never split.
pub(super) const MAX_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Record<'a> {
    set_aside_at: &'a str,
    kind: &'a str,
    reason: &'a str,
    row: serde_json::Value,
}

/// The status-line / stderr words for changes set aside in `path`: a refused
/// tag with what the server said, the rest counted.
fn set_aside_notice(refused_tags: &[String], count: usize, path: &Path) -> Option<String> {
    let mut parts: Vec<String> = refused_tags
        .iter()
        .map(|message| format!("Server refused the tag: {message}"))
        .collect();
    match count {
        0 => {}
        1 => parts.push("1 change couldn't be synced".to_string()),
        n => parts.push(format!("{n} changes couldn't be synced")),
    }
    let copies = match refused_tags.len() + count {
        0 => return None,
        1 => "a copy is",
        _ => "copies are",
    };
    Some(format!(
        "{}; {copies} in {}",
        parts.join(" · "),
        path.display()
    ))
}

/// The words for changes that can neither be synced nor copied.
fn blocked_notice(why: &str, path: &Path) -> String {
    format!(
        "Some changes can't be synced, nor copied to {} ({why}). They stay in the app; \
         move that file elsewhere to fix it",
        path.display()
    )
}

/// What the user has yet to be told about changes the store couldn't keep.
#[derive(Debug, Default)]
pub(super) struct Notices {
    /// Changes set aside.
    set_aside: usize,
    /// What the server said about each tag set aside because it refused it.
    refused_tags: Vec<String>,
    /// Why changes couldn't be set aside.
    blocked: Option<String>,
    /// The last such reason passed on: said again only once it changes, or
    /// after the file worked in between.
    blocked_told: Option<String>,
    /// The parts of the file, from byte to byte, this process tells of.
    parts: Vec<(u64, u64)>,
}

/// How many bytes of the set-aside file, `length` long, the user knows.
fn seen_in(data_dir: &Path, length: u64) -> u64 {
    fs::read_to_string(data_dir.join(SEEN_FILE_NAME))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        // Shorter than that: the user tidied it up.
        .filter(|seen| *seen <= length)
        .unwrap_or(0)
}

impl Notices {
    /// What the last session set aside but didn't get to say.
    pub(super) fn left_over(data_dir: &Path) -> Self {
        let path = data_dir.join(FILE_NAME);
        let length = fs::metadata(&path).map_or(0, |meta| meta.len());
        let seen = seen_in(data_dir, length);
        if length == seen {
            return Self::default();
        }
        let bytes = fs::read(&path).unwrap_or_default();
        let unseen = usize::try_from(seen).map_or(&[][..], |seen| bytes.get(seen..).unwrap_or(&[]));
        let lines = unseen.split(|b| *b == b'\n');
        Self {
            set_aside: lines.filter(|line| !line.trim_ascii().is_empty()).count(),
            parts: vec![(seen, length)],
            ..Self::default()
        }
    }
}

impl Store {
    /// The user is being told about everything this process knows is in the
    /// file.
    fn mark_seen(&self) {
        let Ok(_held) = self.hold() else {
            return;
        };
        if self.guard.check().is_err() {
            return;
        }
        let Ok(meta) = fs::metadata(self.set_aside_path()) else {
            return;
        };
        let mut seen = seen_in(&self.data_dir, meta.len());
        for (from, to) in &self.notices().parts {
            if (*from..*to).contains(&seen) {
                seen = *to;
            }
        }
        let path = self.data_dir.join(SEEN_FILE_NAME);
        if let Err(e) = super::atomic_write_str(&path, &seen.min(meta.len()).to_string()) {
            log::warn!("The next start may repeat the notice about set-aside changes: {e:#}");
        }
    }

    pub(crate) fn set_aside_path(&self) -> PathBuf {
        self.data_dir.join(FILE_NAME)
    }

    /// Copy `rows` to the set-aside file. `true`: they are all in it, and the
    /// caller may drop them. `false`: the file is full or can't be used; the
    /// caller must keep the rows and carry on, and the user will be told. A
    /// row already in the file is not written twice.
    pub(super) fn set_aside<T: StoredEntity>(&self, rows: &[WithSync<T>], reason: &str) -> bool {
        let copied = self.copy_aside(rows, reason);
        let mut notices = self.notices();
        match copied {
            Ok(()) => {
                notices.blocked_told = None;
                true
            }
            Err(e) => {
                let why = format!("{e:#}");
                log::warn!(
                    "Keeping {} unsynced {} in the store: {why}",
                    rows.len(),
                    T::KIND.as_store_name()
                );
                if notices.blocked_told.as_ref() != Some(&why) {
                    notices.blocked = Some(why.clone());
                    notices.blocked_told = Some(why);
                }
                false
            }
        }
    }

    fn copy_aside<T: StoredEntity>(&self, rows: &[WithSync<T>], reason: &str) -> Result<()> {
        let _held = self.hold()?;
        self.guard.check()?;
        let path = self.set_aside_path();
        let existing = read_unless_full(&path)?;
        let known = rows_in(&existing);
        let now = chrono::Utc::now().to_rfc3339();
        let mut lines = String::new();
        // A hand edit or a cut-off write may have left no final newline.
        if !existing.is_empty() && !existing.ends_with('\n') {
            lines.push('\n');
        }
        let mut added = 0;
        for row in rows {
            let row = serde_json::to_value(row).context("a row can't be written as JSON")?;
            if known.contains(&row.to_string()) {
                continue;
            }
            let record = Record {
                set_aside_at: &now,
                kind: T::KIND.as_store_name(),
                reason,
                row,
            };
            lines.push_str(
                &serde_json::to_string(&record).context("a row can't be written as JSON")?,
            );
            lines.push('\n');
            added += 1;
        }
        if added == 0 {
            return Ok(());
        }
        let from = fs::metadata(&path).map_or(0, |meta| meta.len());
        append_private(&path, &lines).context("it can't be written")?;
        let to = from + lines.len() as u64;
        self.notices().parts.push((from, to));
        log::warn!(
            "Set aside {added} unsynced {} in {}: {reason}",
            T::KIND.as_store_name(),
            path.display()
        );
        Ok(())
    }

    /// Take a row whose push the server refused out of the store, once it is
    /// copied to the set-aside file. Only while it is still what was pushed:
    /// a newer local write has not been refused yet, so it stays.
    pub(crate) fn set_aside_refused<T: StoredEntity>(
        &self,
        pushed: &T,
        reason: &str,
    ) -> Result<RefusedOutcome> {
        let _held = self.hold()?;
        let mut entities: Vec<WithSync<T>> = self.load()?;
        let Some(pos) = entities.iter().position(|e| e.entity.id() == pushed.id()) else {
            return Ok(RefusedOutcome::Missing);
        };
        if !unchanged_since_push(&entities[pos], pushed)?
            || !self.set_aside(
                &entities[pos..=pos],
                &format!("refused by the server: {reason}"),
            )
        {
            return Ok(RefusedOutcome::Kept);
        }
        entities.remove(pos);
        self.save(&entities)?;
        Ok(RefusedOutcome::SetAside)
    }

    fn notices(&self) -> MutexGuard<'_, Notices> {
        // Each use is a few assignments, so the value is whole either way.
        self.notices.lock().unwrap_or_else(|e| {
            log::warn!("notices lock poisoned: {e}");
            e.into_inner()
        })
    }

    /// Count `n` set-aside changes the user has yet to be told about.
    pub(crate) fn note_set_aside(&self, n: usize) {
        self.notices().set_aside += n;
    }

    /// A tag was set aside: what the server said about it, for the user.
    pub(crate) fn note_refused_tag(&self, message: String) {
        self.notices().refused_tags.push(message);
    }

    /// Whether [`Store::take_set_aside_notice`] has anything to say.
    pub(crate) fn has_set_aside_notice(&self) -> bool {
        let notices = self.notices();
        notices.set_aside > 0 || !notices.refused_tags.is_empty() || notices.blocked.is_some()
    }

    /// The words for everything about set-aside changes the user hasn't been
    /// told yet. Only for a caller about to show them: until then they stay
    /// here, for whoever comes next (the TUI, else the exit).
    pub(crate) fn take_set_aside_notice(&self) -> Option<String> {
        let (refused_tags, count, blocked) = {
            let mut notices = self.notices();
            (
                std::mem::take(&mut notices.refused_tags),
                std::mem::take(&mut notices.set_aside),
                notices.blocked.take(),
            )
        };
        if !refused_tags.is_empty() || count > 0 {
            self.mark_seen();
        }
        let path = self.set_aside_path();
        let copied = set_aside_notice(&refused_tags, count, &path);
        let kept = blocked.map(|why| blocked_notice(&why, &path));
        let parts: Vec<String> = copied.into_iter().chain(kept).collect();
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

/// Data that changes hands starts without the changes refused before, and
/// without the notice about them. They have to be kept elsewhere first.
pub(super) fn remove_from(data_dir: &Path) -> Result<()> {
    for name in [FILE_NAME, SEEN_FILE_NAME] {
        let path = data_dir.join(name);
        match fs::remove_file(&path) {
            Err(e) if e.kind() != ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("Failed to remove {}", path.display()));
            }
            _ => {}
        }
    }
    Ok(())
}

/// The file's text, or an error when it is full or can't be read. The size is
/// checked first: a full file is never read.
fn read_unless_full(path: &Path) -> Result<String> {
    match fs::metadata(path) {
        Ok(meta) if meta.len() >= MAX_BYTES => anyhow::bail!("it is full"),
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(e).context("it can't be read"),
    }
    let bytes = fs::read(path).context("it can't be read")?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The rows of the records in `text`, as compact JSON.
fn rows_in(text: &str) -> HashSet<String> {
    text.lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|record| Some(record.get("row")?.to_string()))
        .collect()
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
