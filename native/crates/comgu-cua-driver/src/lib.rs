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
//! PNG/base64 encoding, sessions and snapshot tokens live here. Platform
//! primitives live behind `platform::Platform` in `cfg(target_os)` modules.

pub mod geometry;
pub mod linux_guard;
pub mod payload;
pub mod platform;
pub mod win_plan;
pub mod x11_text_plan;

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use geometry::CaptureGeometry;
use payload::{
    Action, ClickPosition, CoordinateSpace, DEFAULT_MAX_WIDTH, DeliveryMode,
    MAX_CLIPBOARD_READ_CHARS, Target,
};
use platform::{ElementInfo, Platform, RawCapture, WindowStateQuery};

/// Maximum base64 payload accepted for one capture so a result frame stays
/// below the adapter's 8 MiB frame bound.
pub const MAX_CAPTURE_BASE64: usize = 5_500_000;
const MAX_SNAPSHOTS: usize = 16;
const MAX_SESSIONS: usize = 64;
const SESSION_IDLE_SECONDS: u64 = 120;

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

struct CaptureResult {
    image_base64: String,
    width: u32,
    height: u32,
    scale: f64,
    frame_id: u64,
    origin_x: i32,
    origin_y: i32,
    source_width: u32,
    source_height: u32,
}

fn capture_json(capture: CaptureResult) -> Value {
    json!({
        "image_base64": capture.image_base64,
        "mime": "image/png",
        "width": capture.width,
        "height": capture.height,
        "scale": capture.scale,
        "frame_id": capture.frame_id,
        "origin": {"x": capture.origin_x, "y": capture.origin_y},
        "source_width": capture.source_width,
        "source_height": capture.source_height,
        "coordinate_space": {"width": capture.width, "height": capture.height},
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum TargetKey {
    Desktop,
    Window(u64),
}

impl TargetKey {
    fn for_target(target: &Target) -> Self {
        match target {
            Target::Desktop => Self::Desktop,
            Target::Window { window_id, .. } => Self::Window(*window_id),
        }
    }
}

#[derive(Default)]
struct CaptureStore {
    captures: HashMap<(String, TargetKey), CaptureGeometry>,
}

impl CaptureStore {
    fn record(&mut self, session: Option<&str>, target: &Target, geometry: CaptureGeometry) {
        self.captures.insert(
            (
                session.unwrap_or("").to_string(),
                TargetKey::for_target(target),
            ),
            geometry,
        );
    }

    fn lookup(&self, session: Option<&str>, target: &Target) -> Option<CaptureGeometry> {
        self.captures
            .get(&(
                session.unwrap_or("").to_string(),
                TargetKey::for_target(target),
            ))
            .copied()
    }
}

struct SessionRecord {
    label: Option<String>,
    active: bool,
    last_used: Instant,
}

#[derive(Default)]
struct SessionStore {
    sessions: HashMap<String, SessionRecord>,
}

impl SessionStore {
    fn key(label: Option<&str>) -> String {
        label.unwrap_or("").to_string()
    }

    fn ensure_active(&mut self, label: Option<&str>) -> Result<(), DriverError> {
        let key = Self::key(label);
        if let Some(record) = self.sessions.get_mut(&key) {
            if !record.active {
                return Err(DriverError::rejected(
                    "SESSION_ENDED",
                    "the session has ended",
                ));
            }
            record.last_used = Instant::now();
            return Ok(());
        }
        if self.sessions.len() > MAX_SESSIONS {
            return Err(DriverError::rejected(
                "SESSION_LIMIT",
                "too many sessions are active",
            ));
        }
        self.sessions.insert(
            key,
            SessionRecord {
                label: label.map(str::to_string),
                active: true,
                last_used: Instant::now(),
            },
        );
        Ok(())
    }

    fn session_json(record: &SessionRecord) -> Value {
        let idle = record.last_used.elapsed().as_secs();
        json!({
            "session": record.label,
            "implicit": record.label.is_none(),
            "state": if record.active { "active" } else { "ended" },
            "cursor_visible": false,
            "recording_active": false,
            "idle_seconds": idle,
            "expires_in_seconds": SESSION_IDLE_SECONDS.saturating_sub(idle),
        })
    }

    fn start(&mut self, label: Option<&str>) -> Result<Value, DriverError> {
        let key = Self::key(label);
        let revived = if let Some(record) = self.sessions.get_mut(&key) {
            let was_ended = !record.active;
            record.active = true;
            record.last_used = Instant::now();
            was_ended
        } else {
            if self.sessions.len() > MAX_SESSIONS {
                return Err(DriverError::rejected(
                    "SESSION_LIMIT",
                    "too many sessions are active",
                ));
            }
            self.sessions.insert(
                key.clone(),
                SessionRecord {
                    label: label.map(str::to_string),
                    active: true,
                    last_used: Instant::now(),
                },
            );
            false
        };
        let record = self
            .sessions
            .get(&key)
            .ok_or_else(|| DriverError::rejected("SESSION_NOT_FOUND", "session not found"))?;
        let mut value = Self::session_json(record);
        value["active"] = json!(true);
        value["revived"] = json!(revived);
        Ok(value)
    }

    fn get(&self, label: Option<&str>) -> Result<Value, DriverError> {
        let key = Self::key(label);
        let record = self
            .sessions
            .get(&key)
            .ok_or_else(|| DriverError::rejected("SESSION_NOT_FOUND", "session not found"))?;
        Ok(Self::session_json(record))
    }

    fn list(&self) -> Value {
        let mut keys: Vec<&String> = self.sessions.keys().collect();
        keys.sort();
        let sessions: Vec<Value> = keys
            .into_iter()
            .filter_map(|key| self.sessions.get(key))
            .map(Self::session_json)
            .collect();
        json!({"sessions": sessions, "next_cursor": null})
    }

    fn end(&mut self, label: Option<&str>) -> Result<Value, DriverError> {
        let key = Self::key(label);
        let record = self
            .sessions
            .get_mut(&key)
            .ok_or_else(|| DriverError::rejected("SESSION_NOT_FOUND", "session not found"))?;
        record.active = false;
        record.last_used = Instant::now();
        Ok(json!({
            "session": record.label.clone().unwrap_or_else(|| "implicit".to_string()),
            "active": false,
        }))
    }
}

struct Snapshot {
    id: u32,
    window_id: u64,
    pid: Option<u32>,
    frames: Vec<Option<(f64, f64, f64, f64)>>,
}

#[derive(Default)]
struct SnapshotStore {
    snapshots: VecDeque<Snapshot>,
    next_id: u32,
}

impl SnapshotStore {
    fn store(
        &mut self,
        window_id: u64,
        pid: Option<u32>,
        elements: &[ElementInfo],
    ) -> (String, Vec<String>) {
        let id = if self.next_id == 0 { 1 } else { self.next_id };
        self.next_id = id.wrapping_add(1);
        if self.next_id == 0 {
            self.next_id = 1;
        }
        let snapshot_id = format!("s{id:08x}");
        let frames = elements.iter().map(|element| element.frame).collect();
        self.snapshots.push_back(Snapshot {
            id,
            window_id,
            pid,
            frames,
        });
        while self.snapshots.len() > MAX_SNAPSHOTS {
            self.snapshots.pop_front();
        }
        let tokens = (0..elements.len())
            .map(|index| format!("{snapshot_id}:{index}"))
            .collect();
        (snapshot_id, tokens)
    }

    fn resolve(&self, token: &str) -> Result<(u64, Option<u32>, f64, f64), DriverError> {
        let stale = || {
            DriverError::rejected(
                "STALE_ELEMENT_TOKEN",
                "the element token is no longer part of a retained snapshot",
            )
        };
        let (snapshot_part, index_part) = token.split_once(':').ok_or_else(stale)?;
        let hex = snapshot_part.strip_prefix('s').ok_or_else(stale)?;
        let id = u32::from_str_radix(hex, 16).map_err(|_| stale())?;
        let index: usize = index_part.parse().map_err(|_| stale())?;
        let snapshot = self
            .snapshots
            .iter()
            .find(|snapshot| snapshot.id == id)
            .ok_or_else(stale)?;
        let frame = snapshot
            .frames
            .get(index)
            .copied()
            .flatten()
            .ok_or_else(stale)?;
        Ok((
            snapshot.window_id,
            snapshot.pid,
            frame.0 + frame.2 / 2.0,
            frame.1 + frame.3 / 2.0,
        ))
    }
}

/// Driver runtime shared by the stdio loop and the job worker.
pub struct Runtime {
    platform: Box<dyn Platform>,
    sessions: Mutex<SessionStore>,
    snapshots: Mutex<SnapshotStore>,
    captures: Mutex<CaptureStore>,
    next_frame: AtomicU64,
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
            platform: platform::current(),
            sessions: Mutex::new(SessionStore::default()),
            snapshots: Mutex::new(SnapshotStore::default()),
            captures: Mutex::new(CaptureStore::default()),
            next_frame: AtomicU64::new(0),
        }
    }

    /// Executes one `execute` frame and returns its settled result.
    pub fn execute(&self, op: &str, payload: Value, cancel: &AtomicBool) -> JobOutcome {
        match self.execute_inner(op, payload, cancel) {
            Ok(value) => JobOutcome::success(value),
            Err(error) => JobOutcome::from_error(error),
        }
    }

    fn finalize_capture(
        &self,
        raw: RawCapture,
        max_width: Option<u32>,
        max_image_dimension: Option<u32>,
    ) -> Result<CaptureResult, DriverError> {
        let expected = (raw.width as usize)
            .checked_mul(raw.height as usize)
            .and_then(|pixels| pixels.checked_mul(4));
        if raw.width == 0 || raw.height == 0 || expected != Some(raw.rgba.len()) {
            return Err(DriverError::rejected(
                "CAPTURE_FAILED",
                "captured pixel buffer has an invalid size",
            ));
        }
        let (sw, sh) = (raw.width, raw.height);
        let (mut dw, mut dh) = (sw, sh);
        if let Some(limit) = max_width {
            if sw > limit {
                dw = limit;
                dh = ((f64::from(sh) * f64::from(limit) / f64::from(sw)).round() as u32).max(1);
            }
        } else if let Some(dimension) = max_image_dimension {
            let cap = if dimension == 0 {
                payload::MAX_IMAGE_WIDTH
            } else {
                dimension.min(payload::MAX_IMAGE_WIDTH)
            };
            let long_edge = sw.max(sh);
            if long_edge > cap {
                let ratio = f64::from(cap) / f64::from(long_edge);
                dw = ((f64::from(sw) * ratio).round() as u32).max(1);
                dh = ((f64::from(sh) * ratio).round() as u32).max(1);
            }
        }
        let scale = f64::from(dw) / f64::from(sw);
        let scaled = scale_rgba(&raw.rgba, sw, sh, dw, dh);
        let png = encode_png(&scaled, dw, dh)?;
        let image_base64 = base64_encode(&png);
        if image_base64.len() > MAX_CAPTURE_BASE64 {
            return Err(DriverError::rejected(
                "CAPTURE_TOO_LARGE",
                "encoded capture exceeds the frame bound; lower max_width",
            ));
        }
        let frame_id = self.next_frame.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(CaptureResult {
            image_base64,
            width: dw,
            height: dh,
            scale,
            frame_id,
            origin_x: raw.origin_x,
            origin_y: raw.origin_y,
            source_width: sw,
            source_height: sh,
        })
    }

    fn record_capture(
        &self,
        session: Option<&str>,
        target: &Target,
        capture: &CaptureResult,
    ) -> Result<(), DriverError> {
        self.captures
            .lock()
            .map_err(|_| DriverError::rejected("INTERNAL", "capture state is unavailable"))?
            .record(
                session,
                target,
                CaptureGeometry {
                    origin_x: capture.origin_x,
                    origin_y: capture.origin_y,
                    source_width: capture.source_width,
                    source_height: capture.source_height,
                },
            );
        Ok(())
    }

    fn map_coordinate_space(
        &self,
        session: Option<&str>,
        target: &Target,
        space: CoordinateSpace,
        x: f64,
        y: f64,
    ) -> Result<(f64, f64), DriverError> {
        let geometry = self
            .captures
            .lock()
            .map_err(|_| DriverError::rejected("INTERNAL", "capture state is unavailable"))?
            .lookup(session, target)
            .ok_or_else(|| {
                DriverError::rejected(
                    "SCREENSHOT_CONTEXT_MISSING",
                    "coordinate_space requires a prior screenshot of the target in this session",
                )
            })?;
        Ok(geometry.map_point(matches!(target, Target::Desktop), x, y, space))
    }

    fn execute_inner(
        &self,
        op: &str,
        payload: Value,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
        let action = payload::parse_action(op, &payload)?;
        match &action {
            Action::StartSession(request) => {
                return self
                    .sessions
                    .lock()
                    .map_err(|_| DriverError::rejected("INTERNAL", "session state is unavailable"))?
                    .start(request.session.as_deref());
            }
            Action::GetSession(request) => {
                return self
                    .sessions
                    .lock()
                    .map_err(|_| DriverError::rejected("INTERNAL", "session state is unavailable"))?
                    .get(request.session.as_deref());
            }
            Action::ListSessions => {
                return Ok(self
                    .sessions
                    .lock()
                    .map_err(|_| DriverError::rejected("INTERNAL", "session state is unavailable"))?
                    .list());
            }
            Action::EndSession(request) => {
                return self
                    .sessions
                    .lock()
                    .map_err(|_| DriverError::rejected("INTERNAL", "session state is unavailable"))?
                    .end(request.session.as_deref());
            }
            _ => {}
        }
        {
            let mut sessions = self
                .sessions
                .lock()
                .map_err(|_| DriverError::rejected("INTERNAL", "session state is unavailable"))?;
            sessions.ensure_active(action.session())?;
        }
        match action {
            Action::Screenshot(request) => {
                let raw = self.platform.screenshot(
                    &request.target,
                    request.max_image_dimension,
                    cancel,
                )?;
                let (max_width, max_dimension) = if request.max_width.is_some() {
                    (request.max_width, None)
                } else if request.max_image_dimension.is_some() {
                    (None, request.max_image_dimension)
                } else {
                    (Some(DEFAULT_MAX_WIDTH), None)
                };
                let capture = self.finalize_capture(raw, max_width, max_dimension)?;
                self.record_capture(request.session.as_deref(), &request.target, &capture)?;
                Ok(capture_json(capture))
            }
            Action::ListWindows(request) => {
                let windows = self
                    .platform
                    .list_windows(request.pid, request.on_screen_only)?;
                let truncated = windows.len() >= 512;
                let items: Vec<Value> = windows
                    .into_iter()
                    .map(|window| {
                        json!({
                            "id": window.window_id,
                            "window_id": window.window_id,
                            "pid": window.pid,
                            "app_name": window.app_name,
                            "title": window.title,
                            "class": window.class,
                            "rect": {
                                "x": window.x,
                                "y": window.y,
                                "width": window.width,
                                "height": window.height,
                            },
                            "bounds": {
                                "x": window.x,
                                "y": window.y,
                                "width": window.width,
                                "height": window.height,
                            },
                            "is_on_screen": window.is_on_screen,
                            "minimized": window.minimized,
                            "foreground": window.foreground,
                            "z_index": window.z_index,
                        })
                    })
                    .collect();
                Ok(json!({"windows": items, "truncated": truncated}))
            }
            Action::ListApps { .. } => {
                let apps = self.platform.list_apps()?;
                let items: Vec<Value> = apps
                    .into_iter()
                    .map(|app| {
                        json!({
                            "pid": app.pid,
                            "name": app.name,
                            "running": app.running,
                            "active": app.active,
                            "launch_path": app.launch_path,
                        })
                    })
                    .collect();
                Ok(json!({"apps": items}))
            }
            Action::GetWindowState(request) => {
                let query = WindowStateQuery {
                    pid: request.pid,
                    window_id: request.window_id,
                    query: request.query.clone(),
                    include_accessibility_tree: request.include_accessibility_tree,
                    include_screenshot: request.include_screenshot,
                    max_elements: request.max_elements,
                    max_depth: request.max_depth,
                    max_image_dimension: request.max_image_dimension,
                    timeout_ms: request.timeout_ms,
                };
                let state = self.platform.get_window_state(&query, cancel)?;
                let (snapshot_id, tokens) = self
                    .snapshots
                    .lock()
                    .map_err(|_| {
                        DriverError::rejected("INTERNAL", "snapshot state is unavailable")
                    })?
                    .store(state.window_id, state.pid, &state.elements);
                let elements: Vec<Value> = state
                    .elements
                    .iter()
                    .zip(tokens)
                    .enumerate()
                    .map(|(index, (element, token))| {
                        let mut value = json!({
                            "element_index": index,
                            "role": element.role,
                            "depth": element.depth,
                            "element_token": token,
                            "label": element.label,
                            "value": element.value,
                            "enabled": element.enabled,
                            "selected": element.selected,
                            "is_password": element.is_password,
                            "actions": element.actions,
                            "parent_index": element.parent_index,
                            "frame": element.frame.map(|(x, y, w, h)| {
                                json!({"x": x, "y": y, "w": w, "h": h})
                            }),
                        });
                        if let Some(automation_id) = &element.automation_id {
                            value["automation_id"] = json!(automation_id);
                        }
                        value
                    })
                    .collect();
                let mut out = json!({
                    "pid": state.pid,
                    "window_id": state.window_id,
                    "app_name": state.app_name,
                    "window_title": state.window_title,
                    "window_bounds": {
                        "x": state.bounds.0,
                        "y": state.bounds.1,
                        "width": state.bounds.2,
                        "height": state.bounds.3,
                    },
                    "snapshot_id": snapshot_id,
                    "elements": elements,
                    "element_count": elements.len(),
                    "returned_element_count": elements.len(),
                    "elements_complete": state.elements_complete,
                    "truncated": state.truncated,
                    "degraded": state.degraded,
                });
                if let Some(reason) = state.truncation_reason {
                    out["truncation_reason"] = json!(reason);
                }
                if let Some(reason) = state.degraded_reason {
                    out["degraded_reason"] = json!(reason);
                }
                if let Some(raw) = state.screenshot {
                    let dimension = request.max_image_dimension.unwrap_or(DEFAULT_MAX_WIDTH);
                    let capture = self.finalize_capture(raw, None, Some(dimension))?;
                    let target = Target::Window {
                        window_id: request.window_id,
                        pid: request.pid,
                    };
                    self.record_capture(request.session.as_deref(), &target, &capture)?;
                    out["screenshot"] = capture_json(capture);
                }
                Ok(out)
            }
            Action::GetDesktopState(request) => {
                let state = self
                    .platform
                    .get_desktop_state(request.max_image_dimension, cancel)?;
                let dimension = request.max_image_dimension.unwrap_or(DEFAULT_MAX_WIDTH);
                let capture = self.finalize_capture(state.capture, None, Some(dimension))?;
                self.record_capture(request.session.as_deref(), &Target::Desktop, &capture)?;
                Ok(json!({
                    "platform": std::env::consts::OS,
                    "display": "primary",
                    "screenshot_width": capture.width,
                    "screenshot_height": capture.height,
                    "screen_width": state.screen_width,
                    "screen_height": state.screen_height,
                    "scale_factor": state.scale_factor,
                    "screenshot_mime_type": "image/png",
                    "image_base64": capture.image_base64,
                    "frame_id": capture.frame_id,
                    "scale": capture.scale,
                    "origin": {"x": capture.origin_x, "y": capture.origin_y},
                    "source_width": capture.source_width,
                    "source_height": capture.source_height,
                    "coordinate_space": {"width": capture.width, "height": capture.height},
                }))
            }
            Action::GetScreenSize { .. } => {
                let size = self.platform.get_screen_size()?;
                Ok(json!({
                    "width": size.width,
                    "height": size.height,
                    "scale_factor": size.scale_factor,
                    "virtual": {
                        "x": size.virtual_x,
                        "y": size.virtual_y,
                        "width": size.virtual_width,
                        "height": size.virtual_height,
                    },
                }))
            }
            Action::GetCursorPosition { .. } => {
                let position = self.platform.get_cursor_position()?;
                Ok(json!({
                    "x": position.x,
                    "y": position.y,
                    "available": true,
                }))
            }
            Action::MoveCursor(mut request) => {
                if let Some(space) = request.coordinate_space {
                    let (x, y) = self.map_coordinate_space(
                        request.session.as_deref(),
                        &request.target,
                        space,
                        request.x,
                        request.y,
                    )?;
                    request.x = x;
                    request.y = y;
                }
                self.platform.move_cursor(&request)
            }
            Action::SetWindowFrame(request) => self.platform.set_window_frame(&request),
            Action::InvokeMenu(request) => self.platform.invoke_menu(&request),
            Action::Click(mut request) => {
                if let Some(space) = request.coordinate_space {
                    if let ClickPosition::Point { x, y } = request.position {
                        let (mapped_x, mapped_y) = self.map_coordinate_space(
                            request.session.as_deref(),
                            &request.target,
                            space,
                            x,
                            y,
                        )?;
                        request.position = ClickPosition::Point {
                            x: mapped_x,
                            y: mapped_y,
                        };
                    }
                }
                if let ClickPosition::ElementToken(token) = &request.position {
                    let (window_id, pid, x, y) = self
                        .snapshots
                        .lock()
                        .map_err(|_| {
                            DriverError::rejected("INTERNAL", "snapshot state is unavailable")
                        })?
                        .resolve(token)?;
                    request.target = Target::Window { window_id, pid };
                    request.position = ClickPosition::Point { x, y };
                    request.delivery_mode = DeliveryMode::Foreground;
                }
                self.platform.click(&request)
            }
            Action::Drag(mut request) => {
                if let Some(space) = request.coordinate_space {
                    for point in &mut request.points {
                        let (x, y) = self.map_coordinate_space(
                            request.session.as_deref(),
                            &request.target,
                            space,
                            point.x,
                            point.y,
                        )?;
                        point.x = x;
                        point.y = y;
                    }
                }
                self.platform.drag(&request, cancel)
            }
            Action::Scroll(mut request) => {
                if let Some(space) = request.coordinate_space {
                    let (x, y) = self.map_coordinate_space(
                        request.session.as_deref(),
                        &request.target,
                        space,
                        request.x,
                        request.y,
                    )?;
                    request.x = x;
                    request.y = y;
                }
                self.platform.scroll(&request)
            }
            Action::TypeText(request) => self.platform.type_text(&request, cancel),
            Action::PressKey(request) => self.platform.press_key(&request),
            Action::Hotkey(request) => self.platform.hotkey(&request),
            Action::FocusWindow(request) => self.platform.focus_window(request.window_id),
            Action::Wait(request) => {
                let deadline = Instant::now() + Duration::from_millis(request.ms);
                loop {
                    if cancel.load(Ordering::SeqCst) {
                        return Err(DriverError::cancelled());
                    }
                    let now = Instant::now();
                    if now >= deadline {
                        break;
                    }
                    std::thread::sleep((deadline - now).min(Duration::from_millis(10)));
                }
                Ok(json!({"waited_ms": request.ms}))
            }
            Action::ClipboardRead(_) => {
                let text = self.platform.clipboard_read(MAX_CLIPBOARD_READ_CHARS)?;
                Ok(json!({
                    "text": text,
                    "types": ["text"],
                    "supported": true,
                    "privacy_sensitive": true,
                    "content_redacted_from_telemetry": true,
                }))
            }
            Action::ClipboardWrite(request) => {
                self.platform.clipboard_write(&request.text)?;
                Ok(json!({
                    "ok": true,
                    "supported": true,
                    "written_type": "text",
                    "types": ["text"],
                    "privacy_sensitive": true,
                    "content_redacted_from_telemetry": true,
                }))
            }
            Action::StartSession(_)
            | Action::GetSession(_)
            | Action::ListSessions
            | Action::EndSession(_) => unreachable!("session actions are handled above"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn capture_store_maps_coordinate_space_per_session_and_target() {
        let mut store = CaptureStore::default();
        let geometry = CaptureGeometry {
            origin_x: 100,
            origin_y: 50,
            source_width: 800,
            source_height: 600,
        };
        store.record(
            Some("run-1"),
            &Target::Window {
                window_id: 7,
                pid: None,
            },
            geometry,
        );
        let space = CoordinateSpace {
            width: 400.0,
            height: 300.0,
        };
        let found = store
            .lookup(
                Some("run-1"),
                &Target::Window {
                    window_id: 7,
                    pid: Some(9),
                },
            )
            .expect("window capture recorded");
        assert_eq!(found.map_point(false, 100.0, 50.0, space), (200.0, 100.0));
        assert_eq!(found.map_point(true, 100.0, 50.0, space), (300.0, 150.0));
        assert!(
            store
                .lookup(
                    None,
                    &Target::Window {
                        window_id: 7,
                        pid: None,
                    },
                )
                .is_none()
        );
        assert!(store.lookup(Some("run-1"), &Target::Desktop).is_none());
    }

    #[test]
    fn snapshot_tokens_resolve_and_expire() {
        let mut store = SnapshotStore::default();
        let elements = vec![ElementInfo {
            role: "button".to_string(),
            depth: 1,
            automation_id: None,
            label: None,
            value: None,
            enabled: Some(true),
            selected: None,
            is_password: None,
            actions: None,
            parent_index: None,
            frame: Some((10.0, 20.0, 30.0, 40.0)),
        }];
        let (snapshot_id, tokens) = store.store(7, Some(9), &elements);
        assert_eq!(snapshot_id, "s00000001");
        assert_eq!(tokens, vec!["s00000001:0".to_string()]);
        let (window_id, pid, x, y) = store.resolve("s00000001:0").unwrap();
        assert_eq!((window_id, pid), (7, Some(9)));
        assert_eq!((x, y), (25.0, 40.0));
        assert_eq!(
            store.resolve("s00000001:1").unwrap_err().code,
            "STALE_ELEMENT_TOKEN"
        );
        assert_eq!(
            store.resolve("bogus").unwrap_err().code,
            "STALE_ELEMENT_TOKEN"
        );
        for _ in 0..20 {
            let _ = store.store(7, Some(9), &elements);
        }
        assert_eq!(
            store.resolve("s00000001:0").unwrap_err().code,
            "STALE_ELEMENT_TOKEN"
        );
    }
}
