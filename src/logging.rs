//! Log sink: `warn`+ goes to `<profile root>/irkless.log`, never to stderr.
//!
//! stderr is the TUI's screen, so a log line written there paints over it.
//! The file is size-capped: once it passes [`MAX_LOG_BYTES`] it is rotated to
//! `irkless.log.1` (one generation kept), at startup and mid-session alike.
//! `RUST_LOG` still sets the filter; it no longer moves output to stderr.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::core::sanitize::sanitize_line;
use crate::fs_security::set_private_file_permissions;

pub(crate) const LOG_FILE: &str = "irkless.log";
const MAX_LOG_BYTES: u64 = 1024 * 1024;
const DEFAULT_FILTER: &str = "warn";

/// Install the global logger, writing to `profile_root`/[`LOG_FILE`]. If the
/// file can't be opened, logging stays off rather than failing the launch.
pub(crate) fn init(profile_root: &Path) {
    let env = env_logger::Env::default().default_filter_or(DEFAULT_FILTER);
    let mut builder = env_logger::Builder::from_env(env);
    match CappedLog::open(profile_root.join(LOG_FILE), MAX_LOG_BYTES) {
        Ok(sink) => {
            builder
                .target(env_logger::Target::Pipe(Box::new(sink)))
                .format(|out, record| {
                    let time = out.timestamp();
                    write_record(out, &time, record)
                });
        }
        Err(_) => {
            builder.filter_level(log::LevelFilter::Off);
        }
    }
    // A second init (tests) is harmless: keep whichever logger won.
    let _ = builder.try_init();
}

/// One record on one line. A message can quote a server's reply or a title,
/// so it is made safe to print: no forged lines, and nothing that acts on the
/// terminal when the file is shown.
fn write_record(
    out: &mut impl Write,
    time: &impl std::fmt::Display,
    record: &log::Record<'_>,
) -> io::Result<()> {
    writeln!(
        out,
        "[{time} {:<5} {}] {}",
        record.level(),
        record.target(),
        sanitize_line(&record.args().to_string())
    )
}

/// Append-only file writer that rotates to `<path>.1` once it passes `cap`.
struct CappedLog {
    path: PathBuf,
    file: File,
    written: u64,
    cap: u64,
}

impl CappedLog {
    fn open(path: PathBuf, cap: u64) -> io::Result<Self> {
        let existing = fs::metadata(&path).map_or(0, |m| m.len());
        if existing >= cap {
            rotate(&path)?;
        }
        let file = open_append(&path)?;
        let written = file.metadata()?.len();
        Ok(Self {
            path,
            file,
            written,
            cap,
        })
    }
}

impl Write for CappedLog {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.written >= self.cap {
            self.file.flush()?;
            rotate(&self.path)?;
            self.file = open_append(&self.path)?;
            self.written = 0;
        }
        let n = self.file.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn rotate(path: &Path) -> io::Result<()> {
    let mut rotated = path.as_os_str().to_owned();
    rotated.push(".1");
    fs::rename(path, rotated)
}

fn open_append(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    // Log lines can carry task titles and URLs: same 0600 as the cache.
    set_private_file_permissions(path).map_err(io::Error::other)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn appends_and_creates_private_file() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(LOG_FILE);
        let mut log = CappedLog::open(path.clone(), 1024).unwrap();
        log.write_all(b"one\n").unwrap();
        drop(log);
        let mut log = CappedLog::open(path.clone(), 1024).unwrap();
        log.write_all(b"two\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "one\ntwo\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn a_record_is_one_line_without_control_characters() {
        let mut out = Vec::new();
        write_record(
            &mut out,
            &"NOW",
            &log::Record::builder()
                .level(log::Level::Warn)
                .target("irkless::api")
                .args(format_args!("refused: \u{1b}[2Jno\r\n[NOW ERROR x] forged"))
                .build(),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "[NOW WARN  irkless::api] refused: no [NOW ERROR x] forged\n"
        );
    }

    #[test]
    fn rotates_mid_session_once_past_the_cap() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(LOG_FILE);
        let mut log = CappedLog::open(path.clone(), 8).unwrap();
        log.write_all(b"12345678").unwrap();
        log.write_all(b"next\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "next\n");
        let rotated = dir.path().join(format!("{LOG_FILE}.1"));
        assert_eq!(fs::read_to_string(rotated).unwrap(), "12345678");
    }

    #[test]
    fn rotates_an_oversized_file_at_open() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(LOG_FILE);
        fs::write(&path, b"0123456789").unwrap();
        let mut log = CappedLog::open(path.clone(), 8).unwrap();
        log.write_all(b"fresh\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "fresh\n");
        let rotated = dir.path().join(format!("{LOG_FILE}.1"));
        assert_eq!(fs::read_to_string(rotated).unwrap(), "0123456789");
    }
}
