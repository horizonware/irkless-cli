//! Pictures in terminals that can show them.
//!
//! [`detect`] asks the terminal, once, whether it can; [`encode`] turns a
//! decoded image into the bytes that show it. Two protocols:
//!
//! - kitty graphics (kitty, Ghostty, WezTerm, and multiplexers that pass
//!   images on, such as herdr):
//!   <https://sw.kovidgoyal.net/kitty/graphics-protocol/>
//! - iTerm2 inline images: <https://iterm2.com/documentation-images.html>
//!
//! The terminal is only ever sent pixels this app encoded itself
//! ([`encode::Picture`]), never a file as it was downloaded, so a hostile
//! file can't reach the terminal's own image decoder.

mod base64;
pub(crate) mod detect;
pub(crate) mod encode;
pub(crate) mod late_reply;
#[cfg(unix)]
mod tty;
mod typed;

/// How a terminal shows images.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Protocol {
    Kitty,
    Iterm2,
}
