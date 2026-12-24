#![deny(unsafe_code)]

//! Owned Computer Use driver for ComGu v5.
//!
//! This crate builds the optional `comgu-cua-driver` sidecar binary that
//! speaks protocol version 1 over private stdio pipes to
//! `comgu-cua-adapter`. It is intentionally small and owned: no network,
//! telemetry, update service, HTTP server, shell helper or Node. The adapter remains
//! the integration layer (lazy start, authorization, grants, lifecycle,
//! health checks); the driver only executes the narrow operation allowlist
//! documented in `README.md`.
//!
//! Shared protocol handling, strict payload validation, capture scaling and
//! PNG/base64 encoding live here and in `payload.rs`; the shared action-level
//! validation and dispatch live in `ops.rs` over the six `platform::Platform`
//! primitives implemented by each `cfg(target_os)` backend.

pub mod geometry;
pub mod linux_guard;
pub mod ops;
pub mod payload;
pub mod platform;
pub mod win_plan;
pub mod x11_text_plan;

use std::sync::atomic::AtomicBool;

use serde_json::Value;

use ops::Ops;

/// Maximum base64 payload accepted for one capture so a result frame stays
/// below the adapter's 8 MiB frame bound.
pub const MAX_CAPTURE_BASE64: usize = 5_500_000;

/// A driver rejection or failure. `applied` is `false` only when the driver
/// can prove no side effect happened; the adapter treats anything else as an
/// unknown outcome and quarantines the driver.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverError {
    pub code: &'static str,
    pub message: String,
    pub applied: bool,
    pub cancelled: bool,
}

impl DriverError {
    #[must_use]
    pub fn rejected(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            applied: false,
            cancelled: false,
        }
    }

    #[must_use]
    pub fn applied(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            applied: true,
            cancelled: false,
        }
    }

    #[must_use]
    pub fn cancelled() -> Self {
        Self {
            code: "CANCELLED",
            message: "cancelled".to_string(),
            applied: false,
            cancelled: true,
        }
    }

    #[must_use]
    pub fn unsupported() -> Self {
        Self::rejected(
            "UNSUPPORTED_PLATFORM",
            "this operation is not implemented on this platform",
        )
    }
}

/// One settled job result in protocol terms.
#[derive(Clone, Debug, PartialEq)]
pub struct JobOutcome {
    pub ok: bool,
    pub applied: Option<bool>,
    pub cancelled: bool,
    pub code: Option<String>,
    pub error: Option<String>,
    pub payload: Option<Value>,
}

impl JobOutcome {
    #[must_use]
    pub fn success(payload: Value) -> Self {
        Self {
            ok: true,
            applied: Some(true),
            cancelled: false,
            code: None,
            error: None,
            payload: Some(payload),
        }
    }

    #[must_use]
    pub fn from_error(error: DriverError) -> Self {
        Self {
            ok: false,
            applied: Some(error.applied),
            cancelled: error.cancelled,
            code: Some(error.code.to_string()),
            error: Some(error.message),
            payload: None,
        }
    }
}

/// Standard base64 with padding. Kept local so the driver has no extra
/// dependency for one small encoder.
#[must_use]
pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = u32::from(chunk[0]);
        let second = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let third = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (first << 16) | (second << 8) | third;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Encodes RGBA pixels as a PNG.
pub fn encode_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, DriverError> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder
            .write_header()
            .map_err(|_| DriverError::rejected("PNG_ENCODE_FAILED", "could not encode PNG"))?;
        writer
            .write_image_data(rgba)
            .map_err(|_| DriverError::rejected("PNG_ENCODE_FAILED", "could not encode PNG"))?;
    }
    Ok(out)
}

/// Bilinear RGBA downscale. Returns a copy when the dimensions match.
#[must_use]
pub fn scale_rgba(source: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    if sw == dw && sh == dh {
        return source.to_vec();
    }
    let mut out = vec![0u8; (dw as usize) * (dh as usize) * 4];
    let swf = f64::from(sw);
    let shf = f64::from(sh);
    for dy in 0..dh {
        let sy = ((f64::from(dy) + 0.5) * shf / f64::from(dh) - 0.5).clamp(0.0, f64::from(sh - 1));
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = sy - f64::from(y0);
        for dx in 0..dw {
            let sx =
                ((f64::from(dx) + 0.5) * swf / f64::from(dw) - 0.5).clamp(0.0, f64::from(sw - 1));
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = sx - f64::from(x0);
            let index =
                |x: u32, y: u32| -> usize { ((y as usize) * (sw as usize) + (x as usize)) * 4 };
            let p00 = index(x0, y0);
            let p10 = index(x1, y0);
            let p01 = index(x0, y1);
            let p11 = index(x1, y1);
            let target = ((dy as usize) * (dw as usize) + (dx as usize)) * 4;
            for channel in 0..4 {
                let top = f64::from(source[p00 + channel]) * (1.0 - fx)
                    + f64::from(source[p10 + channel]) * fx;
                let bottom = f64::from(source[p01 + channel]) * (1.0 - fx)
                    + f64::from(source[p11 + channel]) * fx;
                out[target + channel] =
                    (top * (1.0 - fy) + bottom * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// Driver runtime shared by the stdio loop and the job worker.
pub struct Runtime {
    ops: Ops,
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

impl Runtime {
    #[must_use]
    pub fn new() -> Self {
        Self {
            ops: Ops::new(platform::current()),
        }
    }

    /// Executes one `execute` frame and returns its settled result.
    pub fn execute(&self, op: &str, payload: Value, cancel: &AtomicBool) -> JobOutcome {
        self.ops.execute(op, payload, cancel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(&[0xff, 0x00, 0xab]), "/wCr");
    }

    #[test]
    fn png_encoding_round_trips_dimensions() {
        let pixels = vec![10u8; 4 * 4 * 4];
        let png = encode_png(&pixels, 4, 4).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let decoder = png::Decoder::new(std::io::Cursor::new(&png));
        let reader = decoder.read_info().unwrap();
        assert_eq!(reader.info().width, 4);
        assert_eq!(reader.info().height, 4);
        assert_eq!(reader.info().color_type, png::ColorType::Rgba);
    }

    #[test]
    fn scaling_produces_expected_dimensions_and_average() {
        let source = vec![
            0, 0, 0, 255, 100, 100, 100, 255, 200, 200, 200, 255, 255, 255, 255, 255,
        ];
        let scaled = scale_rgba(&source, 2, 2, 1, 1);
        assert_eq!(scaled.len(), 4);
        assert!((scaled[0] as i32 - 139).abs() <= 2);
        let same = scale_rgba(&source, 2, 2, 2, 2);
        assert_eq!(same, source);
    }

    #[test]
    fn runtime_handles_wait_cancel_and_sessions_without_a_platform() {
        let runtime = Runtime::new();
        let cancel = AtomicBool::new(false);
        let outcome = runtime.execute("control", json!({"action": "wait", "ms": 0}), &cancel);
        assert!(outcome.ok);
        assert_eq!(outcome.applied, Some(true));

        let outcome = runtime.execute("control", json!({"action": "wait", "ms": 5000}), &cancel);
        assert!(outcome.ok);

        let cancel = AtomicBool::new(true);
        let outcome = runtime.execute("control", json!({"action": "wait", "ms": 5000}), &cancel);
        assert!(!outcome.ok);
        assert!(outcome.cancelled);
        assert_eq!(outcome.applied, Some(false));
        assert_eq!(outcome.code.as_deref(), Some("CANCELLED"));

        let outcome = runtime.execute("fly", json!({}), &cancel);
        assert!(!outcome.ok);
        assert_eq!(outcome.code.as_deref(), Some("INVALID_ARGUMENT"));
        assert_eq!(outcome.applied, Some(false));

        let cancel = AtomicBool::new(false);
        let started = runtime.execute(
            "observe",
            json!({"action": "start_session", "session": "run-1"}),
            &cancel,
        );
        assert!(started.ok);
        assert_eq!(started.payload.unwrap()["active"], json!(true));
        let got = runtime.execute(
            "observe",
            json!({"action": "get_session", "session": "run-1"}),
            &cancel,
        );
        assert!(got.ok);
        let listed = runtime.execute("observe", json!({"action": "list_sessions"}), &cancel);
        assert!(listed.ok);
        let ended = runtime.execute(
            "control",
            json!({"action": "end_session", "session": "run-1"}),
            &cancel,
        );
        assert!(ended.ok);
        assert_eq!(ended.payload.unwrap()["active"], json!(false));
        let after = runtime.execute(
            "control",
            json!({"action": "wait", "ms": 0, "session": "run-1"}),
            &cancel,
        );
        assert!(!after.ok);
        assert_eq!(after.code.as_deref(), Some("SESSION_ENDED"));
        let missing = runtime.execute(
            "observe",
            json!({"action": "get_session", "session": "missing"}),
            &cancel,
        );
        assert!(!missing.ok);
        assert_eq!(missing.code.as_deref(), Some("SESSION_NOT_FOUND"));
    }

    #[test]
    fn coordinate_space_requires_a_prior_capture_in_the_session() {
        let runtime = Runtime::new();
        let cancel = AtomicBool::new(false);
        let outcome = runtime.execute(
            "control",
            json!({
                "action": "click",
                "x": 10,
                "y": 20,
                "coordinate_space": {"width": 100, "height": 100}
            }),
            &cancel,
        );
        assert!(!outcome.ok);
        assert_eq!(outcome.code.as_deref(), Some("SCREENSHOT_CONTEXT_MISSING"));
        assert_eq!(outcome.applied, Some(false));
    }
}
