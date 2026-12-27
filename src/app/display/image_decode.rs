//! Decoding an attachment image into its text preview, off the UI thread.
//!
//! The image is untrusted and decoding it can be slow, so its size is read
//! from the header first and a JPEG's scans are counted, and the work runs on
//! one background thread that the event loop polls ([`PreviewDecoder`]). The
//! thread can't be stopped, so the checks are what bounds its work; the time
//! limit only bounds how long the user waits for an answer.

use std::io::Cursor;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use image::error::{LimitError, LimitErrorKind};
use image::io::Reader;
use image::{DynamicImage, ImageError, ImageFormat, ImageResult};

use super::webp_size::largest_frame;

pub(super) const MAX_PREVIEW_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const MAX_PREVIEW_IMAGE_PIXELS: u64 = 40_000_000;

/// The most scans a JPEG may have. Each can revisit every pixel, so a small
/// file with thousands takes minutes; normal progressive files have about 10.
const MAX_JPEG_SCANS: u64 = 32;

/// The most pixels all scans of a JPEG may visit together: 10 scans of the
/// largest image allowed, about four seconds of work.
const MAX_JPEG_SCAN_PIXELS: u64 = 10 * MAX_PREVIEW_IMAGE_PIXELS;

/// The most memory a decoder may ask for: the largest image allowed at 16 bits
/// a channel (305 MiB). The size check sees a GIF's declared screen, not its
/// first frame, which can be far larger; this is what stops that one.
const MAX_DECODE_ALLOC: u64 = 320 * 1024 * 1024;

/// How long a preview may take before it is given up. The largest honest
/// JPEG takes over four seconds on a busy machine.
const DECODE_LIMIT: Duration = Duration::from_secs(10);

/// The decoding thread's name. A panic there costs one preview, nothing else.
pub(crate) const DECODE_THREAD: &str = "image-preview";

pub(super) const TOO_LARGE: &str = "Image is too large to preview";
pub(super) const NOT_LOADED: &str = "❌ Could not load image";
const LOADING: &str = "Loading preview…";

fn limit_error(kind: LimitErrorKind) -> ImageError {
    ImageError::Limits(LimitError::from_kind(kind))
}

/// Decode `data`, refusing what would take too long or too much memory
/// before any pixel is decoded.
fn decode_preview_image(data: &[u8]) -> ImageResult<DynamicImage> {
    if data.len() > MAX_PREVIEW_IMAGE_BYTES {
        return Err(limit_error(LimitErrorKind::InsufficientMemory));
    }
    let reader = || Reader::new(Cursor::new(data)).with_guessed_format();
    let header = reader()?;
    let scans = if header.format() == Some(ImageFormat::Jpeg) {
        jpeg_scan_count(data)
    } else {
        1
    };
    // Asking the crate for a WebP's size would decode it.
    let pixels = if header.format() == Some(ImageFormat::WebP) {
        largest_frame(data)
    } else {
        let (width, height) = header.into_dimensions()?;
        u64::from(width) * u64::from(height)
    };
    if pixels > MAX_PREVIEW_IMAGE_PIXELS {
        return Err(limit_error(LimitErrorKind::DimensionError));
    }
    if scans > MAX_JPEG_SCANS || scans * pixels > MAX_JPEG_SCAN_PIXELS {
        return Err(limit_error(LimitErrorKind::Unsupported {
            limits: image::io::Limits::default(),
            supported: image::io::LimitSupport::default(),
        }));
    }
    let mut limits = image::io::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    let mut reader = reader()?;
    reader.limits(limits);
    reader.decode()
}

/// How many scans (SOS segments) a JPEG has up to its end marker. Walks the
/// segments as the decoder does, so an embedded thumbnail or data after the
/// image doesn't count.
fn jpeg_scan_count(data: &[u8]) -> u64 {
    const SOS: u8 = 0xDA;
    const EOI: u8 = 0xD9;
    let mut scans = 0;
    let mut pos = 2; // past the start marker
    while let Some(marker) = next_jpeg_marker(data, &mut pos) {
        match marker {
            EOI => break,
            // Restart markers and other bare ones carry no length.
            0x01 | 0xD0..=0xD8 => continue,
            SOS => scans += 1,
            _ => {}
        }
        let Some(&[high, low]) = data.get(pos..pos + 2) else {
            break;
        };
        pos += usize::from(u16::from_be_bytes([high, low])).max(2);
    }
    scans
}

/// The next marker at or after `pos`, leaving `pos` behind it. Skips image
/// data, where a real `FF` byte is followed by `00`, and fill bytes.
fn next_jpeg_marker(data: &[u8], pos: &mut usize) -> Option<u8> {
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

/// The preview's text for `data`: the image's size and a small rendering, or
/// why there is none.
fn preview_lines(data: &[u8]) -> Vec<String> {
    match decode_preview_image(data) {
        Ok(img) => {
            let mut lines = vec![
                "🖼️ Image preview available".to_string(),
                format!("📐 Dimensions: {}×{}", img.width(), img.height()),
            ];
            lines.extend(ascii_preview(img));
            lines
        }
        Err(e @ ImageError::Limits(_)) => {
            log::warn!("Image not previewed: {e}");
            vec![TOO_LARGE.to_string()]
        }
        Err(e) => {
            log::warn!("Failed to load image from memory: {e}");
            vec![NOT_LOADED.to_string()]
        }
    }
}

fn ascii_preview(img: DynamicImage) -> Vec<String> {
    // To 8 bits first: `thumbnail` adds up the pixels of each cell in a `u32`,
    // which 16-bit ones overflow. `resize` takes over a second on a large photo.
    let grey = DynamicImage::ImageLuma8(img.into_luma8());
    let small = grey.thumbnail(20, 10).into_luma8();
    let chars = [' ', '░', '▒', '▓', '█'];
    let mut lines = vec![String::new(), "📷 Preview:".to_string()];
    for row in small.rows() {
        lines.push(
            row.map(|pixel| {
                let level = f32::from(pixel[0]) / 255.0;
                chars[(level * (chars.len() - 1) as f32) as usize]
            })
            .collect(),
        );
    }
    lines
}

/// One decode on its thread.
struct Job {
    /// The attachment's id.
    id: String,
    lines: mpsc::Receiver<Vec<String>>,
    started: Instant,
    /// Whether the user is still waiting for it.
    wanted: bool,
}

type Work = Box<dyn FnOnce() -> Vec<String> + Send>;

/// Runs one decode at a time. An image asked for meanwhile waits for the
/// running one, and only the latest does, so moving over many slow images
/// never piles up threads.
#[derive(Default)]
pub(crate) struct PreviewDecoder {
    running: Option<Job>,
    queued: Option<(String, Work)>,
}

impl PreviewDecoder {
    /// Start decoding `data`; [`Self::poll`] delivers the lines. Returns what
    /// to show until then.
    pub(super) fn start(&mut self, id: &str, data: Vec<u8>) -> Vec<String> {
        self.start_work(id, Box::new(move || preview_lines(&data)));
        vec![LOADING.to_string()]
    }

    fn start_work(&mut self, id: &str, work: Work) {
        self.queued = None;
        match &mut self.running {
            None => self.run(id.to_string(), work),
            Some(job) if job.id == id => job.wanted = true,
            Some(job) => {
                job.wanted = false;
                self.queued = Some((id.to_string(), work));
            }
        }
    }

    fn run(&mut self, id: String, work: Work) {
        let (tx, lines) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name(DECODE_THREAD.to_string())
            .spawn(move || {
                // Nobody listening any more is fine.
                let _ = tx.send(work());
            });
        if let Err(e) = spawned {
            // The dropped sender makes the next poll report the failure.
            log::warn!("Failed to start the image preview thread: {e}");
        }
        self.running = Some(Job {
            id,
            lines,
            started: Instant::now(),
            wanted: true,
        });
    }

    /// The user moved on: drop what is waiting and ignore what is running.
    pub(super) fn cancel(&mut self) {
        self.queued = None;
        if let Some(job) = &mut self.running {
            job.wanted = false;
        }
    }

    /// Never blocks. The lines to show, once there are any: the finished
    /// preview, or a message when it failed or ran past [`DECODE_LIMIT`].
    pub(super) fn poll(&mut self, now: Instant) -> Option<Vec<String>> {
        let job = self.running.as_mut()?;
        let lines = match job.lines.try_recv() {
            Ok(lines) => lines,
            Err(mpsc::TryRecvError::Empty) => {
                if job.wanted && now.saturating_duration_since(job.started) >= DECODE_LIMIT {
                    log::warn!("Image preview given up after {DECODE_LIMIT:?}");
                    job.wanted = false;
                    return Some(vec![NOT_LOADED.to_string()]);
                }
                return None;
            }
            // The thread panicked or never started.
            Err(mpsc::TryRecvError::Disconnected) => vec![NOT_LOADED.to_string()],
        };
        let wanted = job.wanted;
        self.running = None;
        if let Some((id, work)) = self.queued.take() {
            self.run(id, work);
        }
        wanted.then_some(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::super::webp_size::tests::{lossless, webp};
    use super::*;

    const PROGRESSIVE: &[u8] = include_bytes!("../../../tests/fixtures/preview/progressive.jpg");

    /// `PROGRESSIVE` with its last scan repeated `extra` times.
    fn with_extra_scans(extra: usize) -> Vec<u8> {
        let last_scan = PROGRESSIVE
            .windows(2)
            .rposition(|w| w == [0xFF, 0xDA])
            .unwrap();
        let (body, end) = PROGRESSIVE.split_at(PROGRESSIVE.len() - 2);
        assert_eq!(end, [0xFF, 0xD9]);
        let mut jpeg = body.to_vec();
        for _ in 0..extra {
            jpeg.extend_from_slice(&body[last_scan..]);
        }
        jpeg.extend_from_slice(end);
        jpeg
    }

    #[test]
    fn a_normal_progressive_jpeg_is_previewed() {
        assert!((2..=12).contains(&jpeg_scan_count(PROGRESSIVE)));
        let lines = preview_lines(PROGRESSIVE);
        assert!(lines[1].contains("48×32"), "{lines:?}");
        assert!(lines.len() > 10, "{lines:?}");
    }

    #[test]
    fn a_jpeg_with_hundreds_of_scans_is_refused() {
        let jpeg = with_extra_scans(200);
        assert_eq!(jpeg_scan_count(&jpeg), jpeg_scan_count(PROGRESSIVE) + 200);
        assert_eq!(preview_lines(&jpeg), [TOO_LARGE]);
    }

    /// The start of a `width` x `height` JPEG with `scans` empty scans: enough
    /// for the checks, which come before any pixel is decoded.
    fn jpeg_claiming(width: u16, height: u16, scans: usize) -> Vec<u8> {
        let ([h1, h0], [w1, w0]) = (height.to_be_bytes(), width.to_be_bytes());
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xC2, 0, 11, 8, h1, h0, w1, w0];
        jpeg.extend_from_slice(&[1, 1, 0x11, 0]);
        for _ in 0..scans {
            jpeg.extend_from_slice(&[0xFF, 0xDA, 0, 8, 1, 1, 0, 0, 0, 0]);
        }
        jpeg.extend_from_slice(&[0xFF, 0xD9]);
        jpeg
    }

    #[test]
    fn a_large_jpeg_may_have_fewer_scans_than_a_small_one() {
        let refused = |width, height, scans| {
            let jpeg = jpeg_claiming(width, height, scans);
            assert_eq!(jpeg_scan_count(&jpeg), scans as u64);
            matches!(decode_preview_image(&jpeg), Err(ImageError::Limits(_)))
        };
        assert!(!refused(8_000, 5_000, 10), "10 scans at 40 MP");
        assert!(refused(8_000, 5_000, 11));
        assert!(refused(8_000, 5_000, 32));
        assert!(!refused(4_000, 3_000, 32), "32 scans at 12 MP");
        assert!(refused(4_000, 3_000, 33));
    }

    #[test]
    fn scans_outside_the_image_do_not_count() {
        // A thumbnail in an APP1 segment, and a video after the end marker.
        let mut jpeg = PROGRESSIVE[..2].to_vec();
        jpeg.extend_from_slice(&[0xFF, 0xE1, 0x00, 0x52]);
        jpeg.extend_from_slice(&[0xFF, 0xDA].repeat(40));
        jpeg.extend_from_slice(&PROGRESSIVE[2..]);
        jpeg.extend_from_slice(&[0xFF, 0xDA].repeat(40));
        assert_eq!(jpeg_scan_count(&jpeg), jpeg_scan_count(PROGRESSIVE));
        assert!(preview_lines(&jpeg)[1].contains("48×32"));
    }

    #[test]
    fn a_cut_or_broken_jpeg_ends_the_count() {
        for end in 0..PROGRESSIVE.len() {
            assert!(jpeg_scan_count(&PROGRESSIVE[..end]) <= jpeg_scan_count(PROGRESSIVE));
        }
        assert_eq!(jpeg_scan_count(&[0xFF; 64]), 0);
    }

    /// A BMP header claiming 8000 x 8000 with no pixels behind it.
    #[test]
    fn the_size_is_checked_before_any_pixel_is_decoded() {
        let mut bmp = b"BM".to_vec();
        bmp.extend_from_slice(&[0; 8]);
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&8_000i32.to_le_bytes());
        bmp.extend_from_slice(&8_000i32.to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&24u16.to_le_bytes());
        bmp.extend_from_slice(&[0; 24]);
        assert!(matches!(
            decode_preview_image(&bmp),
            Err(ImageError::Limits(_))
        ));
        assert_eq!(preview_lines(&bmp), [TOO_LARGE]);
    }

    /// A GIF with a 1 x 1 screen and a first frame of `width` x `height` that
    /// holds no pixels.
    fn gif_with_frame(width: u16, height: u16) -> Vec<u8> {
        let mut gif = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff".to_vec();
        gif.extend_from_slice(&[0x2C, 0, 0, 0, 0]);
        gif.extend_from_slice(&width.to_le_bytes());
        gif.extend_from_slice(&height.to_le_bytes());
        gif.extend_from_slice(&[0, 2, 2, 0x4C, 0x01, 0, 0x3B]);
        gif
    }

    #[test]
    fn a_gif_frame_far_larger_than_its_screen_is_refused() {
        assert!(decode_preview_image(&gif_with_frame(1, 1)).is_ok());
        for (width, height) in [(11_000, 11_000), (u16::MAX, u16::MAX)] {
            let refused = decode_preview_image(&gif_with_frame(width, height));
            assert!(matches!(refused, Err(ImageError::Limits(_))));
        }
    }

    /// Slow without optimisation and needs over 600 MB, so by hand:
    /// `cargo test --release largest_16_bit -- --ignored`.
    #[test]
    #[ignore = "slow and needs a lot of memory"]
    fn the_largest_16_bit_image_fits_the_memory_limit() {
        let image = image::ImageBuffer::from_pixel(8_000, 5_000, image::Rgba([u16::MAX; 4]));
        let mut png = Cursor::new(Vec::new());
        DynamicImage::ImageRgba16(image)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        assert!(decode_preview_image(png.get_ref()).is_ok());
    }

    #[test]
    fn a_webp_is_previewed_unless_it_declares_too_many_pixels() {
        let image = |width, height| webp(&[lossless(width, height)]);
        let lines = preview_lines(&image(48, 32));
        assert!(lines[1].contains("48×32"), "{lines:?}");

        let started = Instant::now();
        assert_eq!(preview_lines(&image(16_383, 16_384)), [TOO_LARGE]);
        assert!(started.elapsed() < Duration::from_millis(500), "decoded");
    }

    #[test]
    fn a_large_white_16_bit_image_is_drawn_white() {
        let white = image::ImageBuffer::from_pixel(5_000, 4_000, image::Luma([u16::MAX]));
        let lines = ascii_preview(DynamicImage::ImageLuma16(white));
        assert_eq!(lines.len(), 12);
        for row in &lines[2..] {
            assert!(row.chars().all(|c| c == '█'), "{lines:?}");
        }
    }

    #[test]
    fn decode_preview_image_reports_valid_or_invalid_bytes() {
        let mut png = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(1, 1)
            .write_to(&mut png, ImageFormat::Png)
            .expect("test png encodes");
        let decoded = decode_preview_image(png.get_ref()).expect("valid png decodes");
        assert_eq!((decoded.width(), decoded.height()), (1, 1));
        assert!(decode_preview_image(b"not an image").is_err());
        assert_eq!(preview_lines(b"not an image"), [NOT_LOADED]);
    }

    #[test]
    fn decode_preview_image_rejects_oversized_input() {
        let oversized = vec![0_u8; MAX_PREVIEW_IMAGE_BYTES + 1];
        assert!(decode_preview_image(&oversized).is_err());
    }

    /// Poll until the running job finishes, for at most five seconds.
    fn finish(decoder: &mut PreviewDecoder) -> Option<Vec<String>> {
        let started = Instant::now();
        for _ in 0..500 {
            if let Some(lines) = decoder.poll(started) {
                return Some(lines);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    /// Work that returns `text` once the sender says so (or is dropped).
    fn held(text: &str) -> (mpsc::Sender<()>, Work) {
        let (release, wait) = mpsc::channel();
        let lines = vec![text.to_string()];
        let work = move || {
            let _ = wait.recv();
            lines
        };
        (release, Box::new(work))
    }

    #[test]
    fn a_slow_decode_never_blocks_and_is_given_up() {
        let mut decoder = PreviewDecoder::default();
        let (release, work) = held("late");
        decoder.start_work("a", work);
        let busy = Instant::now() + Duration::from_secs(9);
        assert_eq!(decoder.poll(busy), None, "a large photo needs a while");
        let later = Instant::now() + DECODE_LIMIT;
        assert_eq!(decoder.poll(later), Some(vec![NOT_LOADED.to_string()]));
        assert_eq!(decoder.poll(later), None, "said once");

        // Its thread is still busy, so the next image waits for it, and the
        // late result is dropped.
        decoder.start_work("b", Box::new(|| vec!["b".to_string()]));
        assert_eq!(decoder.poll(Instant::now()), None);
        drop(release);
        assert_eq!(finish(&mut decoder), Some(vec!["b".to_string()]));
    }

    #[test]
    fn only_the_latest_image_is_decoded_next() {
        let mut decoder = PreviewDecoder::default();
        let (release, work) = held("a");
        decoder.start_work("a", work);
        decoder.start_work("b", Box::new(|| panic!("b was moved past")));
        decoder.start_work("c", Box::new(|| vec!["c".to_string()]));
        drop(release);
        assert_eq!(finish(&mut decoder), Some(vec!["c".to_string()]));
    }

    #[test]
    fn a_cancelled_decode_shows_nothing_until_asked_for_again() {
        let mut decoder = PreviewDecoder::default();
        let (release, work) = held("a");
        decoder.start_work("a", work);
        decoder.cancel();
        assert_eq!(decoder.poll(Instant::now() + DECODE_LIMIT), None);
        let (_unused, again) = held("again");
        decoder.start_work("a", again);
        drop(release);
        assert_eq!(finish(&mut decoder), Some(vec!["a".to_string()]));
    }

    #[test]
    fn a_decode_that_fails_to_finish_says_so() {
        let mut decoder = PreviewDecoder::default();
        // The sender is dropped without an answer, as after a panic.
        let (tx, lines) = mpsc::channel();
        drop(tx);
        decoder.running = Some(Job {
            id: "a".to_string(),
            lines,
            started: Instant::now(),
            wanted: true,
        });
        assert_eq!(finish(&mut decoder), Some(vec![NOT_LOADED.to_string()]));
    }
}
