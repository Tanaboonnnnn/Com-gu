#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use comgu_files::{ApprovedRoots, FileEngine};
use comgu_image::{
    ImageMime, MAX_VIEW_IMAGE_BYTES, VIEW_IMAGE_INVALID_MESSAGE, detect_mime, validate_image,
    view_image,
};

const VALID_PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
const VALID_JPEG: &str = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/2wBDAQkJCQwLDBgNDRgyIRwhMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjL/wAARCAACAAIDASIAAhEBAxEB/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/8QAHwEAAwEBAQEBAQEBAQAAAAAAAAECAwQFBgcICQoL/8QAtREAAgECBAQDBAcFBAQAAQJ3AAECAxEEBSExBhJBUQdhcRMiMoEIFEKRobHBCSMzUvAVYnLRChYkNOEl8RcYGRomJygpKjU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6goOEhYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX2Nna4uPk5ebn6Onq8vP09fb3+Pn6/9oADAMBAAIRAxEAPwD0LwrY2kvhDRJJLWB3ewgZmaMEkmNckmiiivynF/7xU9X+Z89X/iy9X+Z//9k=";
const VALID_GIF: &str = "R0lGODdhAgACAIEAAP//AAD/AP8AAAAA/ywAAAAAAgACAAAIBwAFBBgAICAAOw==";
const VALID_WEBP: &str = "UklGRkYAAABXRUJQVlA4IDoAAADQAQCdASoCAAIAAUAmJZgCdAEO+KkLAAD+68fy0Z8T/GL/+rQ3mHY2QAs0MmFD/4tD+3n/BrbSbQAA";

fn decode(text: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .expect("fixture base64")
}

fn png_crc32(data: &[u8], start: usize, end: usize) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in &data[start..end] {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                0xedb8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            };
        }
    }
    crc ^ 0xffff_ffff
}

fn png_without_image_data() -> Vec<u8> {
    let valid = decode(VALID_PNG);
    let mut out = valid[..8].to_vec();
    let mut offset = 8;
    while offset + 12 <= valid.len() {
        let length = u32::from_be_bytes(valid[offset..offset + 4].try_into().unwrap()) as usize;
        let end = offset + 12 + length;
        let kind = &valid[offset + 4..offset + 8];
        if kind != b"IDAT" {
            out.extend_from_slice(&valid[offset..end]);
        }
        offset = end;
    }
    out
}

fn png_with_replaced_image_data(payload: &[u8]) -> Vec<u8> {
    let valid = decode(VALID_PNG);
    let mut out = valid[..8].to_vec();
    let mut offset = 8;
    while offset + 12 <= valid.len() {
        let length = u32::from_be_bytes(valid[offset..offset + 4].try_into().unwrap()) as usize;
        let end = offset + 12 + length;
        if &valid[offset + 4..offset + 8] == b"IDAT" {
            let mut chunk = vec![0u8; 12 + payload.len()];
            chunk[..4].copy_from_slice(&(payload.len() as u32).to_be_bytes());
            chunk[4..8].copy_from_slice(b"IDAT");
            chunk[8..8 + payload.len()].copy_from_slice(payload);
            let crc = png_crc32(&chunk, 4, 8 + payload.len());
            chunk[8 + payload.len()..].copy_from_slice(&crc.to_be_bytes());
            out.extend_from_slice(&chunk);
        } else {
            out.extend_from_slice(&valid[offset..end]);
        }
        offset = end;
    }
    out
}

fn png_with_corrupt_deflate_and_valid_chunk_crc() -> Vec<u8> {
    let mut bytes = decode(VALID_PNG);
    let mut offset = 8;
    while offset + 12 <= bytes.len() {
        let length = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
        let type_start = offset + 4;
        let data_start = offset + 8;
        let crc_offset = data_start + length;
        if &bytes[type_start..data_start] == b"IDAT" {
            for byte in &mut bytes[data_start..crc_offset] {
                *byte = 0;
            }
            let crc = png_crc32(&bytes, type_start, crc_offset);
            bytes[crc_offset..crc_offset + 4].copy_from_slice(&crc.to_be_bytes());
            return bytes;
        }
        offset = crc_offset + 4;
    }
    panic!("fixture has no IDAT");
}

fn png_with_oversized_decoded_geometry() -> Vec<u8> {
    let mut bytes = decode(VALID_PNG);
    let mut offset = 8;
    while offset + 12 <= bytes.len() {
        let length = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
        let type_start = offset + 4;
        let data_start = offset + 8;
        let crc_offset = data_start + length;
        if &bytes[type_start..data_start] == b"IHDR" {
            bytes[data_start..data_start + 4].copy_from_slice(&8192u32.to_be_bytes());
            bytes[data_start + 4..data_start + 8].copy_from_slice(&8192u32.to_be_bytes());
            let crc = png_crc32(&bytes, type_start, crc_offset);
            bytes[crc_offset..crc_offset + 4].copy_from_slice(&crc.to_be_bytes());
            return bytes;
        }
        offset = crc_offset + 4;
    }
    panic!("fixture has no IHDR");
}

fn jpeg_without_scan_data() -> Vec<u8> {
    vec![
        0xff, 0xd8, 0xff, 0xc0, 0x00, 0x0b, 0x08, 0x00, 0x01, 0x00, 0x01, 0x01, 0x01, 0x11, 0x00,
        0xff, 0xd9,
    ]
}

fn jpeg_with_scan_header_but_no_entropy_data() -> Vec<u8> {
    vec![
        0xff, 0xd8, 0xff, 0xc0, 0x00, 0x0b, 0x08, 0x00, 0x01, 0x00, 0x01, 0x01, 0x01, 0x11, 0x00,
        0xff, 0xda, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3f, 0x00, 0xff, 0xd9,
    ]
}

fn gif_without_image_frame() -> Vec<u8> {
    vec![
        0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x3b,
    ]
}

fn gif_with_descriptor_but_no_lzw_data() -> Vec<u8> {
    vec![
        0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x2c, 0x00,
        0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x3b,
    ]
}

fn webp_without_image_bitstream() -> Vec<u8> {
    let mut bytes = vec![0u8; 30];
    bytes[0..4].copy_from_slice(b"RIFF");
    bytes[4..8].copy_from_slice(&22u32.to_le_bytes());
    bytes[8..12].copy_from_slice(b"WEBP");
    bytes[12..16].copy_from_slice(b"VP8X");
    bytes[16..20].copy_from_slice(&10u32.to_le_bytes());
    bytes
}

fn webp_with_empty_vp8_chunk() -> Vec<u8> {
    let mut bytes = vec![0u8; 20];
    bytes[0..4].copy_from_slice(b"RIFF");
    bytes[4..8].copy_from_slice(&12u32.to_le_bytes());
    bytes[8..12].copy_from_slice(b"WEBP");
    bytes[12..16].copy_from_slice(b"VP8 ");
    bytes[16..20].copy_from_slice(&0u32.to_le_bytes());
    bytes
}

fn webp_with_garbage_vp8_payload() -> Vec<u8> {
    let mut bytes = vec![0u8; 30];
    bytes[0..4].copy_from_slice(b"RIFF");
    bytes[4..8].copy_from_slice(&22u32.to_le_bytes());
    bytes[8..12].copy_from_slice(b"WEBP");
    bytes[12..16].copy_from_slice(b"VP8 ");
    bytes[16..20].copy_from_slice(&10u32.to_le_bytes());
    bytes
}

fn webp_with_plausible_vp8_prefix_but_no_bitstream() -> Vec<u8> {
    let payload = [0x00, 0x00, 0x00, 0x9d, 0x01, 0x2a, 0x01, 0x00, 0x01, 0x00];
    let mut bytes = vec![0u8; 20 + payload.len()];
    let riff_size = (bytes.len() - 8) as u32;
    bytes[0..4].copy_from_slice(b"RIFF");
    bytes[4..8].copy_from_slice(&riff_size.to_le_bytes());
    bytes[8..12].copy_from_slice(b"WEBP");
    bytes[12..16].copy_from_slice(b"VP8 ");
    bytes[16..20].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    bytes[20..].copy_from_slice(&payload);
    bytes
}

#[test]
fn valid_images_decode_for_every_supported_format() {
    for (text, mime) in [
        (VALID_PNG, ImageMime::Png),
        (VALID_JPEG, ImageMime::Jpeg),
        (VALID_GIF, ImageMime::Gif),
        (VALID_WEBP, ImageMime::WebP),
    ] {
        let bytes = decode(text);
        assert_eq!(detect_mime(&bytes), Some(mime));
        assert!(validate_image(mime, &bytes), "{mime:?} should decode");
    }
}

#[test]
fn structurally_plausible_but_undecodable_images_are_rejected() {
    let png_cases: [(&str, Vec<u8>); 5] = [
        ("missing IDAT", png_without_image_data()),
        (
            "corrupt deflate with valid chunk CRC",
            png_with_corrupt_deflate_and_valid_chunk_crc(),
        ),
        (
            "valid zlib header over garbage deflate",
            png_with_replaced_image_data(&[0x78, 0x9c, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]),
        ),
        (
            "truncated pixel data",
            png_with_replaced_image_data(&[0x78, 0x9c, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01]),
        ),
        (
            "oversized decoded geometry",
            png_with_oversized_decoded_geometry(),
        ),
    ];
    for (label, bytes) in png_cases {
        assert_eq!(detect_mime(&bytes), Some(ImageMime::Png), "{label}");
        assert!(!validate_image(ImageMime::Png, &bytes), "{label}");
    }

    let jpeg_cases: [(&str, Vec<u8>); 2] = [
        ("JPEG without scan data", jpeg_without_scan_data()),
        (
            "JPEG with scan header but no entropy data",
            jpeg_with_scan_header_but_no_entropy_data(),
        ),
    ];
    for (label, bytes) in jpeg_cases {
        assert_eq!(detect_mime(&bytes), Some(ImageMime::Jpeg), "{label}");
        assert!(!validate_image(ImageMime::Jpeg, &bytes), "{label}");
    }

    let gif_cases: [(&str, Vec<u8>); 2] = [
        ("GIF without image frame", gif_without_image_frame()),
        (
            "GIF with descriptor but no LZW data",
            gif_with_descriptor_but_no_lzw_data(),
        ),
    ];
    for (label, bytes) in gif_cases {
        assert_eq!(detect_mime(&bytes), Some(ImageMime::Gif), "{label}");
        assert!(!validate_image(ImageMime::Gif, &bytes), "{label}");
    }

    let webp_cases: [(&str, Vec<u8>); 4] = [
        (
            "WebP with only a VP8X canvas header",
            webp_without_image_bitstream(),
        ),
        (
            "WebP with an empty VP8 bitstream chunk",
            webp_with_empty_vp8_chunk(),
        ),
        (
            "WebP with a garbage VP8 bitstream",
            webp_with_garbage_vp8_payload(),
        ),
        (
            "WebP with a plausible VP8 prefix but no decodable bitstream",
            webp_with_plausible_vp8_prefix_but_no_bitstream(),
        ),
    ];
    for (label, bytes) in webp_cases {
        assert_eq!(detect_mime(&bytes), Some(ImageMime::WebP), "{label}");
        assert!(!validate_image(ImageMime::WebP, &bytes), "{label}");
    }
}

struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = match std::env::var_os("COMGU_TEST_TMP") {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ => std::env::temp_dir(),
        };
        fs::create_dir_all(&base).unwrap();
        let path = base.join(format!(
            "comgu-image-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self { path }
    }

    fn file(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = self.path.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn assert_no_leak(text: &str, root: &Path) {
    let raw = root.to_string_lossy().into_owned();
    assert!(!text.contains(&raw), "leaked physical root {raw:?}: {text}");
    if let Ok(canonical) = fs::canonicalize(root) {
        let canonical = canonical.to_string_lossy().into_owned();
        assert!(
            !text.contains(&canonical),
            "leaked canonical root {canonical:?}: {text}"
        );
        let stripped = canonical.strip_prefix(r"\\?\").unwrap_or(&canonical);
        assert!(
            !text.contains(stripped),
            "leaked canonical root {stripped:?}: {text}"
        );
    }
}

#[test]
fn view_image_resolves_through_the_approved_root_and_returns_base64() {
    let scratch = Scratch::new("view");
    let root = scratch.path.join("project");
    fs::create_dir_all(&root).unwrap();
    let png = decode(VALID_PNG);
    scratch.file("project/pixel.png", &png);
    scratch.file("project/notes.txt", b"not an image");
    scratch.file("project/broken.png", b"\x89PNG\r\n\x1a\nnot really");
    fs::create_dir_all(root.join("folder")).unwrap();
    let roots = Arc::new(ApprovedRoots::new());
    roots.add_root("project", &root).unwrap();
    let engine = FileEngine::new(roots);

    let result = view_image(&engine, "/project/pixel.png").unwrap();
    assert_eq!(result.virtual_path, "/project/pixel.png");
    assert_eq!(result.mime_type, "image/png");
    assert_eq!(result.bytes, png.len());
    assert_eq!(
        result.base64,
        base64::engine::general_purpose::STANDARD.encode(&png)
    );

    let native_path = root.join("pixel.png").to_string_lossy().into_owned();
    let native_result = view_image(&engine, &native_path).unwrap();
    assert_eq!(native_result.virtual_path, "/project/pixel.png");
    assert_eq!(native_result.base64, result.base64);

    let missing = view_image(&engine, "/project/missing.png").unwrap_err();
    assert!(
        missing.starts_with("unable to locate image at `/project/missing.png`: "),
        "{missing}"
    );
    assert_no_leak(&missing, &root);

    let invalid = view_image(&engine, "/project/notes.txt").unwrap_err();
    assert_eq!(invalid, VIEW_IMAGE_INVALID_MESSAGE);
    let broken = view_image(&engine, "/project/broken.png").unwrap_err();
    assert_eq!(broken, VIEW_IMAGE_INVALID_MESSAGE);

    let folder = view_image(&engine, "/project/folder").unwrap_err();
    assert_eq!(folder, "image path `/project/folder` is not a file");

    let outside = view_image(&engine, "/etc/passwd").unwrap_err();
    assert!(
        outside.starts_with("unable to locate image at `the requested path`: "),
        "{outside}"
    );
    assert!(outside.contains("Approved roots: /project"), "{outside}");
    assert_no_leak(&outside, &root);

    let native_outside = if cfg!(windows) {
        r"C:\Windows\win.ini".to_owned()
    } else {
        "/etc/passwd".to_owned()
    };
    let native_error = view_image(&engine, &native_outside).unwrap_err();
    assert!(
        native_error.contains("native path is not inside an approved folder"),
        "{native_error}"
    );
    assert_no_leak(&native_error, &root);

    let traversal = view_image(&engine, "/project/../secret.png").unwrap_err();
    assert!(
        traversal.contains("path traversal (\"..\") is not allowed"),
        "{traversal}"
    );
    assert_no_leak(&traversal, &root);
}

#[test]
fn view_image_refuses_files_over_the_transport_ceiling() {
    let scratch = Scratch::new("limits");
    let root = scratch.path.join("project");
    fs::create_dir_all(&root).unwrap();
    let png = decode(VALID_PNG);
    scratch.file("project/pixel.png", &png);
    let mut over_wire = png.clone();
    over_wire.resize(8 * 1024 * 1024 + 1, 0);
    scratch.file("project/over-wire.png", &over_wire);
    let mut over_raw = png.clone();
    over_raw.resize(MAX_VIEW_IMAGE_BYTES + 1, 0);
    scratch.file("project/over-raw.png", &over_raw);
    let roots = Arc::new(ApprovedRoots::new());
    roots.add_root("project", &root).unwrap();
    let engine = FileEngine::new(roots);

    let wire_error = view_image(&engine, "/project/over-wire.png").unwrap_err();
    assert!(
        wire_error.starts_with("unable to read image at `/project/over-wire.png`: image is too large to return (8.0 MB; limit 6.0 MB)"),
        "{wire_error}"
    );
    assert_no_leak(&wire_error, &root);

    let raw_error = view_image(&engine, "/project/over-raw.png").unwrap_err();
    assert!(
        raw_error.starts_with("unable to read image at `/project/over-raw.png`: image is too large to return (6.0 MB; limit 6.0 MB)"),
        "{raw_error}"
    );
    assert_no_leak(&raw_error, &root);

    let exact = view_image(&engine, "/project/pixel.png").unwrap();
    assert_eq!(exact.bytes, png.len());
}
