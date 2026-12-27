//! What a JPEG's segments say about it before any pixel is decoded: how much
//! work and memory it takes, and which way up it is.

use image::{RgbaImage, imageops};

/// Everything is zero, or as stored, when the file doesn't say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct JpegInfo {
    /// How often the decoder goes over the image.
    pub scans: u64,
    /// The values stored for all components: fewer than three a pixel when
    /// colour is stored at a lower resolution.
    samples: u64,
    components: u64,
    progressive: bool,
    /// Whether it can be scaled while it is decoded.
    pub can_scale: bool,
    pub orientation: Orientation,
}

impl JpegInfo {
    /// Walks the segments up to the end marker as the decoder does, so an
    /// embedded thumbnail or data after the image doesn't count.
    pub(super) fn read(data: &[u8]) -> Self {
        const SOS: u8 = 0xDA;
        const EOI: u8 = 0xD9;
        const APP1: u8 = 0xE1;
        let mut info = Self::default();
        let mut orientation = None;
        let mut pos = 2; // past the start marker
        while let Some(marker) = next_marker(data, &mut pos) {
            // Restart markers and other bare ones carry no length.
            if matches!(marker, 0x01 | 0xD0..=0xD8) {
                continue;
            }
            if marker == EOI {
                break;
            }
            info.scans += u64::from(marker == SOS);
            let Some(&[high, low]) = data.get(pos..pos + 2) else {
                break;
            };
            let end = pos + usize::from(u16::from_be_bytes([high, low])).max(2);
            let segment = data.get(pos + 2..end).unwrap_or_default();
            match marker {
                APP1 if orientation.is_none() => orientation = exif_orientation(segment),
                // Tables that share the range of the frame headers.
                0xC4 | 0xC8 | 0xCC => {}
                0xC0..=0xCF if info.components == 0 => info.read_frame(marker, segment),
                _ => {}
            }
            pos = end;
        }
        info.orientation = orientation.unwrap_or_default();
        info
    }

    fn read_frame(&mut self, marker: u8, segment: &[u8]) {
        let Some((&[_, h1, h0, w1, w0, _], components)) = segment.split_first_chunk() else {
            return;
        };
        let height = u64::from(u16::from_be_bytes([h1, h0]));
        let width = u64::from(u16::from_be_bytes([w1, w0]));
        let sampling = || {
            components
                .chunks_exact(3)
                .map(|component| (u64::from(component[1] >> 4), u64::from(component[1] & 15)))
        };
        let most_h = sampling().map(|(h, _)| h).max().unwrap_or(1).max(1);
        let most_v = sampling().map(|(_, v)| v).max().unwrap_or(1).max(1);
        // Stored in blocks of 8 x 8, for whole groups of blocks.
        let groups = width.div_ceil(8 * most_h) * height.div_ceil(8 * most_v);
        self.samples = sampling().map(|(h, v)| groups * h * v * 64).sum();
        self.components = sampling().count() as u64;
        self.progressive = matches!(marker, 0xC2 | 0xC6 | 0xCA | 0xCE);
        self.can_scale = matches!(marker, 0xC0..=0xC2);
    }

    /// The most bytes decoding takes when the image is scaled from `stored` to
    /// `decoded` meanwhile. Two bytes for each stored value, as they can pile up
    /// waiting for a busy thread, and two more in a progressive image, which
    /// also keeps all of them to the end. Then the scaled planes, the pixels
    /// made of them, and a copy.
    pub(super) fn memory(&self, stored: (u32, u32), decoded: (u32, u32)) -> u64 {
        let pixels = |(width, height)| u64::from(width) * u64::from(height);
        let planes = self.samples * pixels(decoded) / pixels(stored).max(1);
        let kept = if self.progressive { 4 } else { 2 };
        self.samples * kept + planes + pixels(decoded) * self.components * 2
    }
}

/// The next marker at or after `pos`, leaving `pos` behind it. Skips image
/// data, where a real `FF` byte is followed by `00`, and fill bytes.
fn next_marker(data: &[u8], pos: &mut usize) -> Option<u8> {
    loop {
        *pos += data.get(*pos..)?.iter().position(|b| *b == 0xFF)?;
        *pos += data[*pos..].iter().position(|b| *b != 0xFF)?;
        let marker = data[*pos];
        *pos += 1;
        if marker != 0 {
            return Some(marker);
        }
    }
}

/// How to turn a stored image upright: the EXIF value, 1 to 8.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Orientation(u8);

impl Default for Orientation {
    fn default() -> Self {
        Self(1)
    }
}

impl Orientation {
    /// The size once upright, from the stored one, or the other way round.
    pub(super) const fn shown(self, (width, height): (u32, u32)) -> (u32, u32) {
        if self.0 >= 5 {
            (height, width)
        } else {
            (width, height)
        }
    }

    pub(super) fn apply(self, image: RgbaImage) -> RgbaImage {
        match self.0 {
            2 => imageops::flip_horizontal(&image),
            3 => imageops::rotate180(&image),
            4 => imageops::flip_vertical(&image),
            5 => imageops::flip_horizontal(&imageops::rotate90(&image)),
            6 => imageops::rotate90(&image),
            7 => imageops::flip_horizontal(&imageops::rotate270(&image)),
            8 => imageops::rotate270(&image),
            _ => image,
        }
    }
}

/// The orientation in an APP1 segment. `None` when it isn't EXIF, has none, or
/// is broken in any way.
fn exif_orientation(segment: &[u8]) -> Option<Orientation> {
    const TAG: u16 = 0x0112;
    const SHORT: u16 = 3;
    let tiff = segment.strip_prefix(b"Exif\0\0")?;
    let little = match tiff.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let u16_at = |at: usize| {
        let bytes = *tiff.get(at..)?.first_chunk()?;
        Some(if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let bytes = *tiff.get(4..)?.first_chunk()?;
    let directory = if little {
        u32::from_le_bytes(bytes)
    } else {
        u32::from_be_bytes(bytes)
    };
    // Entries of 12 bytes: tag, type, count, value. A segment is 64 KiB at
    // most, which bounds both the offsets and the loop.
    let directory = usize::from(u16::try_from(directory).ok()?);
    let entries = usize::from(u16_at(directory)?);
    let entry = (0..entries)
        .map(|n| directory + 2 + n * 12)
        .take_while(|at| *at < tiff.len())
        .find(|at| u16_at(*at) == Some(TAG))?;
    let value = (u16_at(entry + 2)? == SHORT).then(|| u16_at(entry + 8))??;
    let value = u8::try_from(value).ok().filter(|v| (1..=8).contains(v))?;
    Some(Orientation(value))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    const PROGRESSIVE: &[u8] = include_bytes!("../../../tests/fixtures/preview/progressive.jpg");

    /// `jpeg` with `exif` as its EXIF data.
    pub(in crate::app::display) fn with_exif(jpeg: &[u8], exif: &[u8]) -> Vec<u8> {
        let length = u16::try_from(exif.len() + 8).unwrap();
        let mut tagged = jpeg[..2].to_vec();
        tagged.extend_from_slice(&[0xFF, 0xE1]);
        tagged.extend_from_slice(&length.to_be_bytes());
        tagged.extend_from_slice(b"Exif\0\0");
        tagged.extend_from_slice(exif);
        tagged.extend_from_slice(&jpeg[2..]);
        tagged
    }

    /// EXIF data with some other tag and then this orientation.
    pub(in crate::app::display) fn exif(little: bool, orientation: u16) -> Vec<u8> {
        let short = |n: u16| {
            if little {
                n.to_le_bytes()
            } else {
                n.to_be_bytes()
            }
        };
        let long = |n: u32| {
            if little {
                n.to_le_bytes()
            } else {
                n.to_be_bytes()
            }
        };
        let mut exif = if little { b"II*\0" } else { b"MM\0*" }.to_vec();
        exif.extend_from_slice(&long(8));
        exif.extend_from_slice(&short(2));
        for (tag, value) in [(0x010F, 7), (0x0112, orientation)] {
            exif.extend_from_slice(&short(tag));
            exif.extend_from_slice(&short(3));
            exif.extend_from_slice(&long(1));
            exif.extend_from_slice(&short(value));
            exif.extend_from_slice(&[0, 0]);
        }
        exif.extend_from_slice(&long(0));
        exif
    }

    fn orientation(exif: &[u8]) -> u8 {
        JpegInfo::read(&with_exif(PROGRESSIVE, exif)).orientation.0
    }

    #[test]
    fn the_orientation_is_read_in_either_byte_order() {
        assert_eq!(JpegInfo::read(PROGRESSIVE).orientation.0, 1);
        for little in [true, false] {
            for value in 1..=8 {
                assert_eq!(orientation(&exif(little, value)), value as u8);
            }
        }
    }

    #[test]
    fn a_broken_orientation_means_none() {
        for value in [0, 9, 0x0106, u16::MAX] {
            assert_eq!(orientation(&exif(true, value)), 1, "{value}");
        }
        let whole = exif(true, 6);
        // The value ends eight bytes before the data does.
        for end in 0..whole.len() - 6 {
            assert_eq!(orientation(&whole[..end]), 1, "cut at {end}");
        }
        for (at, bytes) in [
            (0, &b"XX"[..]),
            // The directory far away, or on top of the header.
            (4, &[0xFF; 4]),
            (4, &[0; 4]),
            // The type of the value.
            (8 + 2 + 12 + 2, &[4]),
        ] {
            let mut broken = whole.clone();
            broken[at..at + bytes.len()].copy_from_slice(bytes);
            assert_eq!(orientation(&broken), 1, "{at}");
        }
        // More entries claimed than there are: those there still count.
        let mut many = whole;
        many[8..10].copy_from_slice(&[0xFF; 2]);
        assert_eq!(orientation(&many), 6);
    }

    /// Each stored corner pixel must end up where the standard says.
    #[test]
    fn every_orientation_turns_the_image_upright() {
        // Two wide and three high as shown: 1 2 / 3 4 / 5 6.
        for (value, width, stored) in [
            (1, 2, [1, 2, 3, 4, 5, 6]),
            (2, 2, [2, 1, 4, 3, 6, 5]),
            (3, 2, [6, 5, 4, 3, 2, 1]),
            (4, 2, [5, 6, 3, 4, 1, 2]),
            (5, 3, [1, 3, 5, 2, 4, 6]),
            (6, 3, [2, 4, 6, 1, 3, 5]),
            (7, 3, [6, 4, 2, 5, 3, 1]),
            (8, 3, [5, 3, 1, 6, 4, 2]),
        ] {
            let pixels = stored.iter().flat_map(|n| [*n, 0, 0, 255]).collect();
            let image = RgbaImage::from_raw(width, 6 / width, pixels).unwrap();
            let orientation = Orientation(value);
            assert_eq!(orientation.shown(image.dimensions()), (2, 3));
            let shown = orientation.apply(image);
            let shown: Vec<u8> = shown.pixels().map(|p| p[0]).collect();
            assert_eq!(shown, [1, 2, 3, 4, 5, 6], "{value}");
        }
    }

    /// A frame header with these sampling factors.
    pub(in crate::app::display) fn frame(
        marker: u8,
        width: u16,
        height: u16,
        sampling: &[u8],
    ) -> Vec<u8> {
        let ([h1, h0], [w1, w0]) = (height.to_be_bytes(), width.to_be_bytes());
        let count = sampling.len() as u8;
        let mut jpeg = vec![0xFF, marker, 0, 8 + 3 * count, 8];
        jpeg.extend_from_slice(&[h1, h0, w1, w0, count]);
        for (id, sampling) in sampling.iter().enumerate() {
            jpeg.extend_from_slice(&[id as u8, *sampling, 0]);
        }
        jpeg
    }

    fn read_frame(frame: &[u8]) -> JpegInfo {
        JpegInfo::read(&[&[0xFF, 0xD8], frame].concat())
    }

    #[test]
    fn the_memory_estimate_follows_the_frame_header() {
        const MB: u64 = 1_000_000;
        let memory = |marker, sampling: &[u8], decoded| {
            let info = read_frame(&frame(marker, 8_000, 5_000, sampling));
            assert!(info.can_scale);
            info.memory((8_000, 5_000), decoded) / MB
        };
        // Unscaled, colour at full and at a quarter of the resolution.
        assert_eq!(memory(0xC0, &[0x11, 0x11, 0x11], (8_000, 5_000)), 600);
        assert_eq!(memory(0xC0, &[0x22, 0x11, 0x11], (8_000, 5_000)), 420);
        assert_eq!(memory(0xC0, &[0x11, 0x11, 0x11], (1_000, 625)), 245);
        assert_eq!(memory(0xC0, &[0x11], (8_000, 5_000)), 200);
        // Progressive.
        assert_eq!(memory(0xC2, &[0x11, 0x11, 0x11], (8_000, 5_000)), 840);
        assert_eq!(memory(0xC2, &[0x22, 0x11, 0x11], (1_000, 625)), 245);

        let info = |marker| read_frame(&frame(marker, 80, 80, &[0x11]));
        assert!(!info(0xC3).can_scale, "lossless");
        assert_eq!(info(0xC4), JpegInfo::default(), "a table");
        for end in 0..19 {
            let cut = &frame(0xC0, 80, 80, &[0x22, 0x11, 0x11])[..end];
            read_frame(cut).memory((0, 0), (0, 0));
        }
    }

    #[test]
    fn scans_outside_the_image_do_not_count() {
        // A thumbnail in an APP1 segment, and a video after the end marker.
        let mut jpeg = PROGRESSIVE[..2].to_vec();
        jpeg.extend_from_slice(&[0xFF, 0xE1, 0x00, 0x52]);
        jpeg.extend_from_slice(&[0xFF, 0xDA].repeat(40));
        jpeg.extend_from_slice(&PROGRESSIVE[2..]);
        jpeg.extend_from_slice(&[0xFF, 0xDA].repeat(40));
        assert_eq!(
            JpegInfo::read(&jpeg).scans,
            JpegInfo::read(PROGRESSIVE).scans
        );
    }

    #[test]
    fn a_cut_or_broken_jpeg_ends_the_count() {
        for end in 0..PROGRESSIVE.len() {
            assert!(JpegInfo::read(&PROGRESSIVE[..end]).scans <= JpegInfo::read(PROGRESSIVE).scans);
        }
        assert_eq!(JpegInfo::read(&[0xFF; 64]).scans, 0);
    }
}
