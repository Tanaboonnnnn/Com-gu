#![forbid(unsafe_code)]
//! Bounded image validation and transport encoding for the Core `view_image` tool.
//!
//! The model path is resolved through the approved-root [`comgu_files::FileEngine`];
//! this crate never touches the filesystem directly and never repeats root or path
//! policy. Accepted formats are PNG, JPEG, GIF and WebP, matching the v4.1.7
//! `view_image` contract. Every accepted file is decoded to pixels before its bytes
//! can enter an MCP `image` content block, so a structurally plausible but
//! undecodable file is refused instead of breaking the consumer's message stream.
//!
//! Limits (all documented in the README):
//!
//! - raw image ceiling [`MAX_VIEW_IMAGE_BYTES`] (6,242,304 bytes) so the base64
//!   transport plus ordinary JSON metadata fits inside the 8 MiB wire envelope;
//! - decoded pixel ceiling [`MAX_DECODED_IMAGE_PIXELS`] (16,777,216 pixels);
//! - decoded byte ceiling [`MAX_DECODED_IMAGE_BYTES`] (64 MiB).
//!
//! Errors are path-free: they name only the virtual path or a static reason, never
//! the physical approved-root path.

use std::io::Cursor;
use std::num::NonZeroU64;

use base64::Engine as _;
use comgu_files::{EntryKind, FileEngine, ReadBytesRequest, RootAuthority};

/// Wire budget for the serialized base64 image plus ordinary JSON/result metadata.
pub const MAX_VIEW_IMAGE_WIRE_BYTES: usize = 8 * 1024 * 1024;
/// Reserved wire budget for JSON framing and result metadata around the base64 image.
pub const MAX_VIEW_IMAGE_WIRE_OVERHEAD: usize = 64 * 1024;
/// Raw image transport ceiling: the largest file whose base64 fits the wire envelope.
pub const MAX_VIEW_IMAGE_BYTES: usize =
    ((MAX_VIEW_IMAGE_WIRE_BYTES - MAX_VIEW_IMAGE_WIRE_OVERHEAD) * 3) / 4;
/// Generic image file ceiling (matches v4 `MAX_IMAGE_BYTES`).
pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
/// Bound decoded pixels independently of the compressed transport/file ceiling.
pub const MAX_DECODED_IMAGE_PIXELS: usize = 16 * 1024 * 1024;
/// Bound decoded bytes independently of the compressed transport/file ceiling.
pub const MAX_DECODED_IMAGE_BYTES: usize = 64 * 1024 * 1024;

/// The single model-facing refusal for bytes that are not a decodable image.
pub const VIEW_IMAGE_INVALID_MESSAGE: &str =
    "unable to process image: invalid or unsupported image data";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageMime {
    Png,
    Jpeg,
    Gif,
    WebP,
}

impl ImageMime {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::WebP => "image/webp",
        }
    }
}

/// One validated image ready for an MCP `image` content block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewImageResult {
    pub virtual_path: String,
    pub mime_type: &'static str,
    pub base64: String,
    pub bytes: usize,
}

/// Sniff the supported image signature, matching v4 `imageMime`.
#[must_use]
pub fn detect_mime(bytes: &[u8]) -> Option<ImageMime> {
    if bytes.len() >= 8 && bytes[..8] == [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a] {
        return Some(ImageMime::Png);
    }
    if bytes.len() >= 3 && bytes[..3] == [0xff, 0xd8, 0xff] {
        return Some(ImageMime::Jpeg);
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Some(ImageMime::Gif);
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(ImageMime::WebP);
    }
    None
}

/// Prove that `bytes` decode to pixels for the sniffed format under the limits.
#[must_use]
pub fn validate_image(mime: ImageMime, bytes: &[u8]) -> bool {
    match mime {
        ImageMime::Png => decode_png(bytes).is_ok(),
        ImageMime::Jpeg => decode_jpeg(bytes).is_ok(),
        ImageMime::Gif => decode_gif(bytes).is_ok(),
        ImageMime::WebP => decode_webp(bytes).is_ok(),
    }
}

/// Resolve `path` through the approved-root engine, read it under the transport
/// ceiling, validate it and return the base64 payload for an `image` block.
pub fn view_image<A: RootAuthority>(
    engine: &FileEngine<A>,
    path: &str,
) -> Result<ViewImageResult, String> {
    let label = safe_label(engine, path);
    let meta = engine
        .metadata(path)
        .map_err(|error| format!("unable to locate image at `{label}`: {}", error.message()))?;
    if meta.kind != EntryKind::File {
        return Err(format!("image path `{}` is not a file", meta.virtual_path));
    }
    let limit = MAX_VIEW_IMAGE_BYTES;
    if meta.bytes > limit as u64 {
        return Err(format!(
            "unable to read image at `{}`: image is too large to return ({}; limit {})",
            meta.virtual_path,
            format_bytes(meta.bytes),
            format_bytes(limit as u64)
        ));
    }
    let read = engine
        .read_bytes(ReadBytesRequest::new(path, limit))
        .map_err(|error| {
            if error.kind() == comgu_files::ErrorKind::TooLarge {
                format!(
                    "unable to read image at `{}`: image is too large to return (limit {})",
                    meta.virtual_path,
                    format_bytes(limit as u64)
                )
            } else {
                format!(
                    "unable to read image at `{}`: {}",
                    meta.virtual_path,
                    error.message()
                )
            }
        })?;
    let mime = detect_mime(&read.bytes).ok_or_else(|| VIEW_IMAGE_INVALID_MESSAGE.to_owned())?;
    if !validate_image(mime, &read.bytes) {
        return Err(VIEW_IMAGE_INVALID_MESSAGE.to_owned());
    }
    let base64 = base64::engine::general_purpose::STANDARD.encode(&read.bytes);
    Ok(ViewImageResult {
        virtual_path: read.virtual_path,
        mime_type: mime.as_str(),
        base64,
        bytes: read.bytes.len(),
    })
}

/// Echo only a virtual path whose first segment is an approved root alias. A native
/// path (or unknown root) is never echoed because it may contain a physical root.
fn safe_label<A: RootAuthority>(engine: &FileEngine<A>, path: &str) -> String {
    let trimmed = path.trim();
    if let Some(rest) = trimmed.strip_prefix('/') {
        let first = rest.split(['/', '\\']).next().unwrap_or("");
        if engine
            .authority()
            .snapshot()
            .aliases()
            .iter()
            .any(|alias| alias.eq_ignore_ascii_case(first))
        {
            return trimmed.to_owned();
        }
    }
    "the requested path".to_owned()
}

fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

fn check_dimensions(width: u64, height: u64) -> bool {
    width > 0
        && height > 0
        && width
            .checked_mul(height)
            .is_some_and(|pixels| pixels <= MAX_DECODED_IMAGE_PIXELS as u64)
}

fn decode_png(bytes: &[u8]) -> Result<(), ()> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: MAX_DECODED_IMAGE_BYTES,
    });
    let mut reader = decoder.read_info().map_err(|_| ())?;
    let info = reader.info();
    if !check_dimensions(u64::from(info.width), u64::from(info.height)) {
        return Err(());
    }
    let size = reader.output_buffer_size().ok_or(())?;
    if size == 0 || size > MAX_DECODED_IMAGE_BYTES {
        return Err(());
    }
    let mut buffer = vec![0u8; size];
    let frame = reader.next_frame(&mut buffer).map_err(|_| ())?;
    if !check_dimensions(u64::from(frame.width), u64::from(frame.height)) {
        return Err(());
    }
    let decoded = frame.buffer_size();
    if decoded == 0 || decoded > MAX_DECODED_IMAGE_BYTES || frame.line_size == 0 {
        return Err(());
    }
    Ok(())
}

fn decode_jpeg(bytes: &[u8]) -> Result<(), ()> {
    let options = zune_jpeg::zune_core::options::DecoderOptions::default()
        .set_strict_mode(true)
        .set_max_width(65_535)
        .set_max_height(65_535);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(Cursor::new(bytes), options);
    decoder.decode_headers().map_err(|_| ())?;
    let info = decoder.info().ok_or(())?;
    if !check_dimensions(u64::from(info.width), u64::from(info.height)) {
        return Err(());
    }
    let size = decoder.output_buffer_size().ok_or(())?;
    if size == 0 || size > MAX_DECODED_IMAGE_BYTES {
        return Err(());
    }
    let pixels = decoder.decode().map_err(|_| ())?;
    if pixels.len() != size || pixels.len() > MAX_DECODED_IMAGE_BYTES {
        return Err(());
    }
    Ok(())
}

fn decode_gif(bytes: &[u8]) -> Result<(), ()> {
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::Indexed);
    options.set_memory_limit(gif::MemoryLimit::Bytes(
        NonZeroU64::new(MAX_DECODED_IMAGE_BYTES as u64).ok_or(())?,
    ));
    options.check_frame_consistency(true);
    let mut decoder = options.read_info(Cursor::new(bytes)).map_err(|_| ())?;
    if !check_dimensions(u64::from(decoder.width()), u64::from(decoder.height())) {
        return Err(());
    }
    let frame = decoder.read_next_frame().map_err(|_| ())?.ok_or(())?;
    if !check_dimensions(u64::from(frame.width), u64::from(frame.height)) {
        return Err(());
    }
    let expected = usize::from(frame.width)
        .checked_mul(usize::from(frame.height))
        .ok_or(())?;
    if expected == 0 || expected > MAX_DECODED_IMAGE_BYTES || frame.buffer.len() != expected {
        return Err(());
    }
    Ok(())
}

fn decode_webp(bytes: &[u8]) -> Result<(), ()> {
    let mut decoder = image_webp::WebPDecoder::new(Cursor::new(bytes)).map_err(|_| ())?;
    decoder.set_memory_limit(MAX_DECODED_IMAGE_BYTES);
    let (width, height) = decoder.dimensions();
    if !check_dimensions(u64::from(width), u64::from(height)) {
        return Err(());
    }
    let size = decoder.output_buffer_size().ok_or(())?;
    if size == 0 || size > MAX_DECODED_IMAGE_BYTES {
        return Err(());
    }
    let mut buffer = vec![0u8; size];
    decoder.read_image(&mut buffer).map_err(|_| ())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_budget_fits_the_wire_envelope() {
        let encoded = 4 * MAX_VIEW_IMAGE_BYTES.div_ceil(3);
        assert!(encoded + MAX_VIEW_IMAGE_WIRE_OVERHEAD <= MAX_VIEW_IMAGE_WIRE_BYTES);
        assert_eq!(MAX_VIEW_IMAGE_BYTES, 6_242_304);
        const { assert!(MAX_VIEW_IMAGE_BYTES <= MAX_IMAGE_BYTES) };
    }

    #[test]
    fn decoded_dimension_and_byte_ceilings_are_exact() {
        assert_eq!(MAX_IMAGE_BYTES, 8 * 1024 * 1024);
        assert_eq!(MAX_DECODED_IMAGE_PIXELS, 16 * 1024 * 1024);
        assert_eq!(MAX_DECODED_IMAGE_BYTES, 64 * 1024 * 1024);
        assert!(check_dimensions(4096, 4096));
        assert!(check_dimensions(MAX_DECODED_IMAGE_PIXELS as u64, 1));
        assert!(!check_dimensions(4096, 4097));
        assert!(!check_dimensions(MAX_DECODED_IMAGE_PIXELS as u64 + 1, 1));
        assert!(!check_dimensions(0, 1));
        assert!(!check_dimensions(1, 0));
        assert!(!check_dimensions(u64::MAX, 2));
    }

    #[test]
    fn detects_supported_signatures_only() {
        assert_eq!(detect_mime(b"\x89PNG\r\n\x1a\nrest"), Some(ImageMime::Png));
        assert_eq!(
            detect_mime(&[0xff, 0xd8, 0xff, 0xe0]),
            Some(ImageMime::Jpeg)
        );
        assert_eq!(detect_mime(b"GIF89a...."), Some(ImageMime::Gif));
        assert_eq!(detect_mime(b"GIF87a...."), Some(ImageMime::Gif));
        assert_eq!(
            detect_mime(b"RIFF\x00\x00\x00\x00WEBPVP8 "),
            Some(ImageMime::WebP)
        );
        assert_eq!(detect_mime(b"not an image"), None);
        assert_eq!(detect_mime(b""), None);
        assert_eq!(detect_mime(b"\x89PNG"), None);
    }
}
