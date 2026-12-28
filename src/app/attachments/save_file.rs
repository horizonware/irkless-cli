//! Writing a downloaded attachment to a folder the user chose.
//!
//! The bytes go to a private temp file in that folder, which is marked as
//! downloaded and then given its name. A name that is taken, by a file or by
//! a symlink, is never replaced or followed: the next free `name (2).ext` is
//! used, and the caller says which. Nothing is opened or made executable.
//!
//! A process killed meanwhile leaves its temp file. Nothing sweeps those up: a
//! name is no proof that a file in the user's own folder is ours to delete.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::temp::{mark_downloaded, new_private_file};
use crate::core::attachment_save::numbered;

/// How many numbered names are tried.
const MAX_NUMBER: usize = 999;

/// `target`, or the first `name (2).ext` beside it that nothing has yet.
pub(crate) fn free_path(target: &Path) -> PathBuf {
    candidates(target)
        .find(|path| !is_taken(path))
        .unwrap_or_else(|| target.to_path_buf())
}

/// Whether anything has this name, a dangling symlink included.
pub(crate) fn is_taken(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn candidates(target: &Path) -> impl Iterator<Item = PathBuf> {
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let numbered = (2..=MAX_NUMBER).map(move |n| target.with_file_name(numbered(&name, n)));
    std::iter::once(target.to_path_buf()).chain(numbered)
}

/// Save `bytes` as `target`, or under the next free name. Returns the path
/// used, or what to tell the user. Once `cancelled` is set no file appears.
pub(crate) fn save_new(
    bytes: &[u8],
    target: &Path,
    cancelled: &AtomicBool,
) -> Result<PathBuf, String> {
    let dir = match target.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    let temp = TempFile(dir.join(format!(".irkless-{}.part", uuid::Uuid::new_v4().simple())));
    let written = new_private_file(&temp.0).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    });
    if let Err(e) = written {
        log::warn!("save attachment in {}: {e:#}", dir.display());
        return Err(e
            .chain()
            .find_map(|cause| cause.downcast_ref::<std::io::Error>())
            .map_or_else(|| "it couldn't be written".to_string(), explain));
    }
    mark_downloaded(&temp.0);
    for path in candidates(target) {
        if cancelled.load(Ordering::Acquire) {
            return Err("cancelled".to_string());
        }
        match place(&temp.0, &path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => {
                log::warn!("save attachment as {}: {e}", path.display());
                return Err(explain(&e));
            }
        }
    }
    Err("too many files there have that name".to_string())
}

/// Give the finished `temp` its name. `AlreadyExists` when it is taken. A
/// hard link can't replace or follow anything; `temp`'s own name goes on drop.
fn place(temp: &Path, path: &Path) -> std::io::Result<()> {
    match fs::hard_link(temp, path) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => {
            log::debug!("no hard link to {} ({e}); renaming", path.display());
            place_by_rename(temp, path)
        }
        done => done,
    }
}

/// For filesystems without hard links: claim the name with a new empty file,
/// which fails if it is taken, then rename onto that.
fn place_by_rename(temp: &Path, path: &Path) -> std::io::Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    fs::rename(temp, path).inspect_err(|_| {
        let _ = fs::remove_file(path);
    })
}

/// Why the folder refused the file, in a few words.
fn explain(e: &std::io::Error) -> String {
    match e.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory => "no such folder".to_string(),
        ErrorKind::PermissionDenied => "that folder can't be written to".to_string(),
        ErrorKind::ReadOnlyFilesystem => "that disk is read-only".to_string(),
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => "the disk is full".to_string(),
        _ => e.to_string(),
    }
}

/// Removed on drop, whatever happened.
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_file(&self.0)
            && e.kind() != ErrorKind::NotFound
        {
            log::warn!("remove {}: {e}", self.0.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    static LIVE: AtomicBool = AtomicBool::new(false);

    fn names(dir: &TempDir) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_taken_name_is_numbered_and_the_old_file_kept() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("a.txt");
        for expected in ["a.txt", "a (2).txt", "a (3).txt"] {
            assert_eq!(free_path(&target), dir.path().join(expected));
            let saved = save_new(expected.as_bytes(), &target, &LIVE).unwrap();
            assert_eq!(saved, dir.path().join(expected));
        }
        assert_eq!(names(&dir), ["a (2).txt", "a (3).txt", "a.txt"]);
        assert_eq!(fs::read(target).unwrap(), b"a.txt");
    }

    #[cfg(unix)]
    #[test]
    fn a_planted_symlink_is_neither_followed_nor_replaced() {
        let dir = TempDir::new().unwrap();
        let victim = dir.path().join("victim");
        let target = dir.path().join("a.txt");
        std::os::unix::fs::symlink(&victim, &target).unwrap();
        for place in [place, place_by_rename] {
            let temp = dir.path().join("temp");
            fs::write(&temp, "x").unwrap();
            let refused = place(&temp, &target).unwrap_err();
            assert_eq!(refused.kind(), ErrorKind::AlreadyExists);
        }
        let saved = save_new(b"x", &target, &LIVE).unwrap();
        assert_eq!(saved, dir.path().join("a (2).txt"));
        assert!(!victim.exists(), "a dangling link isn't written through");
        assert!(fs::symlink_metadata(&target).unwrap().is_symlink());
    }

    #[test]
    fn without_hard_links_the_file_still_lands_and_never_replaces_one() {
        let dir = TempDir::new().unwrap();
        let (temp, target) = (dir.path().join("temp"), dir.path().join("a.txt"));
        fs::write(&temp, "new").unwrap();
        place_by_rename(&temp, &target).unwrap();
        assert_eq!(names(&dir), ["a.txt"]);
        assert_eq!(fs::read(&target).unwrap(), b"new");

        // A rename that fails leaves no empty file behind.
        let other = dir.path().join("b.txt");
        assert!(place_by_rename(&temp, &other).is_err());
        assert_eq!(names(&dir), ["a.txt"]);
    }

    #[test]
    fn a_cancelled_or_refused_save_leaves_nothing() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("a.txt");
        assert!(save_new(b"x", &target, &AtomicBool::new(true)).is_err());
        assert!(names(&dir).is_empty());
        let missing = dir.path().join("gone").join("a.txt");
        let refused = save_new(b"x", &missing, &LIVE).unwrap_err();
        assert_eq!(refused, "no such folder");
    }

    #[cfg(unix)]
    #[test]
    fn a_saved_script_is_private_and_not_executable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let saved = save_new(b"#!/bin/sh\n", &dir.path().join("run.sh"), &LIVE).unwrap();
        let mode = fs::metadata(saved).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_saved_file_is_quarantined() {
        let dir = TempDir::new().unwrap();
        let saved = save_new(b"x", &dir.path().join("a.command"), &LIVE).unwrap();
        let read = std::process::Command::new("/usr/bin/xattr")
            .args(["-p", "com.apple.quarantine"])
            .arg(saved)
            .output()
            .unwrap();
        let value = String::from_utf8_lossy(&read.stdout).into_owned();
        assert!(value.starts_with("0081;"), "{value}");
    }
}
