//! The terminal as the event loop draws on it: the frames, and the image
//! preview on top of them.
//!
//! Ratatui knows text cells only, so the image is sent after the frame, over
//! cells the frame leaves blank, and only when it, its place or the terminal
//! changed: an ordinary redraw doesn't touch it.

use std::io::{self, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{Clear, ClearType, window_size};
use ratatui::layout::Rect;
use ratatui::style::Color;

use crate::app::{App, Fitted};
use crate::graphics::detect::{Detected, KeyboardProbe, detect};
use crate::graphics::late_reply::LateReply;
use crate::graphics::{Protocol, encode};

/// Whether a kitty image may be on screen. [`take_down_image`] reads it where
/// there is no [`Screen`]: when the terminal is handed back, also in a panic.
static IMAGE_SHOWN: AtomicBool = AtomicBool::new(false);

/// Used while the terminal doesn't say how large a cell is: most fonts are
/// about twice as high as wide.
const USUAL_CELL: (u16, u16) = (10, 20);

/// An image as it was sent. When any of this changes it is sent again.
struct Placed {
    image: Arc<Fitted>,
    cells: Rect,
    /// The pane behind it: a new theme repaints the cells, and some terminals
    /// keep the image in them.
    background: Color,
}

impl Placed {
    fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.image, &other.image)
            && self.cells == other.cells
            && self.background == other.background
    }
}

pub(super) struct Screen<'t, W: Write> {
    terminal: &'t mut Terminal<CrosstermBackend<W>>,
    no_color: bool,
    placed: Option<Placed>,
    /// The terminal's size in the last frame.
    area: Rect,
}

impl<'t, W: Write> Screen<'t, W> {
    pub(super) fn new(terminal: &'t mut Terminal<CrosstermBackend<W>>, no_color: bool) -> Self {
        Self {
            terminal,
            no_color,
            placed: None,
            area: Rect::default(),
        }
    }

    /// Wipe the terminal; the next [`Self::draw`] draws everything again.
    pub(super) fn clear(&mut self, app: &App) -> io::Result<()> {
        self.remove_image(app.image_preview.protocol)?;
        self.terminal.clear()
    }

    pub(super) fn draw(&mut self, app: &mut App) -> io::Result<()> {
        let no_color = self.no_color;
        let frame = self.terminal.draw(|f| {
            if no_color {
                crate::theme::no_color::draw_without_colour(app, f);
            } else {
                app.ui(f);
            }
        })?;
        let resized = std::mem::replace(&mut self.area, frame.area) != frame.area;
        let wanted = app.image_on_screen().map(|(image, cells)| Placed {
            image: Arc::clone(image),
            cells,
            background: frame.buffer[cells.as_position()].bg,
        });
        self.place_image(app, wanted, resized)
    }

    fn place_image(
        &mut self,
        app: &mut App,
        wanted: Option<Placed>,
        resized: bool,
    ) -> io::Result<()> {
        let Some(protocol) = app.image_preview.protocol else {
            return Ok(());
        };
        let stays = match (&self.placed, &wanted) {
            (None, None) => true,
            (Some(old), Some(new)) => old.is(new) && !resized,
            _ => false,
        };
        if stays {
            return Ok(());
        }
        if self.placed.is_some() {
            self.remove_image(Some(protocol))?;
            if protocol == Protocol::Iterm2 {
                // Its images go only when their cells are written, and the
                // frame thinks those are blank already.
                app.loop_flags.needs_clear = true;
                return Ok(());
            }
        }
        let Some(new) = wanted else {
            return Ok(());
        };
        if let Some(bytes) = encode::show(protocol, &new.image.picture, new.cells) {
            IMAGE_SHOWN.store(protocol == Protocol::Kitty, Ordering::Relaxed);
            self.send(&bytes)?;
        } else {
            log::warn!("The image preview is too large for this terminal");
        }
        // Remembered either way, so it isn't tried on every frame.
        self.placed = Some(new);
        Ok(())
    }

    fn remove_image(&mut self, protocol: Option<Protocol>) -> io::Result<()> {
        if self.placed.take().is_some()
            && let Some(bytes) = protocol.and_then(encode::remove)
        {
            self.send(&bytes)?;
            IMAGE_SHOWN.store(false, Ordering::Relaxed);
        }
        Ok(())
    }

    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        let backend = self.terminal.backend_mut();
        backend.write_all(bytes)?;
        Write::flush(backend)
    }
}

/// Take an image down when the terminal is handed back.
pub(super) fn take_down_image(out: &mut impl Write) {
    if IMAGE_SHOWN.swap(false, Ordering::Relaxed)
        && let Some(bytes) = encode::remove(Protocol::Kitty)
    {
        // Best effort: leaving the alternate screen follows either way.
        let _ = out.write_all(&bytes).and_then(|()| out.flush());
    }
}

/// What [`detect_images`] found.
static IMAGES: OnceLock<Detected> = OnceLock::new();

/// Find out, once, whether the terminal shows images. Call it before anything
/// is drawn or reads an event: the reply can't be taken for keys then, and a
/// terminal that printed the question is wiped without ratatui noticing.
pub(super) fn detect_images(probe: KeyboardProbe) {
    let mut stdout = io::stdout();
    let is_terminal = stdout.is_terminal() && io::stdin().is_terminal();
    let found = detect(is_terminal, probe);
    log::info!("Image previews: {found:?}");
    if is_terminal && let Err(e) = execute!(stdout, Clear(ClearType::All)) {
        log::warn!("Clearing the screen failed: {e}");
    }
    let _ = IMAGES.set(found);
}

/// Tell the app what [`detect_images`] found. Returns the guard for a reply
/// that is still on its way.
pub(super) fn use_image_support(app: &mut App) -> Option<LateReply> {
    let found = IMAGES.get()?;
    app.image_preview.protocol = found.protocol;
    found.reply_pending.then(|| LateReply::new(Instant::now()))
}

/// A cell's width and height in pixels.
pub(super) fn cell_pixels() -> (u16, u16) {
    let Ok(size) = window_size() else {
        return USUAL_CELL;
    };
    let cell = |pixels: u16, count: u16| pixels.checked_div(count).unwrap_or(0);
    match (cell(size.width, size.columns), cell(size.height, size.rows)) {
        (0, _) | (_, 0) => USUAL_CELL,
        cell => cell,
    }
}

#[cfg(test)]
#[path = "screen_tests.rs"]
mod tests;
