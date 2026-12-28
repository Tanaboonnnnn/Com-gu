//! Shared action-level validation and dispatch for the owned CUA driver.
//!
//! `Ops` is the deep module between the protocol `Runtime` and the six OS
//! primitives on [`Platform`]. It owns the action-level rules that must be
//! identical on every backend:
//!
//! - strict payload validation (`payload::parse_action`) before any platform
//!   call;
//! - session lifecycle and the active-session check for ordinary actions;
//! - coordinate-space mapping and element-token resolution against the last
//!   delivered capture and retained snapshot;
//! - capture finalization (bounds, bilinear scaling, PNG/base64 encoding and
//!   frame ids) and per-(session, target) capture geometry recording;
//! - cancel checkpoints for `wait` and pass-through cancellation for the
//!   capture and input primitives;
//! - `applied` semantics: validation and dispatch refusals are always
//!   `applied:false`; only an OS primitive can report `applied:true` when a
//!   side effect may have happened.
//!
//! The 18 protocol actions are implemented once here over the six primitives
//! (`capture`, `windows`, `apps`, `input`, `frame`, `clipboard`) that each OS
//! backend implements in `platform/`.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::geometry::CaptureGeometry;
use crate::payload::{
    self, Action, ClickPosition, ClickRequest, ClipboardReadRequest, ClipboardWriteRequest,
    CoordinateSpace, DEFAULT_MAX_WIDTH, DragRequest, FocusWindowRequest, GetDesktopStateRequest,
    GetWindowStateRequest, HotkeyRequest, InvokeMenuRequest, ListWindowsRequest,
    MAX_CLIPBOARD_READ_CHARS, MoveCursorRequest, PressKeyRequest, ScreenshotRequest, ScrollRequest,
    SetValueRequest, SetWindowFrameRequest, Target, TypeTextRequest, WaitRequest,
};
use crate::platform::{
    CaptureRequest, CaptureResponse, ClipboardRequest, ClipboardResponse, ElementInfo,
    FrameRequest, InputBatch, Platform, RawCapture, SetValueTarget, WindowStateQuery,
    WindowsRequest, WindowsResponse,
};
use crate::{DriverError, JobOutcome, MAX_CAPTURE_BASE64, base64_encode, encode_png, scale_rgba};

const MAX_SNAPSHOTS: usize = 16;
const MAX_SESSIONS: usize = 64;
const MAX_CAPTURES: usize = 256;
const SESSION_IDLE_SECONDS: u64 = 120;

fn unexpected_response() -> DriverError {
    DriverError::rejected(
        "INTERNAL",
        "platform primitive returned an unexpected response",
    )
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

struct CaptureEntry {
    order: u64,
    geometry: CaptureGeometry,
}

#[derive(Default)]
struct CaptureStore {
    captures: HashMap<(String, TargetKey), CaptureEntry>,
    next_order: u64,
}

impl CaptureStore {
    fn record(&mut self, session: Option<&str>, target: &Target, geometry: CaptureGeometry) {
        let key = (
            session.unwrap_or("").to_string(),
            TargetKey::for_target(target),
        );
        if !self.captures.contains_key(&key) && self.captures.len() >= MAX_CAPTURES {
            let oldest = self
                .captures
                .iter()
                .min_by_key(|(_, entry)| entry.order)
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                self.captures.remove(&oldest);
            }
        }
        let order = self.next_order;
        self.next_order = self.next_order.wrapping_add(1);
        self.captures.insert(key, CaptureEntry { order, geometry });
    }

    fn lookup(&self, session: Option<&str>, target: &Target) -> Option<CaptureGeometry> {
        self.captures
            .get(&(
                session.unwrap_or("").to_string(),
                TargetKey::for_target(target),
            ))
            .map(|entry| entry.geometry)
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
        if self.sessions.len() >= MAX_SESSIONS {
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
            if self.sessions.len() >= MAX_SESSIONS {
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

#[derive(Debug)]
struct ResolvedElement {
    window_id: u64,
    pid: Option<u32>,
    x: f64,
    y: f64,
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

    fn resolve(&self, token: &str) -> Result<ResolvedElement, DriverError> {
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
        Ok(ResolvedElement {
            window_id: snapshot.window_id,
            pid: snapshot.pid,
            x: frame.0 + frame.2 / 2.0,
            y: frame.1 + frame.3 / 2.0,
        })
    }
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

/// Shared action-level runtime over the six platform primitives.
pub struct Ops {
    platform: Box<dyn Platform>,
    sessions: Mutex<SessionStore>,
    snapshots: Mutex<SnapshotStore>,
    captures: Mutex<CaptureStore>,
    next_frame: AtomicU64,
}

impl Ops {
    #[must_use]
    pub fn new(platform: Box<dyn Platform>) -> Self {
        Self {
            platform,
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

    fn execute_inner(
        &self,
        op: &str,
        payload: Value,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
        let action = payload::parse_action(op, &payload)?;
        self.execute_action(action, cancel)
    }

    /// Executes one parsed action with the shared session, target and
    /// `applied` rules, dispatching to the six platform primitives.
    pub fn execute_action(
        &self,
        action: Action,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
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
            Action::Screenshot(request) => self.screenshot(request, cancel),
            Action::ListWindows(request) => self.list_windows(request, cancel),
            Action::ListApps { .. } => self.list_apps(),
            Action::GetWindowState(request) => self.get_window_state(request, cancel),
            Action::GetDesktopState(request) => self.get_desktop_state(request, cancel),
            Action::GetScreenSize { .. } => self.get_screen_size(cancel),
            Action::GetCursorPosition { .. } => self.get_cursor_position(cancel),
            Action::MoveCursor(request) => self.move_cursor(request, cancel),
            Action::SetWindowFrame(request) => self.set_window_frame(request),
            Action::InvokeMenu(request) => self.invoke_menu(request, cancel),
            Action::Click(request) => self.click(request, cancel),
            Action::Drag(request) => self.drag(request, cancel),
            Action::Scroll(request) => self.scroll(request, cancel),
            Action::TypeText(request) => self.type_text(request, cancel),
            Action::SetValue(request) => self.set_value(request, cancel),
            Action::PressKey(request) => self.press_key(request, cancel),
            Action::Hotkey(request) => self.hotkey(request, cancel),
            Action::FocusWindow(request) => self.focus_window(request),
            Action::Wait(request) => self.wait(request, cancel),
            Action::ClipboardRead(request) => self.clipboard_read(request),
            Action::ClipboardWrite(request) => self.clipboard_write(request),
            Action::StartSession(_)
            | Action::GetSession(_)
            | Action::ListSessions
            | Action::EndSession(_) => unreachable!("session actions are handled above"),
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

    fn screenshot(
        &self,
        request: ScreenshotRequest,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
        let raw = match self.platform.capture(
            &CaptureRequest::Screenshot {
                target: request.target.clone(),
            },
            cancel,
        )? {
            CaptureResponse::Screenshot(raw) => raw,
            CaptureResponse::DesktopState(_) => return Err(unexpected_response()),
        };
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

    fn list_windows(
        &self,
        request: ListWindowsRequest,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
        let windows = match self.platform.windows(
            &WindowsRequest::List {
                pid: request.pid,
                on_screen_only: request.on_screen_only,
            },
            cancel,
        )? {
            WindowsResponse::List(windows) => windows,
            _ => return Err(unexpected_response()),
        };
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

    fn list_apps(&self) -> Result<Value, DriverError> {
        let apps = self.platform.apps()?;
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

    fn get_window_state(
        &self,
        request: GetWindowStateRequest,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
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
        let state = match self
            .platform
            .windows(&WindowsRequest::State(query), cancel)?
        {
            WindowsResponse::State(state) => state,
            _ => return Err(unexpected_response()),
        };
        let (snapshot_id, tokens) = self
            .snapshots
            .lock()
            .map_err(|_| DriverError::rejected("INTERNAL", "snapshot state is unavailable"))?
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

    fn get_desktop_state(
        &self,
        request: GetDesktopStateRequest,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
        let state = match self
            .platform
            .capture(&CaptureRequest::DesktopState, cancel)?
        {
            CaptureResponse::DesktopState(state) => state,
            CaptureResponse::Screenshot(_) => return Err(unexpected_response()),
        };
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

    fn get_screen_size(&self, cancel: &AtomicBool) -> Result<Value, DriverError> {
        let size = match self.platform.windows(&WindowsRequest::ScreenSize, cancel)? {
            WindowsResponse::ScreenSize(size) => size,
            _ => return Err(unexpected_response()),
        };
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

    fn get_cursor_position(&self, cancel: &AtomicBool) -> Result<Value, DriverError> {
        let position = match self
            .platform
            .windows(&WindowsRequest::CursorPosition, cancel)?
        {
            WindowsResponse::CursorPosition(position) => position,
            _ => return Err(unexpected_response()),
        };
        Ok(json!({
            "x": position.x,
            "y": position.y,
            "available": true,
        }))
    }

    fn move_cursor(
        &self,
        mut request: MoveCursorRequest,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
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
        self.platform
            .input(&InputBatch::MoveCursor(request), cancel)
    }

    fn set_window_frame(&self, request: SetWindowFrameRequest) -> Result<Value, DriverError> {
        self.platform.frame(&FrameRequest::SetWindowFrame(request))
    }

    fn invoke_menu(
        &self,
        request: InvokeMenuRequest,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
        self.platform
            .input(&InputBatch::InvokeMenu(request), cancel)
    }

    fn click(&self, mut request: ClickRequest, cancel: &AtomicBool) -> Result<Value, DriverError> {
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
            let element = self
                .snapshots
                .lock()
                .map_err(|_| DriverError::rejected("INTERNAL", "snapshot state is unavailable"))?
                .resolve(token)?;
            request.target = Target::Window {
                window_id: element.window_id,
                pid: element.pid,
            };
            request.position = ClickPosition::Point {
                x: element.x,
                y: element.y,
            };
            request.from_element = true;
        }
        self.platform.input(&InputBatch::Click(request), cancel)
    }

    fn drag(&self, mut request: DragRequest, cancel: &AtomicBool) -> Result<Value, DriverError> {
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
        self.platform.input(&InputBatch::Drag(request), cancel)
    }

    fn scroll(
        &self,
        mut request: ScrollRequest,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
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
        self.platform.input(&InputBatch::Scroll(request), cancel)
    }

    fn type_text(
        &self,
        request: TypeTextRequest,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
        self.platform.input(&InputBatch::TypeText(request), cancel)
    }

    fn set_value(
        &self,
        request: SetValueRequest,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
        let element = self
            .snapshots
            .lock()
            .map_err(|_| DriverError::rejected("INTERNAL", "snapshot state is unavailable"))?
            .resolve(&request.element_token)?;
        self.platform.input(
            &InputBatch::SetValue(SetValueTarget {
                window_id: element.window_id,
                pid: element.pid,
                x: element.x,
                y: element.y,
                text: request.text,
            }),
            cancel,
        )
    }

    fn press_key(
        &self,
        request: PressKeyRequest,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
        self.platform.input(&InputBatch::PressKey(request), cancel)
    }

    fn hotkey(&self, request: HotkeyRequest, cancel: &AtomicBool) -> Result<Value, DriverError> {
        self.platform.input(&InputBatch::Hotkey(request), cancel)
    }

    fn focus_window(&self, request: FocusWindowRequest) -> Result<Value, DriverError> {
        self.platform.frame(&FrameRequest::FocusWindow {
            window_id: request.window_id,
        })
    }

    fn wait(&self, request: WaitRequest, cancel: &AtomicBool) -> Result<Value, DriverError> {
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

    fn clipboard_read(&self, _request: ClipboardReadRequest) -> Result<Value, DriverError> {
        let text = match self.platform.clipboard(&ClipboardRequest::Read {
            limit_chars: MAX_CLIPBOARD_READ_CHARS,
        })? {
            ClipboardResponse::Text(text) => text,
            ClipboardResponse::Written => return Err(unexpected_response()),
        };
        Ok(json!({
            "text": text,
            "types": ["text"],
            "supported": true,
            "privacy_sensitive": true,
            "content_redacted_from_telemetry": true,
        }))
    }

    fn clipboard_write(&self, request: ClipboardWriteRequest) -> Result<Value, DriverError> {
        match self
            .platform
            .clipboard(&ClipboardRequest::Write { text: request.text })?
        {
            ClipboardResponse::Written => {}
            ClipboardResponse::Text(_) => return Err(unexpected_response()),
        }
        Ok(json!({
            "ok": true,
            "supported": true,
            "written_type": "text",
            "types": ["text"],
            "privacy_sensitive": true,
            "content_redacted_from_telemetry": true,
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::payload::DeliveryMode;
    use crate::platform::{AppInfo, CursorPosition, DesktopState, ScreenSize, WindowState};

    #[derive(Default)]
    struct FakeState {
        calls: Mutex<Vec<String>>,
        failure: Mutex<Option<DriverError>>,
        last_input: Mutex<Option<InputBatch>>,
        window_state: Mutex<Option<WindowState>>,
    }

    struct FakePlatform {
        state: Arc<FakeState>,
    }

    impl FakePlatform {
        fn new() -> (Self, Arc<FakeState>) {
            let state = Arc::new(FakeState::default());
            (
                Self {
                    state: Arc::clone(&state),
                },
                state,
            )
        }
    }

    impl FakePlatform {
        fn record(&self, call: &str) -> Result<(), DriverError> {
            self.state.calls.lock().unwrap().push(call.to_string());
            if let Some(error) = self.state.failure.lock().unwrap().take() {
                return Err(error);
            }
            Ok(())
        }
    }

    fn raw_capture() -> RawCapture {
        RawCapture {
            rgba: vec![255u8; 4 * 4 * 4],
            width: 4,
            height: 4,
            origin_x: 0,
            origin_y: 0,
        }
    }

    fn window_state_with_element() -> WindowState {
        WindowState {
            pid: Some(7),
            window_id: 9,
            app_name: "app".to_string(),
            window_title: "title".to_string(),
            bounds: (0.0, 0.0, 100.0, 100.0),
            elements: vec![ElementInfo {
                role: "button".to_string(),
                depth: 1,
                automation_id: None,
                label: Some("ok".to_string()),
                value: None,
                enabled: Some(true),
                selected: None,
                is_password: None,
                actions: None,
                parent_index: None,
                frame: Some((10.0, 20.0, 30.0, 40.0)),
            }],
            truncated: false,
            truncation_reason: None,
            degraded: false,
            degraded_reason: None,
            elements_complete: true,
            screenshot: None,
        }
    }

    impl Platform for FakePlatform {
        fn capture(
            &self,
            request: &CaptureRequest,
            _cancel: &AtomicBool,
        ) -> Result<CaptureResponse, DriverError> {
            match request {
                CaptureRequest::Screenshot { .. } => {
                    self.record("capture:screenshot")?;
                    Ok(CaptureResponse::Screenshot(raw_capture()))
                }
                CaptureRequest::DesktopState => {
                    self.record("capture:desktop_state")?;
                    Ok(CaptureResponse::DesktopState(DesktopState {
                        screen_width: 4,
                        screen_height: 4,
                        scale_factor: 1.0,
                        capture: raw_capture(),
                    }))
                }
            }
        }

        fn windows(
            &self,
            request: &WindowsRequest,
            _cancel: &AtomicBool,
        ) -> Result<WindowsResponse, DriverError> {
            match request {
                WindowsRequest::List { .. } => {
                    self.record("windows:list")?;
                    Ok(WindowsResponse::List(Vec::new()))
                }
                WindowsRequest::State(_) => {
                    self.record("windows:state")?;
                    let state = self
                        .state
                        .window_state
                        .lock()
                        .unwrap()
                        .take()
                        .unwrap_or_else(|| WindowState {
                            pid: Some(7),
                            window_id: 9,
                            app_name: "app".to_string(),
                            window_title: "title".to_string(),
                            bounds: (0.0, 0.0, 100.0, 100.0),
                            elements: Vec::new(),
                            truncated: false,
                            truncation_reason: None,
                            degraded: false,
                            degraded_reason: None,
                            elements_complete: true,
                            screenshot: None,
                        });
                    Ok(WindowsResponse::State(state))
                }
                WindowsRequest::ScreenSize => {
                    self.record("windows:screen_size")?;
                    Ok(WindowsResponse::ScreenSize(ScreenSize {
                        width: 100.0,
                        height: 80.0,
                        scale_factor: 1.0,
                        virtual_x: 0,
                        virtual_y: 0,
                        virtual_width: 100,
                        virtual_height: 80,
                    }))
                }
                WindowsRequest::CursorPosition => {
                    self.record("windows:cursor_position")?;
                    Ok(WindowsResponse::CursorPosition(CursorPosition {
                        x: 1.0,
                        y: 2.0,
                    }))
                }
            }
        }

        fn apps(&self) -> Result<Vec<AppInfo>, DriverError> {
            self.record("apps")?;
            Ok(Vec::new())
        }

        fn input(&self, batch: &InputBatch, _cancel: &AtomicBool) -> Result<Value, DriverError> {
            let call = match batch {
                InputBatch::MoveCursor(_) => "input:move_cursor",
                InputBatch::Click(_) => "input:click",
                InputBatch::Drag(_) => "input:drag",
                InputBatch::Scroll(_) => "input:scroll",
                InputBatch::TypeText(_) => "input:type_text",
                InputBatch::SetValue(_) => "input:set_value",
                InputBatch::PressKey(_) => "input:press_key",
                InputBatch::Hotkey(_) => "input:hotkey",
                InputBatch::InvokeMenu(_) => "input:invoke_menu",
            };
            self.record(call)?;
            *self.state.last_input.lock().unwrap() = Some(batch.clone());
            Ok(json!({"effect": "confirmed"}))
        }

        fn frame(&self, request: &FrameRequest) -> Result<Value, DriverError> {
            let call = match request {
                FrameRequest::SetWindowFrame(_) => "frame:set_window_frame",
                FrameRequest::FocusWindow { .. } => "frame:focus_window",
            };
            self.record(call)?;
            Ok(json!({"effect": "confirmed"}))
        }

        fn clipboard(&self, request: &ClipboardRequest) -> Result<ClipboardResponse, DriverError> {
            match request {
                ClipboardRequest::Read { .. } => {
                    self.record("clipboard:read")?;
                    Ok(ClipboardResponse::Text("hello".to_string()))
                }
                ClipboardRequest::Write { .. } => {
                    self.record("clipboard:write")?;
                    Ok(ClipboardResponse::Written)
                }
            }
        }
    }

    #[test]
    fn ops_dispatches_every_action_to_the_six_primitives() {
        let (platform, state) = FakePlatform::new();
        let ops = Ops::new(Box::new(platform));
        let cancel = AtomicBool::new(false);
        let cases: [(&str, Value, &str); 19] = [
            (
                "observe",
                json!({"action": "screenshot"}),
                "capture:screenshot",
            ),
            ("observe", json!({"action": "list_windows"}), "windows:list"),
            ("observe", json!({"action": "list_apps"}), "apps"),
            (
                "observe",
                json!({"action": "get_window_state", "window_id": 9}),
                "windows:state",
            ),
            (
                "observe",
                json!({"action": "get_desktop_state"}),
                "capture:desktop_state",
            ),
            (
                "observe",
                json!({"action": "get_screen_size"}),
                "windows:screen_size",
            ),
            (
                "observe",
                json!({"action": "get_cursor_position"}),
                "windows:cursor_position",
            ),
            (
                "control",
                json!({"action": "move_cursor", "x": 1, "y": 2}),
                "input:move_cursor",
            ),
            (
                "control",
                json!({"action": "set_window_frame", "window_id": 9, "x": 0, "y": 0, "width": 10, "height": 10}),
                "frame:set_window_frame",
            ),
            (
                "control",
                json!({"action": "invoke_menu", "window_id": 9, "path": ["File"]}),
                "input:invoke_menu",
            ),
            (
                "control",
                json!({"action": "click", "x": 1, "y": 2}),
                "input:click",
            ),
            (
                "control",
                json!({"action": "drag", "from_x": 0, "from_y": 0, "to_x": 1, "to_y": 1}),
                "input:drag",
            ),
            (
                "control",
                json!({"action": "scroll", "x": 1, "y": 2, "scroll_y": 1}),
                "input:scroll",
            ),
            (
                "control",
                json!({"action": "type_text", "text": "hi"}),
                "input:type_text",
            ),
            (
                "control",
                json!({"action": "press_key", "key": "enter"}),
                "input:press_key",
            ),
            (
                "control",
                json!({"action": "hotkey", "keys": ["ctrl", "s"]}),
                "input:hotkey",
            ),
            (
                "control",
                json!({"action": "focus_window", "window": 9}),
                "frame:focus_window",
            ),
            ("clipboard_read", json!({}), "clipboard:read"),
            ("clipboard_write", json!({"text": "hi"}), "clipboard:write"),
        ];
        for (op, payload, expected) in cases {
            let outcome = ops.execute(op, payload, &cancel);
            assert!(outcome.ok, "{expected}: {outcome:?}");
            let calls = std::mem::take(&mut *state.calls.lock().unwrap());
            assert_eq!(calls, vec![expected.to_string()], "{expected}");
        }
        let outcome = ops.execute("control", json!({"action": "wait", "ms": 0}), &cancel);
        assert!(outcome.ok);
        assert!(state.calls.lock().unwrap().is_empty());

        *state.window_state.lock().unwrap() = Some(window_state_with_element());
        let observed = ops.execute(
            "observe",
            json!({"action": "get_window_state", "window_id": 9, "include_screenshot": false}),
            &cancel,
        );
        assert!(observed.ok);
        let _ = std::mem::take(&mut *state.calls.lock().unwrap());
        let token = observed.payload.unwrap()["elements"][0]["element_token"]
            .as_str()
            .unwrap()
            .to_string();
        let outcome = ops.execute(
            "control",
            json!({"action": "set_value", "element_token": token, "text": "hello"}),
            &cancel,
        );
        assert!(outcome.ok);
        let calls = std::mem::take(&mut *state.calls.lock().unwrap());
        assert_eq!(calls, vec!["input:set_value".to_string()]);
    }

    #[test]
    fn ops_maps_coordinate_space_and_element_tokens_before_input() {
        let (platform, state) = FakePlatform::new();
        let ops = Ops::new(Box::new(platform));
        let cancel = AtomicBool::new(false);

        *state.window_state.lock().unwrap() = Some(window_state_with_element());
        let outcome = ops.execute(
            "observe",
            json!({"action": "get_window_state", "window_id": 9, "include_screenshot": false}),
            &cancel,
        );
        assert!(outcome.ok);
        let token = outcome.payload.unwrap()["elements"][0]["element_token"]
            .as_str()
            .unwrap()
            .to_string();
        let outcome = ops.execute(
            "control",
            json!({"action": "click", "element_token": token}),
            &cancel,
        );
        assert!(outcome.ok);
        match state.last_input.lock().unwrap().clone().unwrap() {
            InputBatch::Click(request) => {
                assert_eq!(
                    request.target,
                    Target::Window {
                        window_id: 9,
                        pid: Some(7)
                    }
                );
                assert_eq!(request.position, ClickPosition::Point { x: 25.0, y: 40.0 });
                assert_eq!(request.delivery_mode, DeliveryMode::Foreground);
            }
            other => panic!("unexpected input batch: {other:?}"),
        }

        let outcome = ops.execute("observe", json!({"action": "screenshot"}), &cancel);
        assert!(outcome.ok);
        let outcome = ops.execute(
            "control",
            json!({
                "action": "click",
                "x": 2,
                "y": 2,
                "coordinate_space": {"width": 2, "height": 2}
            }),
            &cancel,
        );
        assert!(outcome.ok);
        match state.last_input.lock().unwrap().clone().unwrap() {
            InputBatch::Click(request) => {
                assert_eq!(request.target, Target::Desktop);
                assert_eq!(request.position, ClickPosition::Point { x: 4.0, y: 4.0 });
            }
            other => panic!("unexpected input batch: {other:?}"),
        }
    }

    #[test]
    fn ops_resolves_background_element_clicks_and_set_value() {
        let (platform, state) = FakePlatform::new();
        let ops = Ops::new(Box::new(platform));
        let cancel = AtomicBool::new(false);

        *state.window_state.lock().unwrap() = Some(window_state_with_element());
        let observed = ops.execute(
            "observe",
            json!({"action": "get_window_state", "window_id": 9, "include_screenshot": false}),
            &cancel,
        );
        assert!(observed.ok);
        let token = observed.payload.unwrap()["elements"][0]["element_token"]
            .as_str()
            .unwrap()
            .to_string();

        let outcome = ops.execute(
            "control",
            json!({"action": "click", "element_token": token, "delivery_mode": "background"}),
            &cancel,
        );
        assert!(outcome.ok);
        match state.last_input.lock().unwrap().clone().unwrap() {
            InputBatch::Click(request) => {
                assert_eq!(
                    request.target,
                    Target::Window {
                        window_id: 9,
                        pid: Some(7)
                    }
                );
                assert_eq!(request.position, ClickPosition::Point { x: 25.0, y: 40.0 });
                assert_eq!(request.delivery_mode, DeliveryMode::Background);
                assert!(request.from_element);
            }
            other => panic!("unexpected input batch: {other:?}"),
        }

        let outcome = ops.execute(
            "control",
            json!({"action": "set_value", "element_token": token, "text": "hello"}),
            &cancel,
        );
        assert!(outcome.ok);
        match state.last_input.lock().unwrap().clone().unwrap() {
            InputBatch::SetValue(target) => {
                assert_eq!(target.window_id, 9);
                assert_eq!(target.pid, Some(7));
                assert_eq!((target.x, target.y), (25.0, 40.0));
                assert_eq!(target.text, "hello");
            }
            other => panic!("unexpected input batch: {other:?}"),
        }

        let stale = ops.execute(
            "control",
            json!({"action": "set_value", "element_token": "s00000001:99", "text": "x"}),
            &cancel,
        );
        assert!(!stale.ok);
        assert_eq!(stale.code.as_deref(), Some("STALE_ELEMENT_TOKEN"));
    }

    #[test]
    fn ops_preserves_applied_semantics() {
        let (platform, state) = FakePlatform::new();
        let ops = Ops::new(Box::new(platform));
        let cancel = AtomicBool::new(false);

        *state.failure.lock().unwrap() = Some(DriverError::applied(
            "SEND_INPUT_PARTIAL",
            "partial input batch",
        ));
        let outcome = ops.execute(
            "control",
            json!({"action": "click", "x": 1, "y": 2}),
            &cancel,
        );
        assert!(!outcome.ok);
        assert_eq!(outcome.applied, Some(true));
        assert_eq!(outcome.code.as_deref(), Some("SEND_INPUT_PARTIAL"));

        *state.failure.lock().unwrap() = Some(DriverError::rejected(
            "WINDOW_NOT_FOUND",
            "no window with that id is open",
        ));
        let outcome = ops.execute(
            "control",
            json!({"action": "click", "x": 1, "y": 2}),
            &cancel,
        );
        assert!(!outcome.ok);
        assert_eq!(outcome.applied, Some(false));
        assert_eq!(outcome.code.as_deref(), Some("WINDOW_NOT_FOUND"));

        let outcome = ops.execute("control", json!({"action": "click", "x": 1}), &cancel);
        assert!(!outcome.ok);
        assert_eq!(outcome.applied, Some(false));
        assert_eq!(outcome.code.as_deref(), Some("INVALID_ARGUMENT"));

        let outcome = ops.execute(
            "observe",
            json!({"action": "start_session", "session": "gone"}),
            &cancel,
        );
        assert!(outcome.ok);
        let outcome = ops.execute(
            "observe",
            json!({"action": "end_session", "session": "gone"}),
            &cancel,
        );
        assert!(outcome.ok);
        let outcome = ops.execute(
            "control",
            json!({"action": "click", "x": 1, "y": 2, "session": "gone"}),
            &cancel,
        );
        assert!(!outcome.ok);
        assert_eq!(outcome.applied, Some(false));
        assert_eq!(outcome.code.as_deref(), Some("SESSION_ENDED"));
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
    fn session_store_is_bounded_by_max_sessions() {
        let mut store = SessionStore::default();
        for index in 0..MAX_SESSIONS {
            store.start(Some(&format!("session-{index}"))).unwrap();
        }
        assert_eq!(
            store.start(Some("overflow")).unwrap_err().code,
            "SESSION_LIMIT"
        );
        assert_eq!(
            store.ensure_active(Some("overflow")).unwrap_err().code,
            "SESSION_LIMIT"
        );
        assert!(store.start(Some("session-0")).is_ok());
    }

    #[test]
    fn capture_store_evicts_the_oldest_entry_past_the_bound() {
        let mut store = CaptureStore::default();
        let geometry = CaptureGeometry {
            origin_x: 1,
            origin_y: 2,
            source_width: 3,
            source_height: 4,
        };
        for window_id in 0..=MAX_CAPTURES as u64 {
            store.record(
                Some("run-1"),
                &Target::Window {
                    window_id,
                    pid: None,
                },
                geometry,
            );
        }
        assert!(
            store
                .lookup(
                    Some("run-1"),
                    &Target::Window {
                        window_id: 0,
                        pid: None,
                    },
                )
                .is_none()
        );
        assert_eq!(
            store.lookup(
                Some("run-1"),
                &Target::Window {
                    window_id: MAX_CAPTURES as u64,
                    pid: None,
                },
            ),
            Some(geometry)
        );
        let updated = CaptureGeometry {
            origin_x: 9,
            origin_y: 9,
            source_width: 9,
            source_height: 9,
        };
        store.record(
            Some("run-1"),
            &Target::Window {
                window_id: MAX_CAPTURES as u64,
                pid: None,
            },
            updated,
        );
        assert_eq!(
            store.lookup(
                Some("run-1"),
                &Target::Window {
                    window_id: MAX_CAPTURES as u64,
                    pid: None,
                },
            ),
            Some(updated)
        );
        assert_eq!(
            store.lookup(
                Some("run-1"),
                &Target::Window {
                    window_id: 1,
                    pid: None,
                },
            ),
            Some(geometry)
        );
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
        let resolved = store.resolve("s00000001:0").unwrap();
        assert_eq!((resolved.window_id, resolved.pid), (7, Some(9)));
        assert_eq!((resolved.x, resolved.y), (25.0, 40.0));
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
