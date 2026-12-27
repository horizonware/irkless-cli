//! Display helpers shared by the renderers: Nerd Font glyphs, date and
//! markdown formatting, image previews, text-field cursors, and the column
//! layout.

pub(super) mod date_format;
pub(super) mod glyphs;
pub(crate) mod image_decode;
pub(crate) mod image_preview;
mod jpeg_info;
pub(super) mod layout;
pub(super) mod markdown;
mod preview_download;
pub(super) mod text_cursor;
mod webp_size;
