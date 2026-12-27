//! Attachment upload / delete rules that need no I/O (`add-cli-attachments`):
//! who owns the file, what the user typed into the path prompt, the size cap
//! and the online / synced-parent guard. Reading the file and talking to the
//! API live in the adapters (`app::attachments`, `api`).

use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};

use super::sync_metadata::SyncState;
use crate::models::Attachment;

/// The server's upload cap (`AttachmentController`): 100 MiB.
pub(crate) const MAX_ATTACHMENT_BYTES: u64 = 100 * 1024 * 1024;

/// Show the "expires" mark when `expiresAt` is within this many days.
pub(crate) const EXPIRY_WARNING_DAYS: i64 = 30;

/// The "expires {date}" mark for an attachment due to expire within
/// [`EXPIRY_WARNING_DAYS`] of `now`. None for a stub, no `expiresAt`, an
/// unparseable date or one further out.
pub(crate) fn expiry_mark(att: &Attachment, now: DateTime<Utc>) -> Option<String> {
    if att.expired_at.is_some() {
        return None;
    }
    let at = DateTime::parse_from_rfc3339(att.expires_at.as_deref()?)
        .ok()?
        .with_timezone(&Utc);
    (at - now <= Duration::days(EXPIRY_WARNING_DAYS))
        .then(|| format!("expires {}", at.format("%-d %b %Y")))
}

/// Who an attachment hangs off. The upload carries exactly one of `taskId` /
/// `projectId`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AttachParent {
    Task(String),
    Project(String),
}

/// An attachment whose file the server doesn't have, and what it says about
/// the parent.
#[derive(Clone, Debug)]
pub(crate) struct MissingFile {
    pub parent: AttachParent,
    pub attachment: Attachment,
    /// The parent's attachments now; `None` when the server didn't say.
    pub listed: Option<Vec<Attachment>>,
}

impl AttachParent {
    /// The multipart text-part name and value naming the parent.
    pub(crate) fn form_field(&self) -> (&'static str, &str) {
        match self {
            Self::Task(id) => ("taskId", id),
            Self::Project(id) => ("projectId", id),
        }
    }
}

/// Why a path was refused before anything was sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PathRefusal {
    Empty,
    Missing,
    NotAFile,
    Unreadable,
    TooLarge,
}

impl PathRefusal {
    pub(crate) const fn message(&self) -> &'static str {
        match self {
            Self::Empty => "Enter the path of a file",
            Self::Missing => "No such file",
            Self::NotAFile => "That is not a file",
            Self::Unreadable => "Can't read that file",
            Self::TooLarge => "That file is over the 100 MiB limit",
        }
    }
}

/// `Ok` when `size` fits the server's cap.
pub(crate) const fn check_size(size: u64) -> Result<(), PathRefusal> {
    if size > MAX_ATTACHMENT_BYTES {
        Err(PathRefusal::TooLarge)
    } else {
        Ok(())
    }
}

/// What the user typed or dropped, cleaned: trimmed, one pair of surrounding
/// quotes removed (a terminal drag-drop pastes a quoted path), and shell
/// backslash escapes undone (`my\ file.pdf`, also what Terminal.app drops).
pub(crate) fn clean_input(raw: &str) -> String {
    let trimmed = raw.trim();
    ['"', '\'']
        .iter()
        .find_map(|q| {
            trimmed
                .strip_prefix(*q)
                .and_then(|rest| rest.strip_suffix(*q))
        })
        .map_or_else(
            || {
                // Unquoted: undo backslash escapes.
                let mut out = String::with_capacity(trimmed.len());
                let mut chars = trimmed.chars();
                while let Some(c) = chars.next() {
                    if c == '\\' {
                        if let Some(next) = chars.next() {
                            out.push(next);
                        }
                    } else {
                        out.push(c);
                    }
                }
                out
            },
            str::to_string,
        )
}

/// Expand a leading `~` / `~/` against `home`.
pub(crate) fn expand_home(input: &str, home: Option<&Path>) -> PathBuf {
    match (input, home) {
        ("~", Some(home)) => home.to_path_buf(),
        (_, Some(home)) if input.starts_with("~/") => home.join(&input[2..]),
        _ => PathBuf::from(input),
    }
}

/// The path the prompt text names, or `Empty` when there is none.
pub(crate) fn resolve_path(raw: &str, home: Option<&Path>) -> Result<PathBuf, PathRefusal> {
    let cleaned = clean_input(raw);
    if cleaned.is_empty() {
        return Err(PathRefusal::Empty);
    }
    Ok(expand_home(&cleaned, home))
}

/// The online-only, synced-parent guard. `parent` is the stored sync state of
/// the task / project (`None` = not in the store). Returns the status line to
/// show when the action must be refused.
pub(crate) const fn guard(online: bool, parent: Option<&SyncState>) -> Result<(), &'static str> {
    if !online {
        return Err("Attachments need a connection — nothing was queued");
    }
    match parent {
        Some(SyncState::New) | None => Err("Sync first — the server has not seen this item yet"),
        Some(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_and_escapes_from_a_dropped_path_are_removed() {
        assert_eq!(clean_input("  \"/tmp/a b.pdf\"  "), "/tmp/a b.pdf");
        assert_eq!(clean_input("'/tmp/a b.pdf'"), "/tmp/a b.pdf");
        assert_eq!(clean_input(r"/tmp/a\ b.pdf"), "/tmp/a b.pdf");
        assert_eq!(clean_input("/tmp/plain.txt"), "/tmp/plain.txt");
        // A lone quote is part of the name, not a pair to strip.
        assert_eq!(clean_input("\"/tmp/x"), "\"/tmp/x");
    }

    #[test]
    fn tilde_expands_against_home_only_at_the_start() {
        let home = Path::new("/Users/me");
        assert_eq!(
            resolve_path("~/receipts/taxi.pdf", Some(home)).unwrap(),
            PathBuf::from("/Users/me/receipts/taxi.pdf")
        );
        assert_eq!(
            resolve_path("~", Some(home)).unwrap(),
            PathBuf::from("/Users/me")
        );
        assert_eq!(
            resolve_path("/a/~/b", Some(home)).unwrap(),
            PathBuf::from("/a/~/b")
        );
        assert_eq!(
            resolve_path("~/x", None).unwrap(),
            PathBuf::from("~/x"),
            "no home: left as typed"
        );
        assert_eq!(
            resolve_path("\"~/q.png\"", Some(home)).unwrap(),
            PathBuf::from("/Users/me/q.png")
        );
    }

    #[test]
    fn an_empty_entry_is_refused() {
        assert_eq!(resolve_path("   ", None), Err(PathRefusal::Empty));
        assert_eq!(resolve_path("\"\"", None), Err(PathRefusal::Empty));
    }

    #[test]
    fn the_cap_is_ten_mebibytes_inclusive() {
        assert!(check_size(0).is_ok());
        assert!(check_size(MAX_ATTACHMENT_BYTES).is_ok());
        assert_eq!(
            check_size(MAX_ATTACHMENT_BYTES + 1),
            Err(PathRefusal::TooLarge)
        );
    }

    #[test]
    fn offline_and_unpushed_parents_are_refused() {
        assert!(guard(true, Some(&SyncState::Synced)).is_ok());
        assert!(guard(true, Some(&SyncState::Updated)).is_ok());
        assert!(
            guard(false, Some(&SyncState::Synced))
                .unwrap_err()
                .contains("connection")
        );
        assert!(
            guard(true, Some(&SyncState::New))
                .unwrap_err()
                .contains("Sync first")
        );
        assert!(guard(true, None).unwrap_err().contains("Sync first"));
    }
}
