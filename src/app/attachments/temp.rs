//! Downloaded attachments handed to the system viewer (`att-viewers`).
//!
//! Each run writes into one private directory under the OS temp dir, named
//! with [`TEMP_PREFIX`] and a random suffix, created `0700` (never reused or
//! followed if it exists). Every attachment gets its own numbered subfolder,
//! so two `report.pdf` files never collide, and its file is created new,
//! `0600` (readable, never executable), under a sanitised name that keeps the
//! allowlisted extension (`core::attachment_open::temp_file_name`).
//!
//! The system viewer opens the file asynchronously, so nothing is deleted
//! when the opener returns. The run's directory goes when [`ViewerFiles`] is
//! dropped (the app exits, whichever way it boots); directories a crashed run
//! left behind are swept at the next start once they are a day old
//! ([`ViewerFiles::sweep_stale`]). Only directories with the prefix are ever
//! touched. A viewer still reading a file when the app quits may lose it.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};

use crate::core::attachment_open::temp_file_name;

/// Names every directory this feature creates, and nothing else.
pub(crate) const TEMP_PREFIX: &str = "irkless-attachments-";

/// How old a left-behind directory must be before a later start removes it.
pub(crate) const STALE_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// Opens a written file with the system handler. Injected so tests never
/// launch a real viewer.
pub(crate) type Opener = Box<dyn Fn(&Path) -> std::io::Result<()> + Send>;

/// The run's downloaded files and how to open them.
pub(crate) struct ViewerFiles {
    root: PathBuf,
    dir: Option<PathBuf>,
    /// Attachment id → its written file, so reopening doesn't download twice.
    written: HashMap<String, PathBuf>,
    /// The last numbered subfolder used; never reused within a run dir.
    slots: u32,
    opener: Opener,
}

impl Default for ViewerFiles {
    fn default() -> Self {
        Self::new(std::env::temp_dir(), default_opener())
    }
}

impl Drop for ViewerFiles {
    fn drop(&mut self) {
        if let Some(dir) = self.dir.take()
            && let Err(e) = fs::remove_dir_all(&dir)
        {
            log::warn!("remove attachment temp dir {}: {e}", dir.display());
        }
    }
}

impl ViewerFiles {
    pub(crate) fn new(root: PathBuf, opener: Opener) -> Self {
        Self {
            root,
            dir: None,
            written: HashMap::new(),
            slots: 0,
            opener,
        }
    }

    /// The run's directory, once a file has been written.
    #[cfg(test)]
    pub(crate) fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// The file already written for `attachment_id`, if it is still there.
    pub(crate) fn existing(&self, attachment_id: &str) -> Option<&Path> {
        self.written
            .get(attachment_id)
            .map(PathBuf::as_path)
            .filter(|p| p.is_file())
    }

    /// Write `bytes` for `attachment_id` as `filename` with extension `ext`
    /// (from the allowlist). Returns the new file's path.
    pub(crate) fn write(
        &mut self,
        attachment_id: &str,
        filename: &str,
        ext: &str,
        bytes: &[u8],
    ) -> Result<PathBuf> {
        let dir = self.run_dir()?;
        self.slots += 1;
        let slot = dir.join(self.slots.to_string());
        create_private_dir(&slot)?;
        let path = slot.join(temp_file_name(filename, ext));
        let mut file = new_private_file(&path)?;
        file.write_all(bytes)
            .with_context(|| format!("write attachment {attachment_id} to {}", path.display()))?;
        self.written.insert(attachment_id.to_string(), path.clone());
        Ok(path)
    }

    /// Hand `path` to the system viewer.
    pub(crate) fn open(&self, path: &Path) -> std::io::Result<()> {
        (self.opener)(path)
    }

    /// Remove directories under the root that carry [`TEMP_PREFIX`], are real
    /// directories (not symlinks), and were last changed more than `max_age`
    /// before `now`. Skips this run's own directory. Returns how many went.
    pub(crate) fn sweep_stale(&self, max_age: Duration, now: SystemTime) -> usize {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return 0;
        };
        let mut removed = 0;
        for entry in entries.flatten() {
            let path = entry.path();
            let ours = entry
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(TEMP_PREFIX));
            if !ours || self.dir.as_deref() == Some(path.as_path()) {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            let stale = meta
                .modified()
                .ok()
                .and_then(|m| now.duration_since(m).ok())
                .is_some_and(|age| age > max_age);
            if !meta.is_dir() || !stale {
                continue;
            }
            match fs::remove_dir_all(&path) {
                Ok(()) => removed += 1,
                Err(e) => log::warn!("sweep attachment temp dir {}: {e}", path.display()),
            }
        }
        removed
    }

    /// This run's directory, made on first use, and made again if something
    /// (the OS cleaning its temp dir, another run's sweep) removed it.
    fn run_dir(&mut self) -> Result<PathBuf> {
        if let Some(dir) = &self.dir {
            if fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
                return Ok(dir.clone());
            }
            log::warn!(
                "attachment temp dir {} went away; making a new one",
                dir.display()
            );
            self.dir = None;
            self.written.clear();
            self.slots = 0;
        }
        let dir = self
            .root
            .join(format!("{TEMP_PREFIX}{}", uuid::Uuid::new_v4().simple()));
        create_private_dir(&dir)?;
        self.dir = Some(dir.clone());
        Ok(dir)
    }
}

/// Create one directory, `0700`; fails if anything is already there.
fn create_private_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    let created = {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    };
    // Windows: the user-profile temp dir's ACLs already keep it private.
    #[cfg(not(unix))]
    let created = fs::DirBuilder::new().create(path);
    created.with_context(|| format!("create attachment temp dir {}", path.display()))
}

/// Create a new file, `0600`; fails if anything is already there.
fn new_private_file(path: &Path) -> Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .with_context(|| format!("create attachment temp file {}", path.display()))
}

#[cfg(not(test))]
fn default_opener() -> Opener {
    Box::new(spawn_system_opener)
}

/// Tests never launch a real viewer: the default refuses.
#[cfg(test)]
fn default_opener() -> Opener {
    Box::new(|_| Err(std::io::Error::other("no system opener in tests")))
}

/// Launch the platform's handler on `path` (`core::links::opener_command`),
/// reaping it in the background.
#[cfg(not(test))]
fn spawn_system_opener(path: &Path) -> std::io::Result<()> {
    let target = path
        .to_str()
        .ok_or_else(|| std::io::Error::other("temp path is not UTF-8"))?;
    let (program, args) = crate::core::links::opener_command(target);
    let mut child = std::process::Command::new(program)
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tempfile::TempDir;

    fn files(root: &TempDir) -> ViewerFiles {
        ViewerFiles::new(root.path().to_path_buf(), default_opener())
    }

    #[test]
    fn files_land_in_a_private_prefixed_run_dir_under_sanitised_names() {
        let root = TempDir::new().unwrap();
        let mut files = files(&root);
        let path = files
            .write("a1", "../../Q3 report.PDF", "pdf", b"%PDF")
            .unwrap();
        let dir = files.dir().unwrap().to_path_buf();
        assert!(dir.starts_with(root.path()));
        assert!(
            dir.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with(TEMP_PREFIX)
        );
        assert!(path.starts_with(&dir));
        assert_eq!(path.file_name().unwrap(), "Q3 report.pdf");
        assert_eq!(fs::read(&path).unwrap(), b"%PDF");
        assert_eq!(files.existing("a1"), Some(path.as_path()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dir), 0o700);
            assert_eq!(mode(path.parent().unwrap()), 0o700);
            assert_eq!(mode(&path), 0o600);
        }
    }

    #[test]
    fn two_files_with_one_name_do_not_collide() {
        let root = TempDir::new().unwrap();
        let mut files = files(&root);
        let a = files.write("a1", "r.pdf", "pdf", b"one").unwrap();
        let b = files.write("a2", "r.pdf", "pdf", b"two").unwrap();
        assert_ne!(a, b);
        assert_eq!(fs::read(&a).unwrap(), b"one");
        assert_eq!(fs::read(&b).unwrap(), b"two");
    }

    #[test]
    fn a_file_or_run_dir_that_went_away_does_not_wedge_later_writes() {
        let root = TempDir::new().unwrap();
        let mut files = files(&root);
        let a = files.write("a1", "a.pdf", "pdf", b"1").unwrap();
        files.write("a2", "b.pdf", "pdf", b"2").unwrap();
        // The first file is deleted behind our back, then rewritten.
        fs::remove_file(&a).unwrap();
        assert!(files.existing("a1").is_none());
        files.write("a1", "a.pdf", "pdf", b"1").unwrap();
        // A new attachment still gets a fresh slot.
        let c = files.write("a3", "c.pdf", "pdf", b"3").unwrap();
        assert_eq!(fs::read(&c).unwrap(), b"3");

        // The whole run dir goes: the next write makes a new one.
        let old = files.dir().unwrap().to_path_buf();
        fs::remove_dir_all(&old).unwrap();
        let d = files.write("a4", "d.pdf", "pdf", b"4").unwrap();
        assert_ne!(files.dir().unwrap(), old);
        assert_eq!(fs::read(&d).unwrap(), b"4");
        assert!(files.existing("a2").is_none());
    }

    #[test]
    fn dropping_removes_the_run_dir() {
        let root = TempDir::new().unwrap();
        let mut files = files(&root);
        files.write("a1", "r.pdf", "pdf", b"x").unwrap();
        let dir = files.dir().unwrap().to_path_buf();
        drop(files);
        assert!(!dir.exists());
        assert!(root.path().exists());
        // Nothing written, nothing created or removed.
        drop(ViewerFiles::new(
            root.path().to_path_buf(),
            default_opener(),
        ));
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn the_sweep_removes_only_old_prefixed_directories() {
        let root = TempDir::new().unwrap();
        let mk = |name: &str| {
            let p = root.path().join(name);
            fs::create_dir(&p).unwrap();
            fs::write(p.join("f"), b"x").unwrap();
            p
        };
        let old_ours = mk(&format!("{TEMP_PREFIX}old"));
        let other = mk("someone-else");
        let file_with_prefix = root.path().join(format!("{TEMP_PREFIX}file"));
        fs::write(&file_with_prefix, b"x").unwrap();
        #[cfg(unix)]
        let link = {
            let link = root.path().join(format!("{TEMP_PREFIX}link"));
            std::os::unix::fs::symlink(&other, &link).unwrap();
            link
        };
        let mut files = files(&root);
        files.write("a1", "r.pdf", "pdf", b"x").unwrap();
        let own = files.dir().unwrap().to_path_buf();

        // Nothing is a day old yet.
        assert_eq!(files.sweep_stale(STALE_AFTER, SystemTime::now()), 0);
        // A day on: only the other prefixed directory goes.
        let later = SystemTime::now() + STALE_AFTER + Duration::from_secs(60);
        assert_eq!(files.sweep_stale(STALE_AFTER, later), 1);
        assert!(!old_ours.exists());
        assert!(own.exists(), "this run's directory stays");
        assert!(other.join("f").exists());
        assert!(file_with_prefix.exists());
        #[cfg(unix)]
        assert!(
            fs::symlink_metadata(&link).is_ok(),
            "symlinks are left alone"
        );
    }

    #[test]
    fn the_injected_opener_gets_the_written_path() {
        let root = TempDir::new().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let mut files = ViewerFiles::new(
            root.path().to_path_buf(),
            Box::new(move |p| {
                sink.lock().unwrap().push(p.to_path_buf());
                Ok(())
            }),
        );
        let path = files.write("a1", "r.png", "png", b"x").unwrap();
        files.open(&path).unwrap();
        assert_eq!(*seen.lock().unwrap(), vec![path]);
        // The default opener in tests refuses rather than spawn anything.
        assert!(ViewerFiles::default().open(Path::new("/nope")).is_err());
    }
}
