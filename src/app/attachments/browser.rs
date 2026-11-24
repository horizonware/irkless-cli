//! Directory side of the attach picker: reading a directory once, filtering
//! it by the segment being typed, and the path edits the list keys make.
//!
//! The prompt's input text is the single source of truth: it names a
//! directory (everything up to the last `/`) and a filter (the rest).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::core::attachments::{clean_input, expand_home};

/// Entries read from one directory; more are left out (and said so).
pub(crate) const MAX_ENTRIES: usize = 2_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// One directory read, kept until the input names another directory.
#[derive(Clone, Debug)]
pub(crate) struct DirListing {
    pub dir: PathBuf,
    /// Directories first, then files; each by name, ignoring case. Hidden
    /// entries are kept here and dropped by [`filter`].
    pub entries: Vec<Entry>,
    pub truncated: bool,
    /// Why the directory could not be read.
    pub error: Option<String>,
}

/// Read `dir`, at most `cap` entries. An unreadable directory gives an empty
/// listing with the reason.
pub(crate) fn list_dir(dir: &Path, cap: usize) -> DirListing {
    let mut listing = DirListing {
        dir: dir.to_path_buf(),
        entries: Vec::new(),
        truncated: false,
        error: None,
    };
    let read = match std::fs::read_dir(dir) {
        Ok(read) => read,
        Err(e) => {
            listing.error = Some(match e.kind() {
                std::io::ErrorKind::NotFound => "No such folder".to_string(),
                std::io::ErrorKind::PermissionDenied => "Folder not readable".to_string(),
                _ => format!("Can't read folder: {e}"),
            });
            return listing;
        }
    };
    for entry in read.filter_map(Result::ok) {
        if listing.entries.len() == cap {
            listing.truncated = true;
            break;
        }
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        // Follow symlinks so a linked folder opens like a folder.
        let meta = std::fs::metadata(entry.path()).or_else(|_| entry.metadata());
        let (is_dir, size, modified) = meta.map_or((false, 0, None), |m| {
            (m.is_dir(), m.len(), m.modified().ok())
        });
        listing.entries.push(Entry {
            name,
            is_dir,
            size,
            modified,
        });
    }
    listing.entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    listing
}

/// The entries matching `segment`, as indices into `entries`: names starting
/// with it (ignoring case) before names only containing it, listing order
/// within each. Hidden entries only when the segment starts with `.`.
pub(crate) fn filter(entries: &[Entry], segment: &str) -> Vec<usize> {
    let needle = segment.to_lowercase();
    let show_hidden = segment.starts_with('.');
    let visible = |e: &&Entry| show_hidden || !e.name.starts_with('.');
    let mut prefix = Vec::new();
    let mut inner = Vec::new();
    for (i, entry) in entries.iter().enumerate().filter(|(_, e)| visible(e)) {
        let name = entry.name.to_lowercase();
        if name.starts_with(&needle) {
            prefix.push(i);
        } else if name.contains(&needle) {
            inner.push(i);
        }
    }
    prefix.extend(inner);
    prefix
}

/// The cleaned input split into its directory part (up to and including the
/// last `/`, as typed) and the segment after it.
pub(crate) fn split_input(input: &str) -> (String, String) {
    let cleaned = clean_input(input);
    if cleaned == "~" {
        return ("~/".to_string(), String::new());
    }
    match cleaned.rfind('/') {
        Some(i) => (cleaned[..=i].to_string(), cleaned[i + 1..].to_string()),
        None => (String::new(), cleaned),
    }
}

/// The directory a directory part names (`~` expanded; empty = current).
pub(crate) fn dir_path(dir_part: &str, home: Option<&Path>) -> PathBuf {
    if dir_part.is_empty() {
        PathBuf::from(".")
    } else {
        expand_home(dir_part, home)
    }
}

/// The directory part one level up from `dir_part`, and the name of the
/// folder left (to select it in the parent's list).
pub(crate) fn parent_input(dir_part: &str, home: Option<&Path>) -> (String, Option<String>) {
    let trimmed = dir_part.trim_end_matches('/');
    if dir_part.is_empty() || trimmed == ".." || trimmed.ends_with("/..") {
        return (format!("{dir_part}../"), None);
    }
    if trimmed.is_empty() {
        return ("/".to_string(), None);
    }
    if trimmed == "~" {
        let Some(home) = home else {
            return (dir_part.to_string(), None);
        };
        let left = home.file_name().map(|n| n.to_string_lossy().into_owned());
        let up = home.parent().map_or_else(
            || "/".to_string(),
            |p| {
                let s = p.display().to_string();
                if s.ends_with('/') { s } else { format!("{s}/") }
            },
        );
        return (up, left);
    }
    let (up, left) = trimmed
        .rfind('/')
        .map_or(("", trimmed), |i| (&trimmed[..=i], &trimmed[i + 1..]));
    (up.to_string(), Some(left.to_string()))
}

/// The input naming `dir`: under `home` it is written `~/…`. Always ends
/// in `/`.
pub(crate) fn display_dir(dir: &Path, home: Option<&Path>) -> String {
    let shown = match home.and_then(|h| dir.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(rest) => format!("~/{}", rest.display()),
        None => dir.display().to_string(),
    };
    if shown.ends_with('/') {
        shown
    } else {
        format!("{shown}/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn tree() -> TempDir {
        let dir = TempDir::new().unwrap();
        let p = dir.path();
        std::fs::create_dir(p.join("old")).unwrap();
        std::fs::create_dir(p.join("Archive")).unwrap();
        std::fs::write(p.join("taxi.pdf"), b"pdf!").unwrap();
        std::fs::write(p.join("Tax-2025.csv"), b"x").unwrap();
        std::fs::write(p.join("notes.txt"), b"x").unwrap();
        std::fs::write(p.join(".hidden"), b"x").unwrap();
        dir
    }

    fn names(listing: &DirListing, idx: &[usize]) -> Vec<String> {
        idx.iter()
            .map(|&i| listing.entries[i].name.clone())
            .collect()
    }

    #[test]
    fn folders_come_first_then_files_by_name_ignoring_case() {
        let dir = tree();
        let listing = list_dir(dir.path(), MAX_ENTRIES);
        let all: Vec<_> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            all,
            [
                "Archive",
                "old",
                ".hidden",
                "notes.txt",
                "Tax-2025.csv",
                "taxi.pdf"
            ]
        );
        let taxi = listing
            .entries
            .iter()
            .find(|e| e.name == "taxi.pdf")
            .unwrap();
        assert_eq!(taxi.size, 4);
        assert!(!taxi.is_dir && taxi.modified.is_some());
        assert!(!listing.truncated && listing.error.is_none());
    }

    #[test]
    fn prefix_matches_lead_substring_matches_and_hidden_needs_a_dot() {
        let dir = tree();
        let listing = list_dir(dir.path(), MAX_ENTRIES);
        let all = filter(&listing.entries, "");
        assert!(!names(&listing, &all).contains(&".hidden".to_string()));
        assert_eq!(all.len(), 5);
        assert_eq!(
            names(&listing, &filter(&listing.entries, "ta")),
            ["Tax-2025.csv", "taxi.pdf"]
        );
        // "o" starts "old" and is inside "notes.txt".
        assert_eq!(
            names(&listing, &filter(&listing.entries, "o")),
            ["old", "notes.txt"]
        );
        assert_eq!(
            names(&listing, &filter(&listing.entries, ".h")),
            [".hidden"]
        );
        assert!(filter(&listing.entries, "zzz").is_empty());
    }

    #[test]
    fn the_cap_truncates_and_says_so() {
        let dir = tree();
        let listing = list_dir(dir.path(), 2);
        assert_eq!(listing.entries.len(), 2);
        assert!(listing.truncated);
    }

    #[test]
    fn an_unreadable_folder_is_empty_with_a_reason() {
        let dir = tree();
        let listing = list_dir(&dir.path().join("missing"), MAX_ENTRIES);
        assert!(listing.entries.is_empty());
        assert_eq!(listing.error.as_deref(), Some("No such folder"));
    }

    #[test]
    fn the_input_splits_into_folder_and_segment() {
        assert_eq!(split_input("~/rec"), ("~/".into(), "rec".into()));
        assert_eq!(split_input("~"), ("~/".into(), String::new()));
        assert_eq!(split_input("/a/b/"), ("/a/b/".into(), String::new()));
        assert_eq!(split_input("notes"), (String::new(), "notes".into()));
        assert_eq!(
            split_input("'/a/my file.pdf'"),
            ("/a/".into(), "my file.pdf".into())
        );
        assert_eq!(
            split_input("/a/my\\ file"),
            ("/a/".into(), "my file".into())
        );
        let home = Path::new("/Users/me");
        assert_eq!(dir_path("~/", Some(home)), PathBuf::from("/Users/me/"));
        assert_eq!(dir_path("", Some(home)), PathBuf::from("."));
    }

    #[test]
    fn going_up_drops_the_last_folder_and_remembers_it() {
        let home = Some(Path::new("/Users/me"));
        assert_eq!(
            parent_input("~/receipts/old/", home),
            ("~/receipts/".into(), Some("old".into()))
        );
        assert_eq!(
            parent_input("~/receipts/", home),
            ("~/".into(), Some("receipts".into()))
        );
        assert_eq!(
            parent_input("~/", home),
            ("/Users/".into(), Some("me".into()))
        );
        assert_eq!(parent_input("/", home), ("/".into(), None));
        assert_eq!(
            parent_input("/tmp/", home),
            ("/".into(), Some("tmp".into()))
        );
        assert_eq!(parent_input("", home), ("../".into(), None));
        assert_eq!(parent_input("../", home), ("../../".into(), None));
        assert_eq!(
            parent_input("docs/", home),
            (String::new(), Some("docs".into()))
        );
    }

    #[test]
    fn a_folder_under_home_is_written_with_a_tilde() {
        let home = Some(Path::new("/Users/me"));
        assert_eq!(
            display_dir(Path::new("/Users/me/receipts"), home),
            "~/receipts/"
        );
        assert_eq!(display_dir(Path::new("/Users/me"), home), "~/");
        assert_eq!(display_dir(Path::new("/tmp/x"), home), "/tmp/x/");
        assert_eq!(display_dir(Path::new("/"), home), "/");
    }
}
