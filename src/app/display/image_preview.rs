//! Attachment image preview loading and text fallback rendering.

use std::time::Duration;

use crate::api::{AttachmentMissing, AttachmentTooLarge, Client, DownloadLimit};
use crate::app::{App, InfoItem};
use crate::core::attachments::AttachParent;
use crate::models::Attachment;

const MAX_PREVIEW_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const MAX_PREVIEW_IMAGE_PIXELS: u64 = 40_000_000;

/// The download holds the event loop, and only moving onto an attachment
/// starts it, so it waits less than an explicit open does: this long for the
/// server or between two chunks, and [`DOWNLOAD_DEADLINE`] in all.
const DOWNLOAD_STALL: Duration = Duration::from_secs(10);
const DOWNLOAD_DEADLINE: Duration = Duration::from_secs(30);

const TOO_LARGE: &str = "Image is too large to preview";

fn is_previewable_image_attachment(attachment: &Attachment) -> bool {
    if let Some(mime_type) = &attachment.mime_type {
        return mime_type.starts_with("image/");
    }

    let Some(filename) = &attachment.filename else {
        return false;
    };
    let ext = std::path::Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    ["jpg", "jpeg", "png", "gif", "bmp", "webp"].contains(&ext.as_str())
}

fn decode_preview_image(image_data: &[u8]) -> image::ImageResult<image::DynamicImage> {
    if image_data.len() > MAX_PREVIEW_IMAGE_BYTES {
        return Err(image::ImageError::Limits(
            image::error::LimitError::from_kind(image::error::LimitErrorKind::InsufficientMemory),
        ));
    }
    let img = image::load_from_memory(image_data)?;
    let pixels = u64::from(img.width()) * u64::from(img.height());
    if pixels > MAX_PREVIEW_IMAGE_PIXELS {
        return Err(image::ImageError::Limits(
            image::error::LimitError::from_kind(image::error::LimitErrorKind::DimensionError),
        ));
    }
    Ok(img)
}

/// Download a preview image: at most [`MAX_PREVIEW_IMAGE_BYTES`], each wait
/// bounded by `stall` and the whole by `deadline`.
async fn download_image(
    client: &Client,
    id: &str,
    stall: Duration,
    deadline: Duration,
) -> anyhow::Result<Vec<u8>> {
    let limit = DownloadLimit::Refuse(MAX_PREVIEW_IMAGE_BYTES);
    tokio::time::timeout(deadline, client.download_attachment(id, limit, stall))
        .await
        .map_err(|_| anyhow::anyhow!("the download took too long"))?
        .map(|download| download.bytes)
}

impl App {
    pub(crate) fn clear_image_preview(&mut self) {
        self.image_preview.visible = false;
        self.image_preview.lines.clear();
        self.image_preview.current = None;
    }

    /// Preview the selected attachment row. Returns the attachment and its
    /// parent when the server 404'd it, for the caller to reconcile.
    pub(crate) async fn update_image_preview(
        &mut self,
        client: &Client,
    ) -> Option<(AttachParent, Attachment)> {
        if self.selected_column == 2
            && let Some(info_idx) = self.info.state.selected()
            && let Some(InfoItem::Attachment(att_idx)) = self.info.items.get(info_idx).cloned()
            && let Some(parent) = self.info_parent()
            && let Some(attachment) = self.attachments_of(&parent).into_iter().nth(att_idx)
        {
            let missing = self.load_image_preview(&attachment, client).await;
            return missing.then_some((parent, attachment));
        }

        self.clear_image_preview();
        None
    }

    /// Fetch and render `attachment`. Returns true when the server answered
    /// 404 ([`AttachmentMissing`]); the preview is then left cleared.
    pub(crate) async fn load_image_preview(
        &mut self,
        attachment: &Attachment,
        client: &Client,
    ) -> bool {
        log::debug!(
            "Loading image preview for attachment {} ({})",
            attachment.id,
            attachment.filename.as_deref().unwrap_or("unknown")
        );
        self.image_preview.visible = false;
        self.image_preview.lines.clear();

        if attachment.expired_at.is_some() {
            log::debug!("Attachment is an expired stub, not fetching");
            return false;
        }
        if !is_previewable_image_attachment(attachment) {
            log::debug!("Attachment is not previewable as an image, skipping");
            return false;
        }

        let cache_key = crate::app::attachments::preview_cache_key(&attachment.id);
        if let Some(image_data) = self.image_preview.cache.get(&cache_key).cloned() {
            log::debug!("Using cached image data ({} bytes)", image_data.len());
            self.render_image_to_text(&image_data);
            return false;
        }

        let known_too_large = attachment
            .size
            .and_then(|n| usize::try_from(n).ok())
            .is_some_and(|n| n > MAX_PREVIEW_IMAGE_BYTES);
        if known_too_large {
            self.show_preview_message(TOO_LARGE);
            return false;
        }

        log::debug!("Fetching attachment from API...");
        match download_image(client, &attachment.id, DOWNLOAD_STALL, DOWNLOAD_DEADLINE).await {
            Ok(image_data) => {
                log::debug!("Successfully fetched {} bytes", image_data.len());
                self.image_preview
                    .cache
                    .insert(cache_key, image_data.clone());
                self.render_image_to_text(&image_data);
                false
            }
            Err(e) if e.downcast_ref::<AttachmentMissing>().is_some() => true,
            Err(e) if e.downcast_ref::<AttachmentTooLarge>().is_some() => {
                self.show_preview_message(TOO_LARGE);
                false
            }
            Err(e) => {
                log::warn!("Failed to fetch attachment: {e:#}");
                self.show_preview_message(&format!("Couldn't load the preview: {e}"));
                false
            }
        }
    }

    fn show_preview_message(&mut self, message: &str) {
        self.image_preview.lines = vec![message.to_string()];
        self.image_preview.visible = true;
    }

    pub(crate) fn render_image_to_text(&mut self, image_data: &[u8]) {
        log::debug!("Rendering image natively ({} bytes)", image_data.len());
        self.image_preview.lines.clear();

        match decode_preview_image(image_data) {
            Ok(img) => {
                log::debug!(
                    "Image loaded successfully: {}x{}",
                    img.width(),
                    img.height()
                );
                self.image_preview.current = Some(img.clone());
                self.image_preview.visible = true;
                self.try_native_image_display(&img);
                log::debug!("Image preview prepared");
            }
            Err(e) => {
                log::error!("Failed to load image from memory: {e}");
                self.image_preview.current = None;
                self.image_preview
                    .lines
                    .push("❌ Could not load image".to_string());
                self.image_preview.visible = true;
            }
        }
    }

    pub(crate) fn try_native_image_display(&mut self, img: &image::DynamicImage) {
        self.image_preview
            .lines
            .push("🖼️ Image preview available".to_string());
        self.image_preview
            .lines
            .push(format!("📐 Dimensions: {}×{}", img.width(), img.height()));
        self.create_small_ascii_preview(img);
    }

    pub(crate) fn create_small_ascii_preview(&mut self, img: &image::DynamicImage) {
        let small_img = img
            .resize(20, 10, image::imageops::FilterType::Lanczos3)
            .to_luma8();
        self.image_preview.lines.push(String::new());
        self.image_preview.lines.push("📷 Preview:".to_string());

        let chars = [' ', '░', '▒', '▓', '█'];

        for y in 0..small_img.height() {
            let mut line = String::new();
            for x in 0..small_img.width() {
                let pixel = f32::from(small_img.get_pixel(x, y)[0]) / 255.0;
                let char_idx = (pixel * (chars.len() - 1) as f32) as usize;
                line.push(chars[char_idx]);
            }
            self.image_preview.lines.push(line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::test_server::client_for;

    fn attachment(filename: Option<&str>, mime_type: Option<&str>) -> Attachment {
        Attachment {
            id: "att-1".to_string(),
            filename: filename.map(str::to_string),
            file_path: None,
            thumbnail_path: None,
            mime_type: mime_type.map(str::to_string),
            size: None,
            expires_at: None,
            expired_at: None,
        }
    }

    #[test]
    fn preview_eligibility_uses_mime_type_or_image_extension() {
        assert!(is_previewable_image_attachment(&attachment(
            Some("report.pdf"),
            Some("image/png")
        )));
        assert!(is_previewable_image_attachment(&attachment(
            Some("photo.WEBP"),
            None
        )));
        assert!(!is_previewable_image_attachment(&attachment(
            Some("report.pdf"),
            None
        )));
        assert!(!is_previewable_image_attachment(&attachment(None, None)));
    }

    #[test]
    fn decode_preview_image_reports_valid_or_invalid_bytes() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(1, 1)
            .write_to(&mut png, image::ImageFormat::Png)
            .expect("test png encodes");

        let decoded = decode_preview_image(png.get_ref()).expect("valid png decodes");
        assert_eq!((decoded.width(), decoded.height()), (1, 1));
        assert!(decode_preview_image(b"not an image").is_err());
    }

    fn app() -> App {
        App::new(vec![], vec![], vec![], vec![], None)
    }

    #[tokio::test]
    async fn a_download_past_the_size_limit_is_refused_and_not_kept() {
        let mut response = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
        response.resize(response.len() + MAX_PREVIEW_IMAGE_BYTES + 1, 0);
        let (base, _server) = crate::api::test_server::serve_raw(response).await;
        let (client, _tokens) = client_for(base);
        let mut app = app();
        let missing = app
            .load_image_preview(&attachment(Some("a.png"), None), &client)
            .await;
        assert!(!missing);
        assert_eq!(app.image_preview.lines, [TOO_LARGE]);
        assert!(!app.image_preview.cache.contains_key("attachment_att-1"));
    }

    #[tokio::test]
    async fn an_image_known_to_be_too_large_is_never_requested() {
        // Nothing listens here: a request would say "Couldn't load".
        let (client, _tokens) = client_for("http://127.0.0.1:1".to_string());
        let mut big = attachment(Some("a.png"), None);
        big.size = Some(MAX_PREVIEW_IMAGE_BYTES as i64 + 1);
        let mut app = app();
        app.load_image_preview(&big, &client).await;
        assert_eq!(app.image_preview.lines, [TOO_LARGE]);
    }

    #[tokio::test]
    async fn a_download_that_drips_is_given_up() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket.read(&mut [0u8; 4096]).await;
            let head = b"HTTP/1.1 200 OK\r\nContent-Length: 100000\r\n\r\n";
            let _ = socket.write_all(head).await;
            // Never quiet for long enough to count as stalled.
            for _ in 0..200 {
                let _ = socket.write_all(b"x").await;
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        });
        let (client, _tokens) = client_for(format!("http://{addr}"));
        let err = download_image(
            &client,
            "a1",
            Duration::from_secs(2),
            Duration::from_millis(300),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("too long"), "{err:#}");
        server.abort();
    }

    #[test]
    fn decode_preview_image_rejects_oversized_input() {
        let oversized = vec![0_u8; MAX_PREVIEW_IMAGE_BYTES + 1];

        assert!(decode_preview_image(&oversized).is_err());
    }
}
