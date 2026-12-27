//! Asking the terminal a question and reading the reply without `unsafe`.
//!
//! crossterm can't be used: it has no parser for the graphics reply and would
//! turn it into key presses. The reply is read from a second handle on the
//! terminal, opened non-blocking, so a terminal that never answers costs the
//! timeout and nothing is left waiting that could swallow a later key. The
//! flag belongs to that handle only; standard input is not affected.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::time::{Duration, Instant};

use super::detect::{Answer, Heard, QUERY, parse};

/// `O_NONBLOCK`, which the standard library doesn't name. `None` where it
/// isn't known: the terminal is then not asked.
const NON_BLOCKING: Option<i32> = if cfg!(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly"
)) {
    Some(0x4)
} else if cfg!(all(
    any(target_os = "linux", target_os = "android"),
    any(
        target_arch = "x86_64",
        target_arch = "x86",
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "riscv64"
    )
)) {
    Some(0o4000)
} else {
    None
};

/// Pause between two looks at the terminal.
const PAUSE: Duration = Duration::from_millis(2);

/// More than any real answer: a flood is not one.
const MOST: usize = 4096;

/// Send [`QUERY`] to the controlling terminal and wait at most `patience`.
pub(super) fn ask(patience: Duration) -> Heard {
    let Some((mut reader, mut writer)) = open() else {
        return Heard::NOT_ASKED;
    };
    if let Err(e) = writer.write_all(QUERY) {
        log::debug!("graphics query not sent: {e}");
        return Heard::NOT_ASKED;
    }
    let deadline = Instant::now() + patience;
    read_answer(&mut reader, || {
        std::thread::sleep(PAUSE);
        Instant::now() < deadline
    })
}

fn open() -> Option<(File, File)> {
    let flag = NON_BLOCKING?;
    let mut options = OpenOptions::new();
    let reader = options.read(true).custom_flags(flag).open("/dev/tty");
    let writer = OpenOptions::new().write(true).open("/dev/tty");
    Some((reader.ok()?, writer.ok()?))
}

/// Read until the answer is complete. `wait` is called when nothing has
/// arrived; it returns false once time is up.
fn read_answer(reader: &mut impl Read, mut wait: impl FnMut() -> bool) -> Heard {
    let mut input = Vec::new();
    let mut buffer = [0; 256];
    loop {
        match reader.read(&mut buffer) {
            Ok(n) if n > 0 => {
                input.extend_from_slice(&buffer[..n]);
                if let Some(answer) = parse(&input) {
                    return Heard { answer, input };
                }
                if input.len() > MOST {
                    log::debug!("no graphics reply in {} bytes; dropped", input.len());
                    input.clear();
                    break;
                }
            }
            Err(e) if !matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                log::debug!("graphics reply not read: {e}");
                break;
            }
            _ if wait() => {}
            _ => break,
        }
    }
    Heard {
        answer: Answer::Silent,
        input,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// Hands out one piece per read; an empty piece is "nothing yet".
    struct Pieces(VecDeque<&'static [u8]>);

    impl Read for Pieces {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            match self.0.pop_front() {
                Some(piece) if !piece.is_empty() => {
                    buffer[..piece.len()].copy_from_slice(piece);
                    Ok(piece.len())
                }
                _ => Err(ErrorKind::WouldBlock.into()),
            }
        }
    }

    fn heard(pieces: &[&'static [u8]], waits: usize) -> Heard {
        let mut left = waits;
        read_answer(&mut Pieces(pieces.iter().copied().collect()), || {
            left = left.saturating_sub(1);
            left > 0
        })
    }

    fn answer(pieces: &[&'static [u8]], waits: usize) -> Answer {
        heard(pieces, waits).answer
    }

    #[test]
    fn an_answer_in_pieces_is_put_together() {
        let pieces: &[&[u8]] = &[b"", b"\x1b_Gi=3", b"1;OK\x1b", b"", b"\\\x1b[?6", b"2c"];
        assert_eq!(answer(pieces, 10), Answer::Graphics);
        assert_eq!(answer(&[b"\x1b[?62c"], 10), Answer::NoGraphics);
    }

    #[test]
    fn a_terminal_that_never_finishes_is_given_up_on() {
        assert_eq!(answer(&[], 5), Answer::Silent);
        assert_eq!(answer(&[b"\x1b_Gi=31;OK\x1b\\"], 5), Answer::Silent);
        let flood = heard(&[&[b'x'; 200][..]; 40], 5);
        assert_eq!(flood.answer, Answer::Silent);
        assert!(flood.input.is_empty(), "no one typed that");
    }

    #[test]
    fn what_was_typed_meanwhile_is_handed_back() {
        let pieces: &[&[u8]] = &[b"2", b"\x1b_Gi=31;OK\x1b\\", b"j\x1b[?62c"];
        assert_eq!(heard(pieces, 10).input, pieces.concat());
        assert_eq!(heard(&[b"2j"], 5).input, b"2j");
    }

    /// Run by hand in a real terminal:
    /// `cargo test real_terminal -- --ignored --nocapture`.
    #[test]
    #[ignore = "asks the terminal it runs in"]
    fn real_terminal() {
        use ratatui::crossterm::terminal::{disable_raw_mode, enable_raw_mode};
        enable_raw_mode().unwrap();
        let start = Instant::now();
        let answer = ask(Duration::from_millis(200)).answer;
        let took = start.elapsed();
        disable_raw_mode().unwrap();
        println!("answer: {answer:?} in {took:?}");
    }
}
