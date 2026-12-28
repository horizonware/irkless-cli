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

use anyhow::{Context, Result};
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
                state.file = match open_and_lock(&self.0.path) {
                    Ok(Some(file)) => Some(file),
                    Ok(None) => {
                        state.found_taken(&self.0.path);
                        return None;
                    }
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
    /// rule. The error is [`Busy`].
    pub(crate) fn hold(&self) -> Result<Held> {
        loop {
            if let Some(held) = self.hold_now()? {
                return Ok(held);
            }
            std::thread::sleep(STEP);
        }
    }

    /// Take the lock without waiting. `None`: it is taken; try again a little
    /// later. The error is [`Busy`]: that has gone on for too long.
    pub(crate) fn hold_now(&self) -> Result<Option<Held>> {
        match self.try_hold() {
            None if self.is_stuck() => Err(Busy.into()),
            held => Ok(held),
        }
    }

    /// Whether the lock could be taken now, or is stuck, so that
    /// [`Self::hold`] won't wait. For whoever must not wait on the spot: ask
    /// again a little later.
    pub(crate) fn is_ready(&self) -> bool {
        self.try_hold().is_some() || self.is_stuck()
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
    /// `None`: another process has it.
    pub(crate) fn take(path: &Path) -> Option<Self> {
        match open_and_lock(path) {
            Ok(Some(file)) => Some(Self { file: Some(file) }),
            Ok(None) => None,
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

/// `None`: somebody else has the lock.
fn open_and_lock(path: &Path) -> io::Result<Option<File>> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    match file.try_lock() {
        Ok(()) => {
            // For those who wait: see `Taken`.
            if let Err(e) = file.set_modified(SystemTime::now()) {
                log::debug!("{} can't be dated: {e}", path.display());
            }
            Ok(Some(file))
        }
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// Where the locks of a sync are, for the data in `dir`: `name` is `sync` or
/// `push`.
pub(crate) fn beside_data(dir: &Path, name: &str) -> Result<PathBuf> {
    let data = FileLock::of_data(dir);
    let file = data.0.path.file_name().and_then(|n| n.to_str());
    let file = file.context("a lock file has a name")?;
    Ok(data.0.path.with_file_name(file.replacen("data", name, 1)))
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
        assert_eq!(
            beside_data(&root.join("data/dev"), "sync").unwrap(),
            root.join("sync.dev.lock")
        );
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
}
