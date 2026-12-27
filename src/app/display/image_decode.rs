//! Decoding an attachment image and scaling it to the pane, off the UI thread.
//!
//! The image is untrusted and decoding it can be slow, so its size is read
//! from the header first, a JPEG is judged by [`JpegInfo`], and the work runs on
//! one background thread that the event loop polls ([`PreviewDecoder`]). The
//! thread can't be stopped, so the checks are what bounds its work; the time
//! limit only bounds how long the user waits for an answer.

use std::io::Cursor;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use image::codecs::jpeg::JpegDecoder;
use image::error::{LimitError, LimitErrorKind};
use image::io::Reader;
use image::{
    DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageResult, RgbaImage, imageops,
};
use ratatui::layout::Rect;

use super::jpeg_info::{JpegInfo, Orientation};
use super::webp_size::largest_frame;
use crate::graphics::Protocol;
use crate::graphics::encode::Picture;

pub(super) const MAX_PREVIEW_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const MAX_PREVIEW_IMAGE_PIXELS: u64 = 40_000_000;

/// More for a JPEG, which is what a 48 megapixel phone saves: it is scaled
/// while it is decoded.
const MAX_JPEG_PIXELS: u64 = 50_000_000;

/// The most scans a JPEG may have. Each can revisit every pixel, so a small
/// file with thousands takes minutes; normal progressive files have about 10.
const MAX_JPEG_SCANS: u64 = 32;

/// The most pixels all scans of a JPEG may visit together: 10 scans of 40
/// megapixels, about four seconds of work.
const MAX_JPEG_SCAN_PIXELS: u64 = 400_000_000;

/// The most memory a decoder may use: the largest image allowed at 16 bits a
/// channel (305 MiB). The size check sees a GIF's declared screen, not its
/// first frame, which can be far larger; this is what stops that one.
const MAX_DECODE_ALLOC: u64 = 320 * 1024 * 1024;

/// How long a preview may take before it is given up. The largest honest
/// JPEG takes over four seconds on a busy machine.
const DECODE_LIMIT: Duration = Duration::from_secs(10);

/// The decoding thread's name. A panic there costs one preview, nothing else.
pub(crate) const DECODE_THREAD: &str = "image-preview";

pub(super) const TOO_LARGE: &str = "Image is too large to preview";
pub(super) const NOT_LOADED: &str = "Couldn't load the preview";

/// The room for an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Fit {
    columns: u16,
    rows: u16,
    /// A cell's size in pixels.
    cell: (u16, u16),
    /// The most pixels to send.
    max_pixels: u32,
}

impl Fit {
    pub(super) fn new(space: Rect, cell: (u16, u16), protocol: Protocol) -> Self {
        Self {
            columns: space.width,
            rows: space.height,
            cell: (cell.0.max(1), cell.1.max(1)),
            // Keeps a photo to about a megabyte, and within the longest
            // sequence iTerm2 takes.
            max_pixels: match protocol {
                Protocol::Kitty => 800_000,
                Protocol::Iterm2 => 190_000,
            },
        }
    }

    pub(super) const fn is_for(&self, space: Rect) -> bool {
        self.columns == space.width && self.rows == space.height
    }
}

/// An image scaled to a [`Fit`], ready to send.
pub(crate) struct Fitted {
    pub picture: Picture,
    /// The columns and rows it fills. Its shape is exactly theirs.
    pub cells: (u16, u16),
}

fn limit_error(kind: LimitErrorKind) -> ImageError {
    ImageError::Limits(LimitError::from_kind(kind))
}

/// Where an image goes in a [`Fit`], from its size as it is shown.
#[derive(Clone, Copy, Debug)]
struct Layout {
    /// The columns and rows it fills.
    cells: (u16, u16),
    /// The pixels to send for them.
    canvas: (u32, u32),
    /// The part of those the image covers.
    part: (u32, u32),
}

impl Layout {
    /// Scale `width` x `height` down to `fit`, never up, and pad it to whole
    /// cells: a terminal stretches an image over the cells it is given.
    fn new((width, height): (u32, u32), fit: Fit) -> Self {
        let (width, height) = (f64::from(width), f64::from(height));
        let (cell_w, cell_h) = (f64::from(fit.cell.0), f64::from(fit.cell.1));
        let scale = (f64::from(fit.columns) * cell_w / width)
            .min(f64::from(fit.rows) * cell_h / height)
            .min(1.0);
        let cells =
            |pixels: f64, cell: f64, most: u16| ((pixels / cell).ceil() as u16).clamp(1, most);
        let columns = cells(width * scale, cell_w, fit.columns);
        let rows = cells(height * scale, cell_h, fit.rows);

        let (full_w, full_h) = (f64::from(columns) * cell_w, f64::from(rows) * cell_h);
        // Fewer pixels over the same cells when there would be too many.
        let thin = (f64::from(fit.max_pixels) / (full_w * full_h))
            .sqrt()
            .min(1.0);
        let pixels = |size: f64| ((size * thin) as u32).max(1);
        let canvas = (pixels(full_w), pixels(full_h));
        let part = |size: f64, most: u32| ((size * scale * thin).round() as u32).clamp(1, most);
        Self {
            cells: (columns, rows),
            canvas,
            part: (part(width, canvas.0), part(height, canvas.1)),
        }
    }
}

/// A decoded image: as it is stored, and how to show it.
struct Decoded {
    image: DynamicImage,
    orientation: Orientation,
    layout: Layout,
}

fn too_much_work() -> ImageError {
    limit_error(LimitErrorKind::Unsupported {
        limits: image::io::Limits::default(),
        supported: image::io::LimitSupport::default(),
    })
}

/// Decode `data`, refusing what would take too long or too much memory
/// before any pixel is decoded.
fn decode_preview_image(data: &[u8], fit: Fit) -> ImageResult<Decoded> {
    if data.len() > MAX_PREVIEW_IMAGE_BYTES {
        return Err(limit_error(LimitErrorKind::InsufficientMemory));
    }
    let reader = || Reader::new(Cursor::new(data)).with_guessed_format();
    let header = reader()?;
    let format = header.format();
    if format == Some(ImageFormat::Jpeg) {
        return decode_jpeg(data, fit);
    }
    // Asking the crate for a WebP's size would decode it.
    let pixels = if format == Some(ImageFormat::WebP) {
        largest_frame(data)
    } else {
        let (width, height) = header.into_dimensions()?;
        u64::from(width) * u64::from(height)
    };
    if pixels > MAX_PREVIEW_IMAGE_PIXELS {
        return Err(limit_error(LimitErrorKind::DimensionError));
    }
    let mut limits = image::io::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    let mut reader = reader()?;
    reader.limits(limits);
    let image = reader.decode()?;
    Ok(Decoded {
        layout: Layout::new((image.width(), image.height()), fit),
        orientation: Orientation::default(),
        image,
    })
}

/// The JPEG decoder ignores memory limits, so what it will need is worked out
/// here. It can scale while it decodes, which keeps that low for a photo.
fn decode_jpeg(data: &[u8], fit: Fit) -> ImageResult<Decoded> {
    let info = JpegInfo::read(data);
    let mut decoder = JpegDecoder::new(Cursor::new(data))?;
    let stored = decoder.dimensions();
    let pixels = u64::from(stored.0) * u64::from(stored.1);
    if pixels > MAX_JPEG_PIXELS {
        return Err(limit_error(LimitErrorKind::DimensionError));
    }
    if info.scans > MAX_JPEG_SCANS || info.scans * pixels > MAX_JPEG_SCAN_PIXELS {
        return Err(too_much_work());
    }
    let layout = Layout::new(info.orientation.shown(stored), fit);
    if info.can_scale {
        let (width, height) = info.orientation.shown(layout.part);
        let size = |pixels: u32| u16::try_from(pixels).unwrap_or(u16::MAX);
        // To the least size that is no smaller than this.
        decoder.scale(size(width), size(height))?;
    }
    if info.memory(stored, decoder.dimensions()) > MAX_DECODE_ALLOC {
        return Err(limit_error(LimitErrorKind::InsufficientMemory));
    }
    Ok(Decoded {
        image: DynamicImage::from_decoder(decoder)?,
        orientation: info.orientation,
        layout,
    })
}

/// `data` decoded and scaled to `fit`, or why there is no preview.
fn preview(data: &[u8], fit: Fit) -> Result<Fitted, &'static str> {
    match decode_preview_image(data, fit) {
        Ok(decoded) => fitted(&decoded).map_err(|e| {
            log::warn!("Failed to encode an image preview: {e:#}");
            NOT_LOADED
        }),
        Err(e @ ImageError::Limits(_)) => {
            log::warn!("Image not previewed: {e}");
            Err(TOO_LARGE)
        }
        Err(e) => {
            log::warn!("Failed to load image from memory: {e}");
            Err(NOT_LOADED)
        }
    }
}

/// Scale the image to its place, turn it upright, and pad it with transparent
/// pixels.
fn fitted(decoded: &Decoded) -> anyhow::Result<Fitted> {
    let Decoded {
        image,
        orientation,
        layout,
    } = decoded;
    // Turned when it is small already.
    let (width, height) = orientation.shown(layout.part);
    // `thumbnail` reads 8-bit pixels through `image`: no full-size copy, and
    // no overflow from 16-bit ones. `resize` takes over a second on a photo.
    let small = if (width, height) == (image.width(), image.height()) {
        image.to_rgba8()
    } else {
        imageops::thumbnail(image, width, height)
    };
    let mut canvas = RgbaImage::new(layout.canvas.0, layout.canvas.1);
    imageops::replace(&mut canvas, &orientation.apply(small), 0, 0);
    Ok(Fitted {
        picture: Picture::encode(&canvas)?,
        cells: layout.cells,
    })
}

/// One decode on its thread.
struct Job<T> {
    /// Which image, at which size.
    key: String,
    result: mpsc::Receiver<Preview<T>>,
    started: Instant,
    /// Whether the user is still waiting for it.
    wanted: bool,
}

/// An image, or why there is none.
type Preview<T> = Result<T, &'static str>;

type Work<T> = Box<dyn FnOnce() -> Preview<T> + Send>;

/// Runs one decode at a time. An image asked for meanwhile waits for the
/// running one, and only the latest does, so moving over many slow images
/// never piles up threads.
pub(crate) struct PreviewDecoder<T = Fitted> {
    running: Option<Job<T>>,
    queued: Option<(String, Work<T>)>,
}

impl<T> Default for PreviewDecoder<T> {
    fn default() -> Self {
        Self {
            running: None,
            queued: None,
        }
    }
}

impl PreviewDecoder {
    /// Start decoding `data` for `fit`; [`Self::poll`] delivers the image.
    /// `key` names the two together.
    pub(super) fn start(&mut self, key: &str, data: Vec<u8>, fit: Fit) {
        self.start_work(key, Box::new(move || preview(&data, fit)));
    }
}

impl<T: Send + 'static> PreviewDecoder<T> {
    fn start_work(&mut self, key: &str, work: Work<T>) {
        self.queued = None;
        match &mut self.running {
            None => self.run(key.to_string(), work),
            Some(job) if job.key == key => job.wanted = true,
            Some(job) => {
                job.wanted = false;
                self.queued = Some((key.to_string(), work));
            }
        }
    }

    fn run(&mut self, key: String, work: Work<T>) {
        let (tx, result) = mpsc::channel();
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
            key,
            result,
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

    /// Never blocks. The finished preview, once there is one; an error when it
    /// failed or ran past [`DECODE_LIMIT`].
    pub(super) fn poll(&mut self, now: Instant) -> Option<Preview<T>> {
        let job = self.running.as_mut()?;
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                if job.wanted && now.saturating_duration_since(job.started) >= DECODE_LIMIT {
                    log::warn!("Image preview given up after {DECODE_LIMIT:?}");
                    job.wanted = false;
                    return Some(Err(NOT_LOADED));
                }
                return None;
            }
            // The thread panicked or never started.
            Err(mpsc::TryRecvError::Disconnected) => Err(NOT_LOADED),
        };
        let wanted = job.wanted;
        self.running = None;
        if let Some((key, work)) = self.queued.take() {
            self.run(key, work);
        }
        wanted.then_some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::super::jpeg_info::tests::{exif, frame, with_exif};
    use super::super::webp_size::tests::{lossless, webp};
    use super::*;

    const PROGRESSIVE: &[u8] = include_bytes!("../../../tests/fixtures/preview/progressive.jpg");

    const FIT: Fit = Fit {
        columns: 20,
        rows: 10,
        cell: (10, 20),
        max_pixels: 800_000,
    };

    /// The cells the preview of `data` fills, or why there is none.
    fn previewed(data: &[u8]) -> Result<(u16, u16), &'static str> {
        preview(data, FIT).map(|fitted| fitted.cells)
    }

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
        assert!((2..=12).contains(&JpegInfo::read(PROGRESSIVE).scans));
        // 48 x 32 pixels.
        assert_eq!(previewed(PROGRESSIVE), Ok((5, 2)));
    }

    #[test]
    fn a_jpeg_with_hundreds_of_scans_is_refused() {
        let jpeg = with_extra_scans(200);
        assert_eq!(
            JpegInfo::read(&jpeg).scans,
            JpegInfo::read(PROGRESSIVE).scans + 200
        );
        assert_eq!(previewed(&jpeg), Err(TOO_LARGE));
    }

    /// The start of a `width` x `height` JPEG with `scans` empty scans: enough
    /// for the checks, which come before any pixel is decoded.
    fn jpeg_claiming(width: u16, height: u16, scans: usize) -> Vec<u8> {
        let mut jpeg = vec![0xFF, 0xD8];
        jpeg.extend_from_slice(&frame(0xC2, width, height, &[0x11]));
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
            assert_eq!(JpegInfo::read(&jpeg).scans, scans as u64);
            matches!(decode_preview_image(&jpeg, FIT), Err(ImageError::Limits(_)))
        };
        assert!(!refused(8_000, 5_000, 10), "10 scans at 40 MP");
        assert!(refused(8_000, 5_000, 11));
        assert!(refused(8_000, 5_000, 32));
        assert!(!refused(4_000, 3_000, 32), "32 scans at 12 MP");
        assert!(refused(4_000, 3_000, 33));
    }

    /// Photos from phones pass whatever the pane, up to 48 megapixels, or 12 for
    /// a progressive one.
    #[test]
    fn a_jpeg_that_needs_too_much_memory_is_refused() {
        const FULL: &[u8] = &[0x11, 0x11, 0x11];
        const HALF: &[u8] = &[0x22, 0x11, 0x11];
        let whole_screen = Fit::new(Rect::new(0, 0, 400, 120), (20, 40), Protocol::Kitty);
        let refused = |marker, width, height, sampling: &[u8], fit| {
            let mut jpeg = vec![0xFF, 0xD8];
            jpeg.extend_from_slice(&frame(marker, width, height, sampling));
            matches!(decode_preview_image(&jpeg, fit), Err(ImageError::Limits(_)))
        };
        for fit in [FIT, whole_screen] {
            for sampling in [FULL, HALF] {
                assert!(!refused(0xC0, 4_032, 3_024, sampling, fit), "12 MP");
                assert!(!refused(0xC2, 4_032, 3_024, sampling, fit));
                assert!(!refused(0xC0, 8_064, 6_048, sampling, fit), "48 MP");
            }
            // Progressive ones take twice as much.
            assert!(refused(0xC2, 6_048, 8_064, FULL, fit));
            // Four full components: as much as the largest 16-bit image.
            let four = [0x11; 4];
            assert!(refused(0xC2, 7_000, 7_000, &four, fit));
            assert!(!refused(0xC2, 4_000, 3_000, &four, fit));
            // Lossless ones can't be scaled.
            assert!(refused(0xC3, 8_000, 5_000, FULL, fit));
        }
        assert!(!refused(0xC2, 6_048, 8_064, HALF, FIT));
    }

    #[test]
    fn a_jpeg_scaled_while_it_is_decoded_fills_the_same_cells() {
        let gradient = image::RgbImage::from_fn(1_000, 700, |x, y| {
            image::Rgb([(x / 4) as u8, (y / 3) as u8, 0])
        });
        let encoded = |format: image::ImageOutputFormat| {
            let mut bytes = Cursor::new(Vec::new());
            gradient.write_to(&mut bytes, format).unwrap();
            preview(bytes.get_ref(), FIT).unwrap()
        };
        let jpeg = encoded(image::ImageOutputFormat::Jpeg(90));
        let png = encoded(image::ImageOutputFormat::Png);
        assert_eq!(jpeg.cells, png.cells);
        let pixels = |fitted: &Fitted| {
            let sent = image::load_from_memory(fitted.picture.png()).unwrap();
            sent.to_rgba8()
        };
        let (jpeg, png) = (pixels(&jpeg), pixels(&png));
        assert_eq!(jpeg.dimensions(), png.dimensions());
        assert_eq!(opaque(&jpeg), opaque(&png));
        for (x, y) in [(5, 5), (100, 70), (190, 130)] {
            for (a, b) in jpeg.get_pixel(x, y).0.iter().zip(png.get_pixel(x, y).0) {
                assert!(a.abs_diff(b) <= 8, "at {x},{y}");
            }
        }
    }

    #[test]
    fn a_photo_taken_on_its_side_is_shown_upright() {
        // Red on the left and blue on the right, wider than high.
        let image = image::RgbImage::from_fn(640, 320, |x, _| {
            image::Rgb(if x < 320 { [255, 0, 0] } else { [0, 0, 255] })
        });
        let mut jpeg = Cursor::new(Vec::new());
        let format = image::ImageOutputFormat::Jpeg(90);
        image.write_to(&mut jpeg, format).unwrap();
        // A quarter turn clockwise puts the left side on top, the other way
        // round at the bottom.
        for (orientation, top) in [(6, 0), (8, 2)] {
            let tagged = with_exif(jpeg.get_ref(), &exif(true, orientation));
            let fitted = preview(&tagged, FIT).unwrap();
            assert_eq!(fitted.cells, (10, 10), "half as wide as high");
            let sent = image::load_from_memory(fitted.picture.png()).unwrap();
            let pixel = sent.to_rgba8().get_pixel(50, 20).0;
            assert!(pixel[top] > 200 && pixel[2 - top] < 50, "{pixel:?}");
        }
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
            decode_preview_image(&bmp, FIT),
            Err(ImageError::Limits(_))
        ));
        assert_eq!(previewed(&bmp), Err(TOO_LARGE));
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
        assert!(decode_preview_image(&gif_with_frame(1, 1), FIT).is_ok());
        for (width, height) in [(11_000, 11_000), (u16::MAX, u16::MAX)] {
            let refused = decode_preview_image(&gif_with_frame(width, height), FIT);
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
        assert!(decode_preview_image(png.get_ref(), FIT).is_ok());
    }

    #[test]
    fn a_webp_is_previewed_unless_it_declares_too_many_pixels() {
        let image = |width, height| webp(&[lossless(width, height)]);
        assert_eq!(previewed(&image(48, 32)), Ok((5, 2)));

        let started = Instant::now();
        assert_eq!(previewed(&image(16_383, 16_384)), Err(TOO_LARGE));
        assert!(started.elapsed() < Duration::from_millis(500), "decoded");
    }

    fn upright(image: DynamicImage, fit: Fit) -> Decoded {
        Decoded {
            layout: Layout::new((image.width(), image.height()), fit),
            orientation: Orientation::default(),
            image,
        }
    }

    /// `width` x `height` in `fit`: the cells, and the pixels sent.
    fn fit_to(width: u32, height: u32, fit: Fit) -> ((u16, u16), RgbaImage) {
        let white = RgbaImage::from_pixel(width, height, image::Rgba([255; 4]));
        let fitted = fitted(&upright(white.into(), fit)).unwrap();
        let sent = image::load_from_memory(fitted.picture.png()).unwrap();
        (fitted.cells, sent.to_rgba8())
    }

    /// The size of the opaque part, at the top left.
    fn opaque(image: &RgbaImage) -> (usize, usize) {
        let filled = |p: &image::Rgba<u8>| p[3] > 0;
        (
            image.rows().next().unwrap().filter(|p| filled(p)).count(),
            image
                .enumerate_pixels()
                .filter(|(x, _, p)| *x == 0 && filled(p))
                .count(),
        )
    }

    #[test]
    fn an_image_keeps_its_shape_and_fills_whole_cells() {
        for (width, height, cells, part) in [
            // Limited by the width, by the height, and neither: never enlarged.
            (1_600, 1_000, (20, 7), (200, 125)),
            (900, 1_500, (12, 10), (120, 200)),
            (6, 6, (1, 1), (6, 6)),
            (30, 60, (3, 3), (30, 60)),
            // Thinner than a pixel once scaled.
            (20_000, 10, (20, 1), (200, 1)),
        ] {
            let (found, sent) = fit_to(width, height, FIT);
            assert_eq!(found, cells, "{width}x{height}");
            let whole = (u32::from(cells.0) * 10, u32::from(cells.1) * 20);
            assert_eq!(sent.dimensions(), whole, "{width}x{height}");
            assert_eq!(opaque(&sent), part, "{width}x{height}");
        }
    }

    #[test]
    fn a_large_pane_gets_fewer_pixels_in_the_same_shape() {
        let fit = Fit {
            max_pixels: 10_000,
            ..FIT
        };
        let (cells, sent) = fit_to(400, 400, fit);
        assert_eq!(cells, (20, 10));
        assert_eq!(sent.dimensions(), (100, 100));
        assert_eq!(opaque(&sent), (100, 100));
    }

    #[test]
    fn a_large_white_16_bit_image_stays_white() {
        let white = image::ImageBuffer::from_pixel(5_000, 4_000, image::Luma([u16::MAX]));
        let fitted = fitted(&upright(DynamicImage::ImageLuma16(white), FIT)).unwrap();
        let sent = image::load_from_memory(fitted.picture.png()).unwrap();
        assert_eq!(sent.to_rgba8().get_pixel(50, 50).0, [255; 4]);
    }

    #[test]
    fn decode_preview_image_reports_valid_or_invalid_bytes() {
        let mut png = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(1, 1)
            .write_to(&mut png, ImageFormat::Png)
            .expect("test png encodes");
        let decoded = decode_preview_image(png.get_ref(), FIT).expect("valid png decodes");
        assert_eq!((decoded.image.width(), decoded.image.height()), (1, 1));
        assert!(decode_preview_image(b"not an image", FIT).is_err());
        assert_eq!(previewed(b"not an image"), Err(NOT_LOADED));
    }

    #[test]
    fn decode_preview_image_rejects_oversized_input() {
        let oversized = vec![0_u8; MAX_PREVIEW_IMAGE_BYTES + 1];
        assert!(decode_preview_image(&oversized, FIT).is_err());
    }

    /// Poll until the running job finishes, for at most five seconds.
    fn finish(decoder: &mut PreviewDecoder<&'static str>) -> Option<Preview<&'static str>> {
        let started = Instant::now();
        for _ in 0..500 {
            if let Some(result) = decoder.poll(started) {
                return Some(result);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    /// Work that returns `text` once the sender says so (or is dropped).
    fn held(text: &'static str) -> (mpsc::Sender<()>, Work<&'static str>) {
        let (release, wait) = mpsc::channel();
        let work = move || {
            let _ = wait.recv();
            Ok(text)
        };
        (release, Box::new(work))
    }

    #[test]
    fn a_slow_decode_never_blocks_and_is_given_up() {
        let mut decoder = PreviewDecoder::<&'static str>::default();
        let (release, work) = held("late");
        decoder.start_work("a", work);
        let busy = Instant::now() + Duration::from_secs(9);
        assert_eq!(decoder.poll(busy), None, "a large photo needs a while");
        let later = Instant::now() + DECODE_LIMIT;
        assert_eq!(decoder.poll(later), Some(Err(NOT_LOADED)));
        assert_eq!(decoder.poll(later), None, "said once");

        // Its thread is still busy, so the next image waits for it, and the
        // late result is dropped.
        decoder.start_work("b", Box::new(|| Ok("b")));
        assert_eq!(decoder.poll(Instant::now()), None);
        drop(release);
        assert_eq!(finish(&mut decoder), Some(Ok("b")));
    }

    #[test]
    fn only_the_latest_image_is_decoded_next() {
        let mut decoder = PreviewDecoder::<&'static str>::default();
        let (release, work) = held("a");
        decoder.start_work("a", work);
        decoder.start_work("b", Box::new(|| panic!("b was moved past")));
        decoder.start_work("c", Box::new(|| Ok("c")));
        drop(release);
        assert_eq!(finish(&mut decoder), Some(Ok("c")));
    }

    #[test]
    fn a_cancelled_decode_shows_nothing_until_asked_for_again() {
        let mut decoder = PreviewDecoder::<&'static str>::default();
        let (release, work) = held("a");
        decoder.start_work("a", work);
        decoder.cancel();
        assert_eq!(decoder.poll(Instant::now() + DECODE_LIMIT), None);
        let (_unused, again) = held("again");
        decoder.start_work("a", again);
        drop(release);
        assert_eq!(finish(&mut decoder), Some(Ok("a")));
    }

    #[test]
    fn a_decode_that_fails_to_finish_says_so() {
        let mut decoder = PreviewDecoder::<&'static str>::default();
        // The sender is dropped without an answer, as after a panic.
        let (tx, result) = mpsc::channel();
        drop(tx);
        decoder.running = Some(Job {
            key: "a".to_string(),
            result,
            started: Instant::now(),
            wanted: true,
        });
        assert_eq!(finish(&mut decoder), Some(Err(NOT_LOADED)));
    }
}
