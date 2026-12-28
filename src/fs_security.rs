//! Small filesystem helpers for private profile/cache files.

use anyhow::{Context, Result};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

pub(crate) fn ensure_private_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Only when needed: a directory that is private already may be one
        // whose mode can't be changed.
        if fs::metadata(path)?.permissions().mode() & 0o777 != 0o700 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

/// [`ensure_private_dir`] for opening a profile: a directory that exists but
/// can't be made private is used as it is, or signing out of it would be
/// impossible. Storing a sign-in still insists.
pub(crate) fn open_private_dir(path: &Path) -> Result<()> {
    match ensure_private_dir(path) {
        Err(e) if path.is_dir() => {
            log::warn!("Could not make {} private: {e:#}", path.display());
            Ok(())
        }
        done => done,
    }
}

pub(crate) fn write_private_file(path: &Path, contents: impl AsRef<[u8]>) -> Result<()> {
    fs::write(path, contents)?;
    set_private_file_permissions(path)
}

pub(crate) fn set_private_file_permissions(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    // Windows: the user-profile ACLs already keep the file private.
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Write `path` so that a reader, or a crash, sees the old contents or the
/// new ones, never part of either: a private temp file beside it, renamed
/// into place. A symlink at `path` is replaced, not written through.
pub(crate) fn replace_private_file(path: &Path, contents: impl AsRef<[u8]>) -> Result<()> {
    PrivateTemp::write(path, contents.as_ref(), true)?.swap_in()
}

/// [`replace_private_file`] without waiting for the disk: a power cut may
/// still lose the new contents, a crash of the program can't.
pub(crate) fn rewrite_private_file(path: &Path, contents: impl AsRef<[u8]>) -> Result<()> {
    PrivateTemp::write(path, contents.as_ref(), false)?.swap_in()
}

/// New contents for a file, written beside it. Dropped before it is swapped
/// in, it goes away.
pub(crate) struct PrivateTemp {
    tmp: PathBuf,
    path: PathBuf,
    swapped: bool,
}

impl PrivateTemp {
    /// `durable`: they are on the disk when this returns.
    pub(crate) fn write(path: &Path, contents: &[u8], durable: bool) -> Result<Self> {
        let (tmp, mut file) = create_private_temp(path)?;
        let this = Self {
            tmp,
            path: path.to_path_buf(),
            swapped: false,
        };
        file.write_all(contents)
            .and_then(|()| if durable { file.sync_all() } else { Ok(()) })
            .with_context(|| format!("Failed to write {}", path.display()))?;
        Ok(this)
    }

    /// Put it in the file's place.
    pub(crate) fn swap_in(mut self) -> Result<()> {
        fs::rename(&self.tmp, &self.path)
            .with_context(|| format!("Failed to write {}", self.path.display()))?;
        self.swapped = true;
        Ok(())
    }
}

impl Drop for PrivateTemp {
    fn drop(&mut self) {
        if !self.swapped {
            let _ = fs::remove_file(&self.tmp);
        }
    }
}

/// Remove temp files an interrupted [`replace_private_file`] left beside
/// `path`: they can hold the same secrets. Best-effort. A writer caught in the
/// middle fails its rename and reports it.
pub(crate) fn remove_leftover_temps(path: &Path) {
    let (Some(dir), Some(prefix)) = (path.parent(), temp_prefix(path)) else {
        return;
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with(&prefix) && name.ends_with(TEMP_SUFFIX) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// No write takes this long: a temp file this old was left by a crash.
const LEFT_OVER_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// Remove the old temp files that crashed processes left in `dir` for the
/// files `names`. Only what is named exactly as [`create_private_temp`] does
/// it, or as versions before it did (`tasks.tmp` for `tasks.json`).
/// Best-effort.
pub(crate) fn sweep_old_temps(dir: &Path, names: &[&str]) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let is_ours = name
            .to_str()
            .is_some_and(|name| names.iter().any(|file| is_temp_of(name, file)));
        // Of a link, the link itself is looked at.
        let is_old = || {
            let meta = entry.metadata().ok().filter(fs::Metadata::is_file)?;
            let age = meta.modified().ok()?.elapsed().ok()?;
            Some(age >= LEFT_OVER_AFTER)
        };
        if is_ours && is_old() == Some(true) {
            log::info!("Removing {}, left by a crash", entry.path().display());
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn is_temp_of(name: &str, file: &str) -> bool {
    let is_number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let numbered = || {
        name.strip_prefix('.')?
            .strip_prefix(file)?
            .strip_prefix('.')?
            .strip_suffix(TEMP_SUFFIX)?
            .split_once('-')
    };
    numbered().is_some_and(|(pid, n)| is_number(pid) && is_number(n))
        || Path::new(file).with_extension("tmp") == Path::new(name)
}

const TEMP_SUFFIX: &str = ".tmp";

fn temp_prefix(path: &Path) -> Option<String> {
    Some(format!(".{}.", path.file_name()?.to_str()?))
}

/// For tests: a file `tasks.blocked` makes writes of `tasks.json` fail.
#[cfg(test)]
pub(crate) const BLOCKED: &str = "blocked";

/// A new file only this process and this call use, 0600 from creation. The
/// counter separates two writers in one process; a name left by a crashed
/// process with the same id is skipped.
fn create_private_temp(path: &Path) -> Result<(PathBuf, File)> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    const ATTEMPTS: usize = 16;

    #[cfg(test)]
    anyhow::ensure!(!path.with_extension(BLOCKED).exists(), "blocked by a test");
    let prefix =
        temp_prefix(path).with_context(|| format!("Not a file path: {}", path.display()))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);

    let mut attempt = 0;
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_file_name(format!("{prefix}{}-{n}{TEMP_SUFFIX}", std::process::id()));
        attempt += 1;
        match options.open(&tmp) {
            Ok(file) => return Ok((tmp, file)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists && attempt < ATTEMPTS => {}
            Err(e) => {
                return Err(e).with_context(|| format!("Failed to create {}", tmp.display()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// macOS: an immutable directory refuses the chmod.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_folder_that_cannot_be_made_private_can_still_be_opened() {
        let chflags = |flag: &str, path: &Path| {
            let done = std::process::Command::new("chflags")
                .arg(flag)
                .arg(path)
                .status();
            assert!(done.unwrap().success());
        };
        let dir = tempfile::TempDir::new().unwrap();
        let folder = dir.path().join("profile");
        fs::create_dir(&folder).unwrap();
        let open = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        fs::set_permissions(&folder, open).unwrap();
        chflags("uchg", &folder);
        let (strict, lenient) = (ensure_private_dir(&folder), open_private_dir(&folder));
        chflags("nouchg", &folder);
        assert!(strict.is_err());
        lenient.unwrap();
        // A path that can't be a directory at all is still an error.
        let file = dir.path().join("file");
        fs::write(&file, "").unwrap();
        assert!(open_private_dir(&file).is_err());
    }

    #[test]
    fn replacing_leaves_only_the_new_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("a.json");
        replace_private_file(&path, "one").unwrap();
        replace_private_file(&path, "two").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "two");
        assert_eq!(names(dir.path()), ["a.json"]);
    }

    #[test]
    fn a_failed_replace_leaves_no_temp_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("a.json");
        // A directory in the way: the rename fails after the temp is written.
        fs::create_dir(&path).unwrap();
        fs::write(path.join("child"), "x").unwrap();
        assert!(replace_private_file(&path, "secret").is_err());
        assert_eq!(names(dir.path()), ["a.json"]);
    }

    #[cfg(unix)]
    #[test]
    fn the_temp_file_is_private_from_creation() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::TempDir::new().unwrap();
        let (tmp, _file) = create_private_temp(&dir.path().join("a.json")).unwrap();
        let mode = fs::metadata(tmp).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn leftover_temps_go_and_neighbours_stay() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("auth.qa.json");
        let (tmp, file) = create_private_temp(&path).unwrap();
        drop(file);
        assert!(tmp.exists());
        for name in ["auth.qa.json", "auth.dev.json", ".auth.dev.json.1-0.tmp"] {
            fs::write(dir.path().join(name), "x").unwrap();
        }
        remove_leftover_temps(&path);
        assert_eq!(
            names(dir.path()),
            [".auth.dev.json.1-0.tmp", "auth.dev.json", "auth.qa.json"]
        );
    }

    #[test]
    fn only_old_temps_of_known_files_are_swept() {
        let dir = tempfile::TempDir::new().unwrap();
        let old = [
            ".tasks.json.12-3.tmp",
            "tasks.tmp",
            // Not ours, though close.
            ".tasks.json.tmp",
            ".tasks.json.12-x.tmp",
            ".tasks.json.12.tmp",
            ".notes.json.12-3.tmp",
            "notes.tmp",
            "tasks.json",
        ];
        for name in old {
            let file = File::create(dir.path().join(name)).unwrap();
            let then = std::time::SystemTime::now() - 2 * LEFT_OVER_AFTER;
            file.set_modified(then).unwrap();
        }
        let new = ".tasks.json.12-4.tmp";
        fs::write(dir.path().join(new), "").unwrap();
        fs::create_dir(dir.path().join("areas.tmp")).unwrap();

        sweep_old_temps(dir.path(), &["tasks.json", "areas.json"]);

        let mut left: Vec<&str> = old[2..].iter().copied().chain([new, "areas.tmp"]).collect();
        left.sort_unstable();
        assert_eq!(names(dir.path()), left);
    }

    #[test]
    fn concurrent_writers_never_mix_contents() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("a.json");
        std::thread::scope(|scope| {
            for letter in ["a", "b", "c", "d"] {
                let path = &path;
                scope.spawn(move || {
                    for _ in 0..20 {
                        replace_private_file(path, letter.repeat(4096)).unwrap();
                    }
                });
            }
        });
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.len(), 4096);
        assert!(text.bytes().all(|b| b == text.as_bytes()[0]));
        assert_eq!(names(dir.path()), ["a.json"]);
    }
}
