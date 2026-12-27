//! The sizes a WebP file declares, read without decoding it. The image crate
//! can't tell them: it decodes the whole file to answer.

/// Pixels of the largest canvas or frame in `data`; 0 when none can be read.
/// Every one counts, because the canvas can claim less than the frames hold.
pub(super) fn largest_frame(data: &[u8]) -> u64 {
    let sizes = chunks(after(data, 12)).map(|(name, body)| match name {
        b"ANMF" => {
            let frame = image_sizes(after(body, 16));
            frame.max(pixels(u24_plus_1(body, 6), u24_plus_1(body, 9)))
        }
        _ => chunk_size(name, body),
    });
    sizes.max().unwrap_or(0)
}

fn image_sizes(data: &[u8]) -> u64 {
    let sizes = chunks(data).map(|(name, body)| chunk_size(name, body));
    sizes.max().unwrap_or(0)
}

/// The pixels a canvas (`VP8X`) or image (`VP8 `, `VP8L`) chunk declares.
fn chunk_size(name: &[u8; 4], body: &[u8]) -> u64 {
    match name {
        b"VP8X" => pixels(u24_plus_1(body, 4), u24_plus_1(body, 7)),
        // Lossy: 14 bits each, after a frame tag and a start code.
        b"VP8 " => pixels(
            u16_at(body, 6).map(|w| w & 0x3FFF),
            u16_at(body, 8).map(|h| h & 0x3FFF),
        ),
        // Lossless: 14 bits each, less one, after a signature byte.
        b"VP8L" => match body.get(1..5) {
            Some(&[a, b, c, d]) => {
                let bits = u64::from(u32::from_le_bytes([a, b, c, d]));
                ((bits & 0x3FFF) + 1) * (((bits >> 14) & 0x3FFF) + 1)
            }
            _ => 0,
        },
        _ => 0,
    }
}

/// The RIFF chunks in `data`, a cut last one included: the decoder accepts it.
fn chunks(mut data: &[u8]) -> impl Iterator<Item = (&[u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let (name, rest) = data.split_first_chunk::<4>()?;
        let (len, rest) = rest.split_first_chunk::<4>()?;
        let len = usize::try_from(u32::from_le_bytes(*len)).unwrap_or(usize::MAX);
        // An odd length is followed by a padding byte.
        data = after(rest, len.saturating_add(len % 2));
        Some((name, &rest[..len.min(rest.len())]))
    })
}

fn after(data: &[u8], start: usize) -> &[u8] {
    data.get(start..).unwrap_or_default()
}

fn pixels(width: Option<u64>, height: Option<u64>) -> u64 {
    width.unwrap_or(0) * height.unwrap_or(0)
}

fn u16_at(body: &[u8], at: usize) -> Option<u64> {
    match body.get(at..at + 2)? {
        &[low, high] => Some(u64::from(u16::from_le_bytes([low, high]))),
        _ => None,
    }
}

/// A 24-bit size, stored less one.
fn u24_plus_1(body: &[u8], at: usize) -> Option<u64> {
    match body.get(at..at + 3)? {
        &[a, b, c] => Some(u64::from(u32::from_le_bytes([a, b, c, 0])) + 1),
        _ => None,
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in super::super) fn webp(chunks: &[Vec<u8>]) -> Vec<u8> {
        let body = chunks.concat();
        let mut file = b"RIFF".to_vec();
        file.extend_from_slice(&u32::try_from(body.len() + 4).unwrap().to_le_bytes());
        file.extend_from_slice(b"WEBP");
        file.extend_from_slice(&body);
        file
    }

    fn chunk(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut chunk = name.to_vec();
        chunk.extend_from_slice(&u32::try_from(body.len()).unwrap().to_le_bytes());
        chunk.extend_from_slice(body);
        chunk.resize(chunk.len() + body.len() % 2, 0);
        chunk
    }

    fn u24(size: u32) -> [u8; 3] {
        let [a, b, c, _] = (size - 1).to_le_bytes();
        [a, b, c]
    }

    fn canvas(width: u32, height: u32) -> Vec<u8> {
        chunk(b"VP8X", &[&[0; 4][..], &u24(width), &u24(height)].concat())
    }

    /// A lossless image of one colour: it decodes at any size.
    pub(in super::super) fn lossless(width: u32, height: u32) -> Vec<u8> {
        let size = (width - 1) | ((height - 1) << 14);
        let pixels = [
            0x07, 0x50, 0x8a, 0x2a, 0xd4, 0xa3, 0xff, 0x81, 0x88, 0xe8, 0x7f, 0x00,
        ];
        chunk(
            b"VP8L",
            &[&[0x2f][..], &size.to_le_bytes(), &pixels].concat(),
        )
    }

    fn lossy(width: u16, height: u16) -> Vec<u8> {
        let start = [0, 0, 0, 0x9d, 0x01, 0x2a];
        chunk(
            b"VP8 ",
            &[&start[..], &width.to_le_bytes(), &height.to_le_bytes()].concat(),
        )
    }

    fn animated(width: u32, height: u32, image: &[u8]) -> Vec<u8> {
        let head = [&[0; 6][..], &u24(width), &u24(height), &[0; 4]].concat();
        chunk(b"ANMF", &[&head[..], image].concat())
    }

    #[test]
    fn every_canvas_and_frame_counts() {
        let small = || canvas(1, 1);
        for (chunks, expected) in [
            (vec![lossless(300, 200)], 60_000),
            // The top two bits are a scaling hint, not size.
            (vec![lossy(300 | 0x4000, 200 | 0x8000)], 60_000),
            (vec![canvas(300, 200), lossless(1, 1)], 60_000),
            (vec![small(), lossless(300, 200)], 60_000),
            (
                vec![small(), chunk(b"EXIF", &[1; 7]), lossy(300, 200)],
                60_000,
            ),
            (vec![small(), animated(300, 200, &[])], 60_000),
            (vec![small(), animated(1, 1, &lossless(300, 200))], 60_000),
            (
                vec![
                    small(),
                    animated(1, 1, &lossless(1, 1)),
                    animated(1, 1, &[chunk(b"ALPH", &[0]), lossy(300, 200)].concat()),
                ],
                60_000,
            ),
            (vec![], 0),
        ] {
            assert_eq!(largest_frame(&webp(&chunks)), expected, "{chunks:?}");
        }
    }

    #[test]
    fn a_cut_or_broken_file_never_panics() {
        let frame = animated(9, 9, &lossless(300, 200));
        let whole = webp(&[canvas(5, 5), frame, lossy(7, 7)]);
        for end in 0..whole.len() {
            assert!(largest_frame(&whole[..end]) <= 60_000);
        }
        assert_eq!(largest_frame(&[0xFF; 64]), 0);
    }
}
