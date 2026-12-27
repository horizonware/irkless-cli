//! The bytes that show and remove a picture.
//!
//! Kitty images are placed directly at a cell, under an id, rather than with
//! Unicode placeholders: `WezTerm` has no placeholder support, and herdr
//! tracks direct placements itself, so they follow its pane when it moves,
//! hides or is covered. They ask the terminal for no reply (`q=2`): one would
//! arrive as key presses.

use std::io::Write as _;

use anyhow::{Context, Result};
use image::codecs::png::PngEncoder;
use image::{DynamicImage, ImageEncoder};
use ratatui::layout::Rect;

use super::{Protocol, base64};

/// The most base64 one kitty escape code may carry.
const KITTY_CHUNK: usize = 4096;

/// The longest control sequence iTerm2 takes.
const ITERM2_MAX_SEQUENCE: usize = 1_048_576;

/// The id every kitty image of ours carries, so removing one can't touch
/// another program's. There is never more than one on screen.
const KITTY_ID: u32 = 0x49_52_4B;

/// An image encoded by this app from decoded pixels. There is no way to make
/// one from a file's own bytes.
pub(crate) struct Picture {
    png: Vec<u8>,
}

impl Picture {
    /// Encode `image` as a plain PNG: pixels only, no metadata.
    pub(crate) fn encode(image: &DynamicImage) -> Result<Self> {
        let pixels = image.to_rgba8();
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(
                &pixels,
                pixels.width(),
                pixels.height(),
                image::ColorType::Rgba8,
            )
            .context("encode the image for the terminal")?;
        Ok(Self { png })
    }
}

/// The bytes that draw `picture` over the cells of `area`, which the caller
/// has given the picture's shape. The cursor ends where it was. `None` when
/// the area is empty or the terminal wouldn't take a picture this large.
pub(crate) fn show(protocol: Protocol, picture: &Picture, area: Rect) -> Option<Vec<u8>> {
    if area.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(base64::encoded_len(picture.png.len()) + 256);
    // Save the cursor, go to the area's first cell (counted from 1).
    let (row, column) = (u32::from(area.y) + 1, u32::from(area.x) + 1);
    write!(out, "\x1b7\x1b[{row};{column}H").ok()?;
    match protocol {
        Protocol::Kitty => kitty(&mut out, picture, area)?,
        Protocol::Iterm2 => iterm2(&mut out, picture, area)?,
    }
    out.extend_from_slice(b"\x1b8");
    Some(out)
}

/// The bytes that remove the picture [`show`] drew. `None` for iTerm2, whose
/// images live in the cells: writing those cells again removes them.
pub(crate) fn remove(protocol: Protocol) -> Option<Vec<u8>> {
    match protocol {
        Protocol::Kitty => Some(format!("\x1b_Ga=d,d=I,i={KITTY_ID},q=2\x1b\\").into_bytes()),
        Protocol::Iterm2 => None,
    }
}

/// Transmit and display in one action. `c`/`r`: the cells to fill; `C=1`:
/// leave the cursor alone, which also stops a scroll at the last row.
fn kitty(out: &mut Vec<u8>, picture: &Picture, area: Rect) -> Option<()> {
    let data = base64::encode(&picture.png);
    let mut chunks = data.as_bytes().chunks(KITTY_CHUNK).peekable();
    let mut keys = format!(
        "a=T,f=100,t=d,i={KITTY_ID},p=1,c={},r={},C=1,",
        area.width, area.height
    );
    while let Some(chunk) = chunks.next() {
        let more = u8::from(chunks.peek().is_some());
        write!(out, "\x1b_G{keys}q=2,m={more};").ok()?;
        out.extend_from_slice(chunk);
        out.extend_from_slice(b"\x1b\\");
        // Later chunks carry only `m` and `q`.
        keys.clear();
    }
    Some(())
}

fn iterm2(out: &mut Vec<u8>, picture: &Picture, area: Rect) -> Option<()> {
    let start = out.len();
    write!(
        out,
        "\x1b]1337;File=inline=1;size={};width={};height={};preserveAspectRatio=1;\
         doNotMoveCursor=1:{}\x07",
        picture.png.len(),
        area.width,
        area.height,
        base64::encode(&picture.png)
    )
    .ok()?;
    (out.len() - start <= ITERM2_MAX_SEQUENCE).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    /// Noise, so the PNG can't shrink to a single chunk.
    fn noise(width: u32, height: u32) -> DynamicImage {
        let mut seed = 1u32;
        DynamicImage::ImageRgba8(RgbaImage::from_fn(width, height, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            Rgba(seed.to_be_bytes())
        }))
    }

    fn shown(protocol: Protocol, image: &DynamicImage, area: Rect) -> String {
        let picture = Picture::encode(image).unwrap();
        String::from_utf8(show(protocol, &picture, area).unwrap()).unwrap()
    }

    /// The control keys and payload of every kitty escape code in `text`.
    fn kitty_codes(text: &str) -> Vec<(&str, &str)> {
        text.split("\x1b_G")
            .skip(1)
            .map(|code| code.split_once("\x1b\\").unwrap().0)
            .map(|code| code.split_once(';').unwrap())
            .collect()
    }

    #[test]
    fn a_kitty_picture_is_chunked_and_decodes_to_the_same_pixels() {
        let image = noise(60, 40);
        let text = shown(Protocol::Kitty, &image, Rect::new(4, 9, 20, 6));
        assert!(text.starts_with("\x1b7\x1b[10;5H\x1b_Ga=T,"), "{text:.40}");
        assert!(text.ends_with("\x1b\\\x1b8"));

        let codes = kitty_codes(&text);
        assert!(codes.len() > 2, "{}", codes.len());
        let last = codes.len() - 1;
        for (i, (keys, data)) in codes.iter().enumerate() {
            assert!(data.len() <= KITTY_CHUNK);
            assert!(i == last || data.len() % 4 == 0);
            let more = u8::from(i != last);
            let expected = if i == 0 {
                format!("a=T,f=100,t=d,i=4805195,p=1,c=20,r=6,C=1,q=2,m={more}")
            } else {
                format!("q=2,m={more}")
            };
            assert_eq!(*keys, expected);
        }
        let data: String = codes.iter().map(|(_, data)| *data).collect();
        let back = image::load_from_memory(&base64::decode(&data)).unwrap();
        assert_eq!(back.to_rgba8(), image.to_rgba8());
    }

    #[test]
    fn an_iterm2_picture_names_its_cells_and_keeps_the_cursor() {
        let image = noise(8, 8);
        let text = shown(Protocol::Iterm2, &image, Rect::new(0, 0, 12, 5));
        let (keys, data) = text.split_once(':').unwrap();
        assert!(keys.starts_with("\x1b7\x1b[1;1H\x1b]1337;File=inline=1;size="));
        assert!(keys.ends_with(";width=12;height=5;preserveAspectRatio=1;doNotMoveCursor=1"));
        let data = data.strip_suffix("\x07\x1b8").unwrap();
        let back = image::load_from_memory(&base64::decode(data)).unwrap();
        assert_eq!(back.to_rgba8(), image.to_rgba8());
    }

    #[test]
    fn what_a_terminal_would_not_take_is_not_sent() {
        let small = Picture::encode(&noise(2, 2)).unwrap();
        for protocol in [Protocol::Kitty, Protocol::Iterm2] {
            assert!(show(protocol, &small, Rect::new(3, 3, 0, 4)).is_none());
        }
        let large = Picture::encode(&noise(600, 400)).unwrap();
        let area = Rect::new(0, 0, 10, 10);
        assert!(show(Protocol::Iterm2, &large, area).is_none());
        assert!(show(Protocol::Kitty, &large, area).is_some());
    }

    #[test]
    fn removing_names_only_our_image() {
        assert_eq!(
            remove(Protocol::Kitty).unwrap(),
            b"\x1b_Ga=d,d=I,i=4805195,q=2\x1b\\"
        );
        assert!(remove(Protocol::Iterm2).is_none());
    }
}
