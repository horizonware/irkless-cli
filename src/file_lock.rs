//! Locks that make "read a file, change it, write it back" one step across
//! irkless processes, and across threads of this one.
//!
//! | File in the profile's folder | What it covers |
//! |---|---|
//! | `sync.<env>.lock`, `push.<env>.lock` | a sync, see [`crate::sync`]; the only ones held across requests |
//! | `profile.lock` | `profile.json`, creating the profile's folders |
//! | `data.<env>.lock` | all of `data/<env>` and `other-accounts/<env>` |
//! | `auth.<env>.lock` | the sign-in, see [`crate::api::token_store`] |
//!
//! Take them in that order, top to bottom; nobody waits for one while holding
//! one below it. They lie beside what they cover, not in it: `data/<env>` is
//! moved as a whole when another account signs in.
//!
//! The system releases a lock when its process ends, however it ends. The
//! empty file stays: a second one would be a second lock. Versions before
//! these locks don't take them, so next to one of those, two writes at the
//! same moment can still lose one of the two.
//!
//! [`FileLock`] can be taken again by the thread that has it, so a step made
//! of smaller locked steps needs no special care. What it gives out can't be
//! sent to another thread, so no spawned task holds one across an `await`.

use anyhow::Result;
use std::collections::HashMap;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, Instant, SystemTime};

use crate::fs_security::ensure_private_dir;

/// How long one holder may keep a lock before a write is given up. Then it is
/// stuck, and nobody waits that long for it again.
pub(crate) const WAIT: Duration = Duration::from_secs(3);

/// How long others may go on taking it, one after the other.
const WAIT_IN_ALL: Duration = Duration::from_secs(15);

/// How often a lock that is taken is tried again.
const STEP: Duration = Duration::from_millis(3);

/// Tries further apart than this don't tell that a lock was taken all along.
const GAP: Duration = Duration::from_millis(500);

/// The lock is taken, and stayed so for [`WAIT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Busy;

impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "Another irkless window or command is using this profile's files and doesn't let go \
             of them. Nothing was saved; close it, or try again",
        )
    }
}

impl std::error::Error for Busy {}

/// There is a symlink where a lock file belongs. Irkless never makes one, and
/// locking what it leads to would write to a file that isn't ours, so it is
/// neither followed nor done without.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Linked(PathBuf);

impl Linked {
    /// For who must know before there is something to save.
    pub(crate) fn check(path: &Path) -> Result<(), Self> {
        if is_link(path) {
            return Err(Self(path.to_path_buf()));
        }
        Ok(())
    }

    /// Whether this is the lock of the sign-in.
    pub(crate) fn is_sign_in(&self) -> bool {
        let name = self.0.file_name().unwrap_or_default();
        name.to_string_lossy().starts_with("auth.")
    }
}

impl std::fmt::Display for Linked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let path = self.0.display();
        write!(f, "{path} is a symlink. Nothing was saved; remove it first")
    }
}

impl std::error::Error for Linked {}

/// One lock file. Every value for the same file in this process is the same
/// lock.
#[derive(Debug, Clone)]
pub(crate) struct FileLock(Arc<Shared>);

#[derive(Debug)]
struct Shared {
    path: PathBuf,
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    holder: Option<ThreadId>,
    depth: usize,
    /// `None` while held: no lock can be had on this file system.
    file: Option<File>,
    taken: Option<Taken>,
    warned: bool,
    /// See [`Linked`]; as of the last try.
    linked: bool,
}

/// The lock has been found taken, each time it was tried, from `first` to
/// `last`, and since `since` by the same holder.
#[derive(Debug, Clone, Copy)]
struct Taken {
    first: Instant,
    since: Instant,
    last: Instant,
    /// When that holder took it: every holder dates the file.
    held_from: Option<SystemTime>,
}

/// The lock is this thread's until the last of these is dropped.
#[must_use]
#[derive(Debug)]
pub(crate) struct Held {
    lock: FileLock,
    /// Not `Send`: the lock belongs to the thread.
    _thread: PhantomData<*const ()>,
}

impl FileLock {
    /// The lock for `<root>/profile.json` and the profile's folders.
    pub(crate) fn of_profile(root: &Path) -> Self {
        Self::at(root, "profile.lock")
    }

    /// The lock for a directory of data: `<root>/data/<env>`, or one put away
    /// under `<root>/other-accounts/<env>`. Any other directory (tests) has
    /// its own.
    pub(crate) fn of_data(dir: &Path) -> Self {
        fn is_named(dir: Option<&Path>, name: &str) -> bool {
            dir.and_then(Path::file_name).is_some_and(|n| n == name)
        }
        let env_dir = if is_named(dir.parent(), "data") {
            Some(dir)
        } else {
            dir.parent()
                .filter(|env| is_named(env.parent(), crate::store::accounts::SHELF))
        };
        let of_env = env_dir.and_then(|env_dir| {
            let root = env_dir.parent()?.parent()?;
            Some((root, env_dir.file_name()?.to_str()?))
        });
        match of_env {
            Some((root, env)) => Self::at(root, &format!("data.{env}.lock")),
            None => Self::at(dir, ".data.lock"),
        }
    }

    fn at(dir: &Path, name: &str) -> Self {
        static ALL: OnceLock<Mutex<HashMap<PathBuf, FileLock>>> = OnceLock::new();
        // Two ways to spell the folder are one lock.
        if !dir.exists() {
            // Else it would be spelled otherwise once it exists. If it can't
            // be made, whoever needs it says so.
            let _ = ensure_private_dir(dir);
        }
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        let path = dir.join(name);
        let mut all = ALL
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        all.entry(path.clone())
            .or_insert_with(|| {
                Self(Arc::new(Shared {
                    path,
                    state: Mutex::default(),
                }))
            })
            .clone()
    }

    /// The file `name` beside a data lock, for the same data: `sync` is
    /// `sync.<env>.lock`.
    pub(crate) fn beside(&self, name: &str) -> PathBuf {
        let file = self.0.path.file_name().unwrap_or_default();
        let file = file.to_string_lossy().replacen("data", name, 1);
        self.0.path.with_file_name(file)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Nothing in here panics between two assignments.
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take the lock if it is free (or this thread's already).
    pub(crate) fn try_hold(&self) -> Option<Held> {
        let me = std::thread::current().id();
        let mut state = self.state();
        match state.holder {
            Some(holder) if holder == me => {}
            Some(_) => {
                state.found_taken(&self.0.path);
                return None;
            }
            None => {
                let opened = open_and_lock(&self.0.path);
                state.linked = matches!(opened, Ok(Opened::Linked));
                state.file = match opened {
                    Ok(Opened::Locked(file)) => Some(file),
                    Ok(Opened::Taken) => {
                        state.found_taken(&self.0.path);
                        return None;
                    }
                    Ok(Opened::Linked) => return None,
                    Err(e) => {
                        // Going on is no worse than it was without locks;
                        // refusing would make the profile unusable.
                        if !state.warned {
                            state.warned = true;
                            log::warn!("Going on without the lock {}: {e}", self.0.path.display());
                        }
                        None
                    }
                };
                state.holder = Some(me);
                state.taken = None;
            }
        }
        state.depth += 1;
        drop(state);
        Some(Held {
            lock: self.clone(),
            _thread: PhantomData,
        })
    }

    /// Take the lock, waiting for whoever has it: a few milliseconds as a
    /// rule. The error is [`Busy`] or [`Linked`].
    pub(crate) fn hold(&self) -> Result<Held> {
        loop {
            if let Some(held) = self.hold_now()? {
                return Ok(held);
            }
            std::thread::sleep(STEP);
        }
    }

    /// Take the lock without waiting. `None`: it is taken; try again a little
    /// later. The error is [`Busy`]: that has gone on for too long, or [`Linked`].
    pub(crate) fn hold_now(&self) -> Result<Option<Held>> {
        match self.try_hold() {
            None if self.state().linked => Err(Linked(self.0.path.clone()).into()),
            None if self.is_stuck() => Err(Busy.into()),
            held => Ok(held),
        }
    }

    /// Whether the lock could be taken now, or is stuck, so that
    /// [`Self::hold`] won't wait. For whoever must not wait on the spot: ask
    /// again a little later.
    pub(crate) fn is_ready(&self) -> bool {
        self.try_hold().is_some() || self.state().linked || self.is_stuck()
    }

    /// Whether the last tries found it taken for too long.
    fn is_stuck(&self) -> bool {
        self.state().taken.is_some_and(|taken| {
            taken.last.duration_since(taken.since) >= WAIT
                || taken.last.duration_since(taken.first) >= WAIT_IN_ALL
        })
    }
}

impl State {
    fn found_taken(&mut self, path: &Path) {
        let now = Instant::now();
        let held_from = path.metadata().and_then(|meta| meta.modified()).ok();
        let mut taken = self
            .taken
            .filter(|taken| now.duration_since(taken.last) < GAP)
            .unwrap_or(Taken {
                first: now,
                since: now,
                last: now,
                held_from,
            });
        if taken.held_from != held_from {
            (taken.since, taken.held_from) = (now, held_from);
        }
        taken.last = now;
        self.taken = Some(taken);
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut state = self.lock.state();
        state.depth -= 1;
        if state.depth == 0 {
            state.holder = None;
            if let Some(file) = state.file.take() {
                release(&file);
            }
        }
    }
}

/// A lock that is taken or left, never waited for on the spot, and may be
/// held across requests. Released when dropped.
#[derive(Debug)]
pub(crate) struct Turn {
    /// `None`: no lock can be had on this file system.
    file: Option<File>,
}

impl Turn {
    /// [`Self::take`], trying for up to `wait`. `None`: another process kept it.
    pub(crate) fn wait(path: &Path, wait: Duration) -> Result<Option<Self>, Linked> {
        let latest = Instant::now() + wait;
        loop {
            Linked::check(path)?;
            if let Some(turn) = Self::take(path) {
                return Ok(Some(turn));
            }
            if Instant::now() >= latest {
                return Ok(None);
            }
            std::thread::sleep(STEP);
        }
    }

    /// `None`: another process has it, or it is [`Linked`].
    pub(crate) fn take(path: &Path) -> Option<Self> {
        match open_and_lock(path) {
            Ok(Opened::Locked(file)) => Some(Self { file: Some(file) }),
            Ok(Opened::Taken) => None,
            Ok(Opened::Linked) => {
                static WARNED: std::sync::Once = std::sync::Once::new();
                WARNED.call_once(|| log::warn!("Not used: {}", Linked(path.to_path_buf())));
                None
            }
            Err(e) => {
                // The data lock beside it has warned already.
                log::debug!("Going on without the lock {}: {e}", path.display());
                Some(Self { file: None })
            }
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        if let Some(file) = &self.file {
            release(file);
        }
    }
}

/// Closing the file would do, unless a program started this very moment has
/// inherited it and not closed it yet.
fn release(file: &File) {
    if let Err(e) = file.unlock() {
        log::debug!("A lock is released by closing its file only: {e}");
    }
}

enum Opened {
    Locked(File),
    /// Somebody else has the lock.
    Taken,
    /// See [`Linked`].
    Linked,
}

fn is_link(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|meta| meta.is_symlink())
}

fn open_and_lock(path: &Path) -> io::Result<Opened> {
    if is_link(path) {
        return Ok(Opened::Linked);
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    let file = match options.open(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            // Fails on anything that is there, a symlink too.
            match options.create_new(true).open(path) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(Opened::Taken),
                file => file?,
            }
        }
        file => file?,
    };
    match file.try_lock() {
        Ok(()) if is_link(path) => Ok(Opened::Linked),
        // Replaced meanwhile: a lock on what nobody else opens. Try again.
        Ok(()) if !is_at(&file, path)? => Ok(Opened::Taken),
        Ok(()) => {
            // For those who wait: see `Taken`.
            if let Err(e) = file.set_modified(SystemTime::now()) {
                log::debug!("{} can't be dated: {e}", path.display());
            }
            Ok(Opened::Locked(file))
        }
        Err(TryLockError::WouldBlock) => Ok(Opened::Taken),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// Whether `file` is what lies at `path`, not reached through a symlink.
#[cfg(unix)]
fn is_at(file: &File, path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let Ok(there) = path.symlink_metadata() else {
        return Ok(false);
    };
    let opened = file.metadata()?;
    Ok((opened.dev(), opened.ino()) == (there.dev(), there.ino()))
}

/// Windows doesn't let a file go that is open here, unless told to.
#[cfg(not(unix))]
fn is_at(_file: &File, _path: &Path) -> io::Result<bool> {
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn lock_of(root: &Path) -> FileLock {
        FileLock::of_data(&root.join("data/dev"))
    }

    #[test]
    fn the_data_and_what_is_put_away_share_a_lock_beside_them() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let live = lock_of(&root);
        assert_eq!(live.0.path, root.join("data.dev.lock"));
        let away = FileLock::of_data(&root.join("other-accounts/dev/ann@example.com"));
        assert!(Arc::ptr_eq(&live.0, &away.0));
        let other = FileLock::of_data(&root.join("data/prod"));
        assert!(!Arc::ptr_eq(&live.0, &other.0));
        assert_eq!(live.beside("sync"), root.join("sync.dev.lock"));
    }

    #[test]
    fn a_thread_takes_a_lock_it_has_again() {
        let tmp = TempDir::new().unwrap();
        let outer = lock_of(tmp.path()).hold().unwrap();
        let inner = lock_of(tmp.path()).hold().unwrap();
        drop(outer);
        assert!(!free_elsewhere(tmp.path()), "still held by the inner one");
        drop(inner);
        assert!(free_elsewhere(tmp.path()));
    }

    fn free_elsewhere(root: &Path) -> bool {
        std::thread::scope(|s| {
            s.spawn(|| lock_of(root).try_hold().is_some())
                .join()
                .unwrap()
        })
    }

    #[test]
    fn threads_take_turns() {
        let tmp = TempDir::new().unwrap();
        let count = tmp.path().join("count");
        std::fs::write(&count, "0").unwrap();
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    for _ in 0..50 {
                        let _held = lock_of(tmp.path()).hold().unwrap();
                        let n: u32 = std::fs::read_to_string(&count).unwrap().parse().unwrap();
                        std::fs::write(&count, (n + 1).to_string()).unwrap();
                    }
                });
            }
        });
        assert_eq!(std::fs::read_to_string(&count).unwrap(), "200");
    }

    #[test]
    fn a_lock_that_stays_taken_is_given_up_once_and_then_at_once() {
        let tmp = TempDir::new().unwrap();
        let lock = lock_of(tmp.path());
        // As another process would.
        let theirs = Turn::take(&lock.0.path).unwrap();
        let start = Instant::now();
        let e = lock.hold().unwrap_err();
        assert!(e.downcast_ref::<Busy>().is_some());
        assert!(start.elapsed() >= WAIT);
        assert!(lock.is_ready(), "asking says no at once now");
        let again = Instant::now();
        lock.hold().unwrap_err();
        assert!(again.elapsed() < Duration::from_millis(200));
        drop(theirs);
        assert!(lock.hold().is_ok());
    }

    #[test]
    fn holders_that_come_and_go_are_not_stuck() {
        let tmp = TempDir::new().unwrap();
        let lock = lock_of(tmp.path());
        lock.state().taken = None;
        let mut theirs = Turn::take(&lock.0.path).unwrap();
        for _ in 0..12 {
            for _ in 0..3 {
                assert!(!lock.is_ready());
                std::thread::sleep(WAIT / 30);
            }
            drop(theirs);
            theirs = Turn::take(&lock.0.path).unwrap();
        }
        assert!(!lock.is_ready(), "none of them had it for long");
    }

    #[test]
    fn without_a_lock_file_it_goes_on() {
        let tmp = TempDir::new().unwrap();
        std::fs::create_dir(tmp.path().join("data.dev.lock")).unwrap();
        assert!(lock_of(tmp.path()).hold().is_ok());
        assert!(Turn::take(&tmp.path().join("data.dev.lock")).is_some());
    }

    /// A viewer for an attachment outlives what was locked when it started.
    #[cfg(unix)]
    #[test]
    fn a_program_that_is_started_doesnt_get_the_lock() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("x.lock");
        let mut turn = Turn::take(&path).unwrap();
        let mut program = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        // As when this process ends: closed, not released.
        drop(turn.file.take());
        // A program that another test starts has it for the moment till it runs.
        let free = (0..200).any(|_| {
            std::thread::sleep(Duration::from_millis(20));
            Turn::take(&path).is_some()
        });
        program.kill().unwrap();
        program.wait().unwrap();
        assert!(free);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_neither_followed_nor_done_without() {
        let tmp = TempDir::new().unwrap();
        let lock = lock_of(tmp.path());
        let theirs = tmp.path().join("theirs");
        for exists in [false, true] {
            if exists {
                std::fs::write(&theirs, "precious").unwrap();
                let file = File::options().write(true).open(&theirs).unwrap();
                file.set_modified(SystemTime::UNIX_EPOCH).unwrap();
            }
            std::os::unix::fs::symlink(&theirs, &lock.0.path).unwrap();
            let e = lock.hold().unwrap_err();
            assert!(e.downcast_ref::<Linked>().is_some());
            assert!(lock.is_ready(), "waiting won't help");
            assert!(Turn::take(&lock.0.path).is_none());
            assert_eq!(theirs.exists(), exists);
            std::fs::remove_file(&lock.0.path).unwrap();
            assert!(lock.hold().is_ok());
            std::fs::remove_file(&lock.0.path).unwrap();
        }
        let modified = theirs.metadata().unwrap().modified().unwrap();
        assert_eq!(modified, SystemTime::UNIX_EPOCH);
    }
}
