//! CUA desktop backend bridge for the shipped Core.
//!
//! Translates the MCP Desktop surface tools (`observe` and `computer`) into
//! `comgu-cua-adapter` requests for the owned `comgu-cua-driver` sidecar and
//! maps driver results back into MCP tool outcomes. The adapter owns the lazy
//! sidecar lifecycle, authorization, live capability grants and fail-closed
//! protocol handling; this module owns strict argument validation, the
//! MCP-to-driver action mapping, retained screenshot frames and the
//! unavailable/disabled error surface.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use comgu_cua_adapter::{
    AdapterConfig, AdapterError, Authorizer, CapabilitySet, CuaAdapter, CuaError, GrantTable,
    GuiRequest, GuiResponse, Operation, Refusal, SidecarCommand,
};
use comgu_image::{ImageMime, MAX_DECODED_IMAGE_PIXELS, detect_mime, validate_image};
use comgu_mcp_server::{
    BoxFuture, DesktopBackend, DesktopOwnerAuthority, DesktopTool, DesktopToolCall,
    EffectiveCapabilities, LiveContext, ToolContent, ToolOutcome,
};
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const MAX_RETAINED_FRAMES: usize = 16;
// Matches the owned driver's transport limit. Enforce it before decoding so
// a malformed/replaced sidecar cannot cause an oversized allocation.
const MAX_CAPTURE_BASE64: usize = 5_500_000;
const INVALID_CAPTURE: &str = "CAPTURE_FAILED: the driver returned invalid screenshot data.";
const MAX_SCREENSHOT_WIDTH: u32 = 2560;
const DEFAULT_WINDOW_RESULTS: u32 = 60;
const MAX_WINDOW_RESULTS: u32 = 100;
const DEFAULT_WAIT_TIMEOUT_MS: u64 = 10_000;
const DEFAULT_VERIFY_TIMEOUT_MS: u64 = 2_000;
const DEFAULT_WAIT_ACTION_MS: u64 = 2_000;
const MAX_CLIPBOARD_LINE_CHARS: usize = 16_000;
const MAX_CLIPBOARD_OUTPUT_CHARS: usize = 64_000;
const VERIFY_POLL_MS: u64 = 50;
const WAIT_WINDOW_POLL_MS: u64 = 100;

/// Core capabilities with the four Desktop grants enabled. The shipped Core
/// enables these when it wires the CUA backend; read-only mode still clears
/// `control` and `clipboard_write` in `CoreRuntime::start_shared`.
#[must_use]
pub fn desktop_capabilities() -> EffectiveCapabilities {
    EffectiveCapabilities {
        screen: true,
        control: true,
        clipboard_read: true,
        clipboard_write: true,
        ..crate::core_capabilities()
    }
}

/// Fixed sidecar location: `comgu-cua-driver[.exe]` next to the running Core
/// executable. There is no `PATH` search and no environment override. The
/// candidate must be a regular file (symlinks are rejected) and, on Unix,
/// executable.
#[must_use]
pub fn cua_driver_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let name = if cfg!(windows) {
        "comgu-cua-driver.exe"
    } else {
        "comgu-cua-driver"
    };
    let candidate = dir.join(name);
    is_regular_driver_file(&candidate).then_some(candidate)
}

fn is_regular_driver_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    meta.file_type().is_file()
}

/// Constructs the CUA Desktop backend when the sibling driver binary exists.
/// A missing driver leaves the default `UnavailableDesktopBackend` in place so
/// the Desktop tools report `TOOL_UNAVAILABLE` instead of pretending to be
/// live.
#[must_use]
pub fn cua_desktop_backend() -> Option<Arc<dyn DesktopBackend>> {
    let driver = cua_driver_path()?;
    CuaDesktopBackend::new(driver)
        .ok()
        .map(|backend| Arc::new(backend) as Arc<dyn DesktopBackend>)
}

/// Desktop backend over the owned CUA adapter and sidecar driver.
pub struct CuaDesktopBackend {
    inner: Arc<CuaInner>,
}

impl CuaDesktopBackend {
    /// Builds the adapter over one fixed sidecar path. The driver is not
    /// started here; the adapter starts it lazily on the first authorized GUI
    /// request and reports startup failure as an unavailable tool outcome.
    pub fn new(driver: impl Into<PathBuf>) -> Result<Self, AdapterError> {
        let grants = Arc::new(GrantTable::new(CapabilitySet::NONE));
        let owner_authority = Arc::new(Mutex::new(None));
        let authorizer: Arc<dyn Authorizer> = Arc::new(LiveAuthorizer {
            grants: Arc::clone(&grants),
            owner_authority: Arc::clone(&owner_authority),
        });
        let adapter = CuaAdapter::new(
            AdapterConfig::default(),
            SidecarCommand::new(driver.into()),
            authorizer,
            Arc::clone(&grants),
        )?;
        Ok(Self {
            inner: Arc::new(CuaInner {
                adapter,
                grants,
                owner_authority,
                frames: Mutex::new(FrameStore::default()),
                call_lock: Mutex::new(()),
            }),
        })
    }
}

struct LiveAuthorizer {
    grants: Arc<GrantTable>,
    owner_authority: Arc<Mutex<Option<DesktopOwnerAuthority>>>,
}

impl Authorizer for LiveAuthorizer {
    fn authorize(&self, request: &GuiRequest) -> Result<(), Refusal> {
        let required = request.required_capabilities();
        let check = self
            .owner_authority
            .lock()
            .map_err(|_| Refusal::Unauthorized)?
            .clone();
        let granted = self.grants.granted().intersection(
            check
                .as_ref()
                .map_or(CapabilitySet::ALL, |current| capability_set(current())),
        );
        if granted.contains(required) {
            Ok(())
        } else {
            Err(Refusal::MissingGrant(required.missing_from(granted)))
        }
    }
}

impl DesktopBackend for CuaDesktopBackend {
    fn call<'a>(&'a self, call: DesktopToolCall<'a>) -> BoxFuture<'a, ToolOutcome> {
        let inner = Arc::clone(&self.inner);
        let tool = call.tool;
        let arguments = call.arguments.clone();
        let live = call.live;
        let owner_authority = call.owner_authority;
        Box::pin(async move {
            match tokio::task::spawn_blocking(move || {
                inner.call_with_authority(tool, &arguments, live, owner_authority)
            })
            .await
            {
                Ok(outcome) => outcome,
                Err(_) => ToolOutcome::error(
                    "TOOL_UNAVAILABLE: the desktop worker task did not complete.",
                ),
            }
        })
    }
}

struct CuaInner {
    adapter: CuaAdapter,
    grants: Arc<GrantTable>,
    owner_authority: Arc<Mutex<Option<DesktopOwnerAuthority>>>,
    frames: Mutex<FrameStore>,
    call_lock: Mutex<()>,
}

// The authority belongs to exactly one serialized Desktop tool call. Never
// retain a caller's grant after the response, including early error returns.
struct ActiveOwnerAuthority<'a> {
    slot: &'a Mutex<Option<DesktopOwnerAuthority>>,
    grants: &'a GrantTable,
}

impl Drop for ActiveOwnerAuthority<'_> {
    fn drop(&mut self) {
        self.grants.set(CapabilitySet::NONE);
        if let Ok(mut guard) = self.slot.lock() {
            *guard = None;
        }
    }
}

impl CuaInner {
    #[cfg(test)]
    fn call(&self, tool: DesktopTool, arguments: &Value, live: LiveContext) -> ToolOutcome {
        self.call_with_authority(tool, arguments, live, None)
    }

    fn call_with_authority(
        &self,
        tool: DesktopTool,
        arguments: &Value,
        live: LiveContext,
        owner_authority: Option<DesktopOwnerAuthority>,
    ) -> ToolOutcome {
        let _call = match self.call_lock.lock() {
            Ok(guard) => guard,
            Err(_) => {
                return ToolOutcome::error(
                    "TOOL_UNAVAILABLE: the desktop worker lock was poisoned.",
                );
            }
        };
        let Ok(mut slot) = self.owner_authority.lock() else {
            return ToolOutcome::error("TOOL_UNAVAILABLE: desktop authority is unavailable.");
        };
        *slot = owner_authority.clone();
        drop(slot);
        let _authority = ActiveOwnerAuthority {
            slot: &self.owner_authority,
            grants: &self.grants,
        };
        // Requests queued on call_lock must recheck, not use an earlier
        // LiveContext captured before a settings edit.
        let capabilities = owner_authority.as_ref().map_or(live.capabilities, |check| {
            live.capabilities.intersection(check())
        });
        self.grants.set(capability_set(capabilities));
        match tool {
            DesktopTool::Observe => self.observe(arguments, capabilities),
            DesktopTool::Computer => self.computer(arguments, capabilities),
        }
    }

    fn execute(&self, operation: Operation, payload: Value) -> Result<Value, String> {
        self.execute_with_generation(operation, payload)
            .map(|response| response.payload)
    }

    fn execute_with_generation(
        &self,
        operation: Operation,
        payload: Value,
    ) -> Result<GuiResponse, String> {
        self.adapter
            .execute(GuiRequest::new(operation, payload))
            .map_err(cua_error_text)
    }

    fn execute_action(
        &self,
        action: &ComputerAction,
        frame: Option<&FrameInfo>,
    ) -> Result<Option<String>, String> {
        let request = action_request(action, frame)?;
        let request = match frame {
            Some(frame) if action.is_coordinate() => request.in_generation(frame.generation),
            _ => request,
        };
        match self.adapter.execute(request) {
            Ok(_) => Ok(None),
            Err(error) => {
                if let Some(fallback) = click_ref_fallback(action, &error) {
                    return self
                        .adapter
                        .execute(fallback)
                        .map(|_| None)
                        .map_err(cua_error_text);
                }
                Err(cua_error_text(error))
            }
        }
    }

    fn record_capture<'a>(
        &self,
        capture: &'a Value,
        target: FrameTarget,
        desktop_state: bool,
        generation: u64,
    ) -> Option<(FrameInfo, &'a str)> {
        let mut frames = self.frames.lock().ok()?;
        // Invalidate a reused positive ID before inspecting any image bytes.
        // The driver's mapping may have changed even if its capture is invalid.
        let frame_id =
            frames.begin_capture(generation, capture.get("frame_id").and_then(Value::as_u64))?;
        let (width_field, height_field, mime_field) = if desktop_state {
            (
                "screenshot_width",
                "screenshot_height",
                "screenshot_mime_type",
            )
        } else {
            ("width", "height", "mime")
        };
        let width = u32::try_from(capture.get(width_field)?.as_u64()?).ok()?;
        let height = u32::try_from(capture.get(height_field)?.as_u64()?).ok()?;
        if width == 0
            || height == 0
            || u64::from(width) * u64::from(height) > MAX_DECODED_IMAGE_PIXELS as u64
        {
            return None;
        }
        // If supplied, coordinate dimensions must describe the same PNG. They
        // are sent back to the driver to scale the next coordinate request.
        if capture.get("coordinate_space").is_some_and(|space| {
            space.get("width").and_then(Value::as_u64) != Some(u64::from(width))
                || space.get("height").and_then(Value::as_u64) != Some(u64::from(height))
        }) {
            return None;
        }
        if capture.get(mime_field)?.as_str()? != "image/png" {
            return None;
        }
        let data = capture.get("image_base64")?.as_str()?;
        if data.is_empty() || data.len() > MAX_CAPTURE_BASE64 {
            return None;
        }
        let bytes = STANDARD.decode(data).ok()?;
        // The driver produces PNG only. Read the fixed IHDR dimensions prior
        // to the full bounded decode, rejecting mismatched scale/context and
        // malformed compressed pixels before exposing a frame to the model.
        if detect_mime(&bytes) != Some(ImageMime::Png)
            || bytes.get(16..20)? != width.to_be_bytes()
            || bytes.get(20..24)? != height.to_be_bytes()
            || !validate_image(ImageMime::Png, &bytes)
        {
            return None;
        }
        let frame = FrameInfo {
            frame_id,
            generation,
            width: f64::from(width),
            height: f64::from(height),
            target,
        };
        frames.record(frame);
        Some((frame, data))
    }

    fn frame(&self, frame_id: u64) -> Option<FrameInfo> {
        self.frames
            .lock()
            .ok()
            .and_then(|frames| frames.get(frame_id))
    }
}

fn capability_set(capabilities: EffectiveCapabilities) -> CapabilitySet {
    let mut set = CapabilitySet::NONE;
    if capabilities.screen {
        set = set.union(CapabilitySet::SCREEN);
    }
    if capabilities.control {
        set = set.union(CapabilitySet::CONTROL);
    }
    if capabilities.clipboard_read {
        set = set.union(CapabilitySet::CLIPBOARD_READ);
    }
    if capabilities.clipboard_write {
        set = set.union(CapabilitySet::CLIPBOARD_WRITE);
    }
    set
}

fn cua_error_text(error: CuaError) -> String {
    match error {
        CuaError::Refused(refusal) => match refusal {
            Refusal::MissingGrant(_) | Refusal::Unauthorized => {
                format!("TOOL_DISABLED: {refusal}")
            }
            Refusal::UnsupportedByDriver(_) => {
                format!(
                    "TOOL_UNAVAILABLE: the desktop driver does not support this request ({refusal})"
                )
            }
            Refusal::PayloadTooLarge { .. } => format!("INVALID_ARGUMENT: {refusal}"),
        },
        CuaError::Rejected(rejected) => {
            format!("TOOL_UNAVAILABLE: the desktop driver is unavailable ({rejected:?}).")
        }
        CuaError::StaleGeneration => "STALE_FRAME: the desktop driver restarted. Take a new screenshot or call observe again.".to_string(),
        CuaError::NotStarted(cause) => {
            format!("TOOL_UNAVAILABLE: the desktop driver could not start ({cause:?}).")
        }
        CuaError::Interrupted(cause) => {
            format!("TOOL_UNAVAILABLE: the desktop driver was interrupted ({cause:?}).")
        }
        CuaError::Cancelled => "CANCELLED: the desktop action was cancelled.".to_string(),
        CuaError::DriverRejected { code, message } => format!("{code}: {message}"),
        CuaError::StopUnconfirmed => {
            "TOOL_UNAVAILABLE: the desktop driver could not be stopped.".to_string()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrameTarget {
    Desktop,
    Window { window_id: u64, pid: Option<u32> },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct FrameInfo {
    frame_id: u64,
    generation: u64,
    width: f64,
    height: f64,
    target: FrameTarget,
}

#[derive(Default)]
struct FrameStore {
    frames: VecDeque<FrameInfo>,
    generation: Option<u64>,
    generation_offset: u64,
    highest_published: u64,
}

impl FrameStore {
    fn begin_capture(&mut self, generation: u64, raw_id: Option<u64>) -> Option<u64> {
        if self.generation != Some(generation) {
            self.frames.clear();
            self.generation = Some(generation);
            // Raw IDs restart from 1 in each child. Maintain distinct public
            // frame IDs across child lifetimes without breaking repeat clicks.
            self.generation_offset = self.highest_published;
        }
        let id = self
            .generation_offset
            .checked_add(raw_id.filter(|id| *id > 0)?)?;
        self.frames.retain(|frame| frame.frame_id != id);
        Some(id)
    }

    fn record(&mut self, frame: FrameInfo) {
        self.highest_published = self.highest_published.max(frame.frame_id);
        self.frames
            .retain(|existing| existing.frame_id != frame.frame_id);
        while self.frames.len() >= MAX_RETAINED_FRAMES {
            self.frames.pop_front();
        }
        self.frames.push_back(frame);
    }

    fn get(&self, frame_id: u64) -> Option<FrameInfo> {
        self.frames
            .iter()
            .find(|frame| frame.frame_id == frame_id)
            .copied()
    }
}

fn object_or_empty(value: &Value) -> Result<&Map<String, Value>, String> {
    static EMPTY: OnceLock<Map<String, Value>> = OnceLock::new();
    match value {
        Value::Object(map) => Ok(map),
        Value::Null => Ok(EMPTY.get_or_init(Map::new)),
        _ => Err("arguments must be a JSON object".to_string()),
    }
}

fn reject_unknown(map: &Map<String, Value>, allowed: &[&str]) -> Result<(), String> {
    if let Some(key) = map.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(format!("unknown field: {key}"));
    }
    Ok(())
}

fn opt_string<'a>(map: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, String> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(_) => Err(format!("{key} must be a string")),
    }
}

fn required_string<'a>(map: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    opt_string(map, key)?.ok_or_else(|| format!("{key} is required"))
}

fn opt_u64(map: &Map<String, Value>, key: &str) -> Result<Option<u64>, String> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("{key} must be a non-negative integer")),
        Some(_) => Err(format!("{key} must be a non-negative integer")),
    }
}

fn opt_i64(map: &Map<String, Value>, key: &str) -> Result<Option<i64>, String> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Number(number)) => number
            .as_i64()
            .map(Some)
            .ok_or_else(|| format!("{key} must be an integer")),
        Some(_) => Err(format!("{key} must be an integer")),
    }
}

fn opt_bool(map: &Map<String, Value>, key: &str) -> Result<Option<bool>, String> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(format!("{key} must be a boolean")),
    }
}

fn char_len(text: &str) -> usize {
    text.chars().count()
}

fn window_id_field(map: &Map<String, Value>, key: &str) -> Result<u64, String> {
    let value = opt_u64(map, key)?.ok_or_else(|| format!("{key} is required"))?;
    if !(1..=u64::from(u32::MAX)).contains(&value) {
        return Err(format!("{key} must be between 1 and 4294967295"));
    }
    Ok(value)
}

fn window_id_of(window: &Value) -> Option<u64> {
    window
        .get("window_id")
        .and_then(Value::as_u64)
        .or_else(|| window.get("id").and_then(Value::as_u64))
}

fn window_title_of(window: &Value) -> &str {
    window.get("title").and_then(Value::as_str).unwrap_or("")
}

fn window_app_of(window: &Value) -> &str {
    window.get("app_name").and_then(Value::as_str).unwrap_or("")
}

fn window_pid_of(window: &Value) -> Option<u32> {
    window
        .get("pid")
        .and_then(Value::as_u64)
        .and_then(|pid| u32::try_from(pid).ok())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ObserveWhat {
    Active,
    Windows,
    Window,
    Ui,
}

impl ObserveWhat {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "active" => Ok(Self::Active),
            "windows" => Ok(Self::Windows),
            "window" => Ok(Self::Window),
            "ui" => Ok(Self::Ui),
            _ => Err(format!(
                "what must be active, windows, window or ui, got {value:?}"
            )),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Windows => "windows",
            Self::Window => "window",
            Self::Ui => "ui",
        }
    }
}

#[derive(Debug)]
struct ObserveArgs {
    what: ObserveWhat,
    window: Option<u64>,
    match_text: Option<String>,
    wait_for: Option<String>,
    timeout_ms: Option<u64>,
    screenshot: Option<bool>,
    max_width: Option<u32>,
    max_elements: Option<u32>,
}

fn parse_observe_args(value: &Value) -> Result<ObserveArgs, String> {
    let map = object_or_empty(value)?;
    reject_unknown(
        map,
        &[
            "what",
            "window",
            "match",
            "wait_for",
            "timeout_ms",
            "screenshot",
            "max_width",
            "max_elements",
        ],
    )?;
    let what_arg = match opt_string(map, "what")? {
        Some(text) => Some(ObserveWhat::parse(text)?),
        None => None,
    };
    let window = match opt_u64(map, "window")? {
        Some(id) if (1..=u64::from(u32::MAX)).contains(&id) => Some(id),
        Some(_) => return Err("window must be between 1 and 4294967295".to_string()),
        None => None,
    };
    let match_text = match opt_string(map, "match")? {
        Some(text) if char_len(text) <= 300 => Some(text.to_string()),
        Some(_) => return Err("match must be at most 300 characters".to_string()),
        None => None,
    };
    let wait_for = match opt_string(map, "wait_for")? {
        Some(text) if !text.is_empty() && char_len(text) <= 300 => Some(text.to_string()),
        Some(_) => return Err("wait_for must be 1 to 300 characters".to_string()),
        None => None,
    };
    let timeout_ms = match opt_u64(map, "timeout_ms")? {
        Some(ms) if ms <= 60_000 => Some(ms),
        Some(_) => return Err("timeout_ms must be between 0 and 60000".to_string()),
        None => None,
    };
    let screenshot = opt_bool(map, "screenshot")?;
    let max_width = match opt_u64(map, "max_width")? {
        Some(width) if (320..=u64::from(MAX_SCREENSHOT_WIDTH)).contains(&width) => {
            Some(width as u32)
        }
        Some(_) => {
            return Err(format!(
                "max_width must be between 320 and {MAX_SCREENSHOT_WIDTH}"
            ));
        }
        None => None,
    };
    let max_elements = match opt_u64(map, "max_elements")? {
        Some(count) if (1..=u64::from(MAX_WINDOW_RESULTS)).contains(&count) => Some(count as u32),
        Some(_) => {
            return Err(format!(
                "max_elements must be between 1 and {MAX_WINDOW_RESULTS}"
            ));
        }
        None => None,
    };
    let what = if wait_for.is_some() {
        what_arg.unwrap_or(ObserveWhat::Window)
    } else {
        what_arg.unwrap_or(ObserveWhat::Active)
    };
    if timeout_ms.is_some() && wait_for.is_none() {
        return Err("timeout_ms requires wait_for".to_string());
    }
    if window.is_some() && wait_for.is_some() {
        return Err(
            "window cannot be combined with wait_for, which selects the window".to_string(),
        );
    }
    if window.is_some() && what != ObserveWhat::Window && what != ObserveWhat::Ui {
        return Err(format!("window is not used with what={}", what.name()));
    }
    if match_text.is_some() && what != ObserveWhat::Windows && what != ObserveWhat::Ui {
        return Err("match is only used with what=windows or what=ui".to_string());
    }
    if matches!(what, ObserveWhat::Windows | ObserveWhat::Ui) && screenshot == Some(true) {
        return Err(format!(
            "screenshot=true is not used with what={}",
            what.name()
        ));
    }
    let captures_image =
        !matches!(what, ObserveWhat::Windows | ObserveWhat::Ui) && screenshot != Some(false);
    if max_width.is_some() && !captures_image {
        return Err("max_width requires a screenshot-producing observation".to_string());
    }
    if matches!(what, ObserveWhat::Window | ObserveWhat::Ui)
        && window.is_none()
        && wait_for.is_none()
    {
        return Err(format!("window is required for what={}", what.name()));
    }
    Ok(ObserveArgs {
        what,
        window,
        match_text,
        wait_for,
        timeout_ms,
        screenshot,
        max_width,
        max_elements,
    })
}

struct ObserveResult {
    body: String,
    image: Option<(String, String)>,
}

impl CuaInner {
    fn observe(&self, arguments: &Value, capabilities: EffectiveCapabilities) -> ToolOutcome {
        if !capabilities.screen {
            return ToolOutcome::error("TOOL_DISABLED: screen observation was turned off.");
        }
        let args = match parse_observe_args(arguments) {
            Ok(args) => args,
            Err(message) => return ToolOutcome::error(format!("INVALID_ARGUMENT: {message}")),
        };
        match self.observe_inner(&args) {
            Ok(outcome) => outcome,
            Err(message) => ToolOutcome::error(message),
        }
    }

    fn observe_inner(&self, args: &ObserveArgs) -> Result<ToolOutcome, String> {
        let mut waited: Option<String> = None;
        let mut target_window = args.window;
        if let Some(needle) = &args.wait_for {
            let timeout_ms = args.timeout_ms.unwrap_or(DEFAULT_WAIT_TIMEOUT_MS);
            let deadline = Instant::now() + Duration::from_millis(timeout_ms);
            let needle_lower = needle.to_lowercase();
            let found = loop {
                let payload =
                    self.execute(Operation::Observe, json!({"action": "list_windows"}))?;
                let windows = payload.get("windows").and_then(Value::as_array);
                if let Some(window) = windows.and_then(|windows| {
                    windows.iter().find(|window| {
                        window_title_of(window)
                            .to_lowercase()
                            .contains(&needle_lower)
                    })
                }) {
                    break Some(window.clone());
                }
                if Instant::now() >= deadline {
                    break None;
                }
                std::thread::sleep(Duration::from_millis(WAIT_WINDOW_POLL_MS));
            };
            let Some(window) = found else {
                return Err(format!(
                    "WAIT_TIMEOUT: no window title matched {needle:?} within {timeout_ms} ms"
                ));
            };
            let id = window_id_of(&window).unwrap_or(0);
            waited = Some(format!(
                "Found \"{}\" ({}) as window {id}.",
                window_title_of(&window),
                window_app_of(&window)
            ));
            target_window = Some(id);
        }
        let result = match args.what {
            ObserveWhat::Windows => self.observe_windows(args)?,
            ObserveWhat::Ui => self.observe_ui(args, target_window)?,
            ObserveWhat::Window => self.observe_window(args, target_window)?,
            ObserveWhat::Active => self.observe_active(args, target_window)?,
        };
        let text = match &waited {
            Some(note) => format!("{note}\n\n{}", result.body),
            None => result.body,
        };
        Ok(match result.image {
            Some((data, mime)) => ToolOutcome {
                content: vec![
                    ToolContent::Text(text),
                    ToolContent::Image {
                        data,
                        mime_type: mime,
                    },
                ],
                is_error: false,
                structured_content: None,
            },
            None => ToolOutcome::text(text),
        })
    }

    fn observe_windows(&self, args: &ObserveArgs) -> Result<ObserveResult, String> {
        let payload = self.execute(Operation::Observe, json!({"action": "list_windows"}))?;
        let windows = payload
            .get("windows")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let needle = args.match_text.as_ref().map(|text| text.to_lowercase());
        let matching: Vec<&Value> = windows
            .iter()
            .filter(|window| match &needle {
                Some(needle) => {
                    window_title_of(window).to_lowercase().contains(needle)
                        || window_app_of(window).to_lowercase().contains(needle)
                }
                None => true,
            })
            .collect();
        if matching.is_empty() {
            return Ok(ObserveResult {
                body: "No visible windows match.".to_string(),
                image: None,
            });
        }
        let limit = args
            .max_elements
            .unwrap_or(DEFAULT_WINDOW_RESULTS)
            .min(MAX_WINDOW_RESULTS) as usize;
        let shown = &matching[..matching.len().min(limit)];
        let mut lines = vec!["id  program  position  size  state  title".to_string()];
        for window in shown {
            let id = window_id_of(window).unwrap_or(0);
            let app = window_app_of(window);
            let rect = window.get("rect");
            let x = rect
                .and_then(|rect| rect.get("x"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let y = rect
                .and_then(|rect| rect.get("y"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let width = rect
                .and_then(|rect| rect.get("width"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let height = rect
                .and_then(|rect| rect.get("height"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let state = if window.get("minimized").and_then(Value::as_bool) == Some(true) {
                "minimized"
            } else if window.get("foreground").and_then(Value::as_bool) == Some(true) {
                "foreground"
            } else if window.get("is_on_screen").and_then(Value::as_bool) == Some(false) {
                "offscreen"
            } else {
                "visible"
            };
            lines.push(format!(
                "{id}  {app}  {x},{y}  {width}x{height}  {state}  {}",
                window_title_of(window)
            ));
        }
        if shown.len() < matching.len() {
            lines.push(format!(
                "… showing {} of {} matching windows; narrow match or raise max_elements",
                shown.len(),
                matching.len()
            ));
        }
        Ok(ObserveResult {
            body: lines.join("\n"),
            image: None,
        })
    }

    fn observe_ui(
        &self,
        args: &ObserveArgs,
        target_window: Option<u64>,
    ) -> Result<ObserveResult, String> {
        let window_id = target_window
            .ok_or_else(|| "INVALID_ARGUMENT: window is required for what=ui".to_string())?;
        let mut payload = json!({
            "action": "get_window_state",
            "window_id": window_id,
            "include_accessibility_tree": true,
            "include_screenshot": false,
            "max_elements": args.max_elements.unwrap_or(DEFAULT_WINDOW_RESULTS),
        });
        if let Some(query) = &args.match_text {
            payload["query"] = json!(query);
        }
        let state = self.execute(Operation::Observe, payload)?;
        let elements = state
            .get("elements")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if elements.is_empty() {
            let body = match &args.match_text {
                Some(needle) => format!("No controls in window {window_id} match \"{needle}\"."),
                None => format!("No controls exposed in window {window_id}."),
            };
            return Ok(ObserveResult { body, image: None });
        }
        let mut lines = vec![format!(
            "window: {window_id}  {}  {}",
            state.get("app_name").and_then(Value::as_str).unwrap_or(""),
            state
                .get("window_title")
                .and_then(Value::as_str)
                .unwrap_or("")
        )];
        if let Some(snapshot) = state.get("snapshot_id").and_then(Value::as_str) {
            lines.push(format!("snapshot: {snapshot}"));
        }
        lines.push("controls:".to_string());
        for element in &elements {
            lines.push(element_line(element));
        }
        Ok(ObserveResult {
            body: lines.join("\n"),
            image: None,
        })
    }

    fn observe_window(
        &self,
        args: &ObserveArgs,
        target_window: Option<u64>,
    ) -> Result<ObserveResult, String> {
        let window_id = target_window
            .ok_or_else(|| "INVALID_ARGUMENT: window is required for what=window".to_string())?;
        let wants_shot = args.screenshot.unwrap_or(true);
        let mut payload = json!({
            "action": "get_window_state",
            "window_id": window_id,
            "include_accessibility_tree": !wants_shot,
            "include_screenshot": wants_shot,
            "max_elements": args.max_elements.unwrap_or(DEFAULT_WINDOW_RESULTS),
        });
        if let Some(max_width) = args.max_width {
            payload["max_image_dimension"] = json!(max_width);
        }
        let state = self.execute_with_generation(Operation::Observe, payload)?;
        Ok(self.window_state_result(&state.payload, wants_shot, state.generation))
    }

    fn observe_active(
        &self,
        args: &ObserveArgs,
        target_window: Option<u64>,
    ) -> Result<ObserveResult, String> {
        let wants_shot = args.screenshot.unwrap_or(true);
        if let Some(window_id) = target_window {
            let mut payload = json!({
                "action": "get_window_state",
                "window_id": window_id,
                "include_accessibility_tree": true,
                "include_screenshot": wants_shot,
                "max_elements": args.max_elements.unwrap_or(DEFAULT_WINDOW_RESULTS),
            });
            if let Some(max_width) = args.max_width {
                payload["max_image_dimension"] = json!(max_width);
            }
            let state = self.execute_with_generation(Operation::Observe, payload)?;
            return Ok(self.window_state_result(&state.payload, wants_shot, state.generation));
        }
        let listed = self.execute(Operation::Observe, json!({"action": "list_windows"}));
        let foreground = match listed {
            Ok(payload) => payload
                .get("windows")
                .and_then(Value::as_array)
                .and_then(|windows| {
                    windows
                        .iter()
                        .find(|window| {
                            window.get("foreground").and_then(Value::as_bool) == Some(true)
                        })
                        .cloned()
                }),
            Err(message) => {
                if !wants_shot {
                    return Err(message);
                }
                None
            }
        };
        if let Some(window) = foreground {
            let window_id = window_id_of(&window).unwrap_or(0);
            let mut payload = json!({
                "action": "get_window_state",
                "window_id": window_id,
                "include_accessibility_tree": true,
                "include_screenshot": wants_shot,
                "max_elements": args.max_elements.unwrap_or(DEFAULT_WINDOW_RESULTS),
            });
            if let Some(pid) = window_pid_of(&window) {
                payload["pid"] = json!(pid);
            }
            if let Some(max_width) = args.max_width {
                payload["max_image_dimension"] = json!(max_width);
            }
            match self.execute_with_generation(Operation::Observe, payload) {
                Ok(state) => {
                    return Ok(self.window_state_result(
                        &state.payload,
                        wants_shot,
                        state.generation,
                    ));
                }
                Err(message) if !wants_shot => return Err(message),
                Err(_) => {}
            }
        }
        if wants_shot {
            let mut payload = json!({"action": "get_desktop_state"});
            if let Some(max_width) = args.max_width {
                payload["max_image_dimension"] = json!(max_width);
            }
            let state = self.execute_with_generation(Operation::Observe, payload)?;
            let (frame, data) = self
                .record_capture(&state.payload, FrameTarget::Desktop, true, state.generation)
                .ok_or_else(|| INVALID_CAPTURE.to_string())?;
            let body = format!(
                "No foreground window, so this is the whole primary monitor.\nframe: {}  {}x{} — pass frameId {} with any coordinates you read off it",
                frame.frame_id, frame.width, frame.height, frame.frame_id
            );
            let image = Some((data.to_string(), "image/png".to_string()));
            Ok(ObserveResult { body, image })
        } else {
            Ok(ObserveResult {
                body: "No foreground window.".to_string(),
                image: None,
            })
        }
    }

    fn window_state_result(
        &self,
        state: &Value,
        wants_shot: bool,
        generation: u64,
    ) -> ObserveResult {
        let window_id = state.get("window_id").and_then(Value::as_u64).unwrap_or(0);
        let pid = state
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|pid| u32::try_from(pid).ok());
        let app = state.get("app_name").and_then(Value::as_str).unwrap_or("");
        let title = state
            .get("window_title")
            .and_then(Value::as_str)
            .unwrap_or("");
        let mut lines = vec![format!("window: {window_id}  {app}  {title}")];
        if let Some(bounds) = state.get("window_bounds") {
            let x = bounds.get("x").and_then(Value::as_f64).unwrap_or(0.0);
            let y = bounds.get("y").and_then(Value::as_f64).unwrap_or(0.0);
            let width = bounds.get("width").and_then(Value::as_f64).unwrap_or(0.0);
            let height = bounds.get("height").and_then(Value::as_f64).unwrap_or(0.0);
            lines.push(format!("bounds: {x},{y} {width}x{height}"));
        }
        if let Some(snapshot) = state.get("snapshot_id").and_then(Value::as_str) {
            lines.push(format!("snapshot: {snapshot}"));
        }
        if state.get("degraded").and_then(Value::as_bool) == Some(true)
            && let Some(reason) = state.get("degraded_reason").and_then(Value::as_str)
        {
            lines.push(format!("degraded: {reason}"));
        }
        if let Some(elements) = state.get("elements").and_then(Value::as_array) {
            if elements.is_empty() {
                if !wants_shot {
                    lines.push("controls: none exposed".to_string());
                }
            } else {
                lines.push("controls:".to_string());
                for element in elements {
                    lines.push(element_line(element));
                }
            }
        }
        let mut image = None;
        if wants_shot {
            match state.get("screenshot").and_then(|shot| {
                self.record_capture(
                    shot,
                    FrameTarget::Window { window_id, pid },
                    false,
                    generation,
                )
            }) {
                Some((frame, data)) => {
                    lines.push(format!(
                        "frame: {}  {}x{} — pass frameId {} with any coordinates you read off it",
                        frame.frame_id, frame.width, frame.height, frame.frame_id
                    ));
                    image = Some((data.to_string(), "image/png".to_string()));
                }
                None => lines.push("screenshot: unavailable".to_string()),
            }
        }
        ObserveResult {
            body: lines.join("\n"),
            image,
        }
    }
}

fn element_line(element: &Value) -> String {
    let token = element
        .get("element_token")
        .and_then(Value::as_str)
        .unwrap_or("");
    let role = element.get("role").and_then(Value::as_str).unwrap_or("");
    let label = element.get("label").and_then(Value::as_str).unwrap_or("");
    let mut line = format!("{token}  {role} \"{label}\"");
    if let Some(id) = element.get("automation_id").and_then(Value::as_str) {
        line.push_str(&format!(" id=\"{id}\""));
    }
    if let Some(frame) = element.get("frame") {
        let x = frame.get("x").and_then(Value::as_f64).unwrap_or(0.0);
        let y = frame.get("y").and_then(Value::as_f64).unwrap_or(0.0);
        let width = frame.get("w").and_then(Value::as_f64).unwrap_or(0.0);
        let height = frame.get("h").and_then(Value::as_f64).unwrap_or(0.0);
        line.push_str(&format!(" desktop={x},{y} {width}x{height}"));
    }
    if element.get("enabled").and_then(Value::as_bool) == Some(false) {
        line.push_str(" disabled");
    }
    if element.get("is_password").and_then(Value::as_bool) == Some(true) {
        line.push_str(" password");
    }
    line
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MouseButton {
    Left,
    Right,
    Middle,
}

impl MouseButton {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "left" => Ok(Self::Left),
            "right" => Ok(Self::Right),
            "middle" => Ok(Self::Middle),
            _ => Err(format!(
                "button must be left, right or middle, got {value:?}"
            )),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Middle => "middle",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum ComputerAction {
    ClickRef {
        reference: String,
    },
    SetValue {
        reference: String,
        text: String,
    },
    Click {
        x: i64,
        y: i64,
        button: Option<MouseButton>,
    },
    DoubleClick {
        x: i64,
        y: i64,
        button: Option<MouseButton>,
    },
    Move {
        x: i64,
        y: i64,
    },
    Drag {
        path: Vec<(i64, i64)>,
        button: Option<MouseButton>,
    },
    Scroll {
        x: i64,
        y: i64,
        scroll_x: Option<i64>,
        scroll_y: Option<i64>,
    },
    Type {
        text: String,
    },
    Keypress {
        keys: Vec<String>,
    },
    Focus {
        window: u64,
    },
    Wait {
        ms: u64,
    },
    ReadClipboard,
    WriteClipboard {
        text: String,
    },
}

impl ComputerAction {
    fn name(&self) -> &'static str {
        match self {
            Self::ClickRef { .. } => "click_ref",
            Self::SetValue { .. } => "set_value",
            Self::Click { .. } => "click",
            Self::DoubleClick { .. } => "double_click",
            Self::Move { .. } => "move",
            Self::Drag { .. } => "drag",
            Self::Scroll { .. } => "scroll",
            Self::Type { .. } => "type",
            Self::Keypress { .. } => "keypress",
            Self::Focus { .. } => "focus",
            Self::Wait { .. } => "wait",
            Self::ReadClipboard => "read_clipboard",
            Self::WriteClipboard { .. } => "write_clipboard",
        }
    }

    fn requires_control(&self) -> bool {
        !matches!(
            self,
            Self::Wait { .. } | Self::ReadClipboard | Self::WriteClipboard { .. }
        )
    }

    fn is_coordinate(&self) -> bool {
        matches!(
            self,
            Self::Click { .. }
                | Self::DoubleClick { .. }
                | Self::Move { .. }
                | Self::Drag { .. }
                | Self::Scroll { .. }
        )
    }
}

fn coordinate(map: &Map<String, Value>, key: &str) -> Result<i64, String> {
    let value = opt_i64(map, key)?.ok_or_else(|| format!("{key} is required"))?;
    if !(-100_000..=100_000).contains(&value) {
        return Err(format!("{key} must be between -100000 and 100000"));
    }
    Ok(value)
}

fn parse_button(map: &Map<String, Value>) -> Result<Option<MouseButton>, String> {
    opt_string(map, "button")?
        .map(MouseButton::parse)
        .transpose()
}

fn parse_computer_action(value: &Value) -> Result<ComputerAction, String> {
    let map = value
        .as_object()
        .ok_or_else(|| "each action must be a JSON object".to_string())?;
    let kind = required_string(map, "type")?;
    match kind {
        "click_ref" => {
            reject_unknown(map, &["type", "ref"])?;
            let reference = required_string(map, "ref")?;
            if reference.is_empty() || char_len(reference) > 64 {
                return Err("ref must be 1 to 64 characters".to_string());
            }
            Ok(ComputerAction::ClickRef {
                reference: reference.to_string(),
            })
        }
        "set_value" => {
            reject_unknown(map, &["type", "ref", "text"])?;
            let reference = required_string(map, "ref")?;
            if reference.is_empty() || char_len(reference) > 64 {
                return Err("ref must be 1 to 64 characters".to_string());
            }
            let text = required_string(map, "text")?;
            if char_len(text) > 20_000 {
                return Err("text must be at most 20000 characters".to_string());
            }
            Ok(ComputerAction::SetValue {
                reference: reference.to_string(),
                text: text.to_string(),
            })
        }
        "click" | "double_click" => {
            reject_unknown(map, &["type", "x", "y", "button"])?;
            let x = coordinate(map, "x")?;
            let y = coordinate(map, "y")?;
            let button = parse_button(map)?;
            if kind == "click" {
                Ok(ComputerAction::Click { x, y, button })
            } else {
                Ok(ComputerAction::DoubleClick { x, y, button })
            }
        }
        "move" => {
            reject_unknown(map, &["type", "x", "y"])?;
            Ok(ComputerAction::Move {
                x: coordinate(map, "x")?,
                y: coordinate(map, "y")?,
            })
        }
        "drag" => {
            reject_unknown(map, &["type", "path", "button"])?;
            let path_value = map
                .get("path")
                .ok_or_else(|| "path is required".to_string())?;
            let path_array = path_value
                .as_array()
                .ok_or_else(|| "path must be an array".to_string())?;
            if !(2..=64).contains(&path_array.len()) {
                return Err("path must contain 2 to 64 points".to_string());
            }
            let mut path = Vec::with_capacity(path_array.len());
            for point in path_array {
                let point = point
                    .as_object()
                    .ok_or_else(|| "each path point must be an object".to_string())?;
                reject_unknown(point, &["x", "y"])?;
                path.push((coordinate(point, "x")?, coordinate(point, "y")?));
            }
            Ok(ComputerAction::Drag {
                path,
                button: parse_button(map)?,
            })
        }
        "scroll" => {
            reject_unknown(map, &["type", "x", "y", "scroll_x", "scroll_y"])?;
            let x = coordinate(map, "x")?;
            let y = coordinate(map, "y")?;
            let scroll_x = match opt_i64(map, "scroll_x")? {
                Some(value) if (-10_000..=10_000).contains(&value) => Some(value),
                Some(_) => return Err("scroll_x must be between -10000 and 10000".to_string()),
                None => None,
            };
            let scroll_y = match opt_i64(map, "scroll_y")? {
                Some(value) if (-10_000..=10_000).contains(&value) => Some(value),
                Some(_) => return Err("scroll_y must be between -10000 and 10000".to_string()),
                None => None,
            };
            Ok(ComputerAction::Scroll {
                x,
                y,
                scroll_x,
                scroll_y,
            })
        }
        "type" => {
            reject_unknown(map, &["type", "text"])?;
            let text = required_string(map, "text")?;
            if char_len(text) > 4_000 {
                return Err("text must be at most 4000 characters".to_string());
            }
            Ok(ComputerAction::Type {
                text: text.to_string(),
            })
        }
        "keypress" => {
            reject_unknown(map, &["type", "keys"])?;
            let keys_value = map
                .get("keys")
                .ok_or_else(|| "keys is required".to_string())?;
            let keys_array = keys_value
                .as_array()
                .ok_or_else(|| "keys must be an array".to_string())?;
            if !(1..=6).contains(&keys_array.len()) {
                return Err("keys must contain 1 to 6 keys".to_string());
            }
            let mut keys = Vec::with_capacity(keys_array.len());
            for key in keys_array {
                let key = key
                    .as_str()
                    .ok_or_else(|| "each key must be a string".to_string())?;
                if char_len(key) > 20 {
                    return Err("each key must be at most 20 characters".to_string());
                }
                keys.push(key.to_string());
            }
            Ok(ComputerAction::Keypress { keys })
        }
        "focus" => {
            reject_unknown(map, &["type", "window"])?;
            Ok(ComputerAction::Focus {
                window: window_id_field(map, "window")?,
            })
        }
        "wait" => {
            reject_unknown(map, &["type", "ms"])?;
            let ms = match opt_u64(map, "ms")? {
                Some(ms) if ms <= 10_000 => ms,
                Some(_) => return Err("ms must be between 0 and 10000".to_string()),
                None => DEFAULT_WAIT_ACTION_MS,
            };
            Ok(ComputerAction::Wait { ms })
        }
        "read_clipboard" => {
            reject_unknown(map, &["type"])?;
            Ok(ComputerAction::ReadClipboard)
        }
        "write_clipboard" => {
            reject_unknown(map, &["type", "text"])?;
            let text = required_string(map, "text")?;
            if char_len(text) > 100_000 {
                return Err("text must be at most 100000 characters".to_string());
            }
            Ok(ComputerAction::WriteClipboard {
                text: text.to_string(),
            })
        }
        other => Err(format!("unknown action type: {other}")),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VerifyUntil {
    Foreground,
    WindowExists,
    WindowClosed,
    UiAppears,
    UiDisappears,
}

impl VerifyUntil {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "foreground" => Ok(Self::Foreground),
            "window_exists" => Ok(Self::WindowExists),
            "window_closed" => Ok(Self::WindowClosed),
            "ui_appears" => Ok(Self::UiAppears),
            "ui_disappears" => Ok(Self::UiDisappears),
            _ => Err(format!(
                "verify.until must be foreground, window_exists, window_closed, ui_appears or ui_disappears, got {value:?}"
            )),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Foreground => "foreground",
            Self::WindowExists => "window_exists",
            Self::WindowClosed => "window_closed",
            Self::UiAppears => "ui_appears",
            Self::UiDisappears => "ui_disappears",
        }
    }

    fn is_ui(self) -> bool {
        matches!(self, Self::UiAppears | Self::UiDisappears)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VerifyCapture {
    OnChange,
    Always,
    Never,
}

#[derive(Clone, Debug, PartialEq)]
struct VerifySpec {
    until: VerifyUntil,
    window: Option<u64>,
    match_text: Option<String>,
    role: Option<String>,
    timeout_ms: Option<u64>,
    capture: Option<VerifyCapture>,
}

fn parse_verify(value: &Value) -> Result<VerifySpec, String> {
    let map = value
        .as_object()
        .ok_or_else(|| "verify must be a JSON object".to_string())?;
    reject_unknown(
        map,
        &["until", "window", "match", "role", "timeout_ms", "capture"],
    )?;
    let until = VerifyUntil::parse(required_string(map, "until")?)?;
    let window = match opt_u64(map, "window")? {
        Some(id) if (1..=u64::from(u32::MAX)).contains(&id) => Some(id),
        Some(_) => return Err("verify.window must be between 1 and 4294967295".to_string()),
        None => None,
    };
    let match_text = match opt_string(map, "match")? {
        Some(text) if !text.is_empty() && char_len(text) <= 300 => Some(text.to_string()),
        Some(_) => return Err("verify.match must be 1 to 300 characters".to_string()),
        None => None,
    };
    let role = match opt_string(map, "role")? {
        Some(text) if !text.is_empty() && char_len(text) <= 100 => Some(text.to_string()),
        Some(_) => return Err("verify.role must be 1 to 100 characters".to_string()),
        None => None,
    };
    let timeout_ms = match opt_u64(map, "timeout_ms")? {
        Some(ms) if ms <= 10_000 => Some(ms),
        Some(_) => return Err("verify.timeout_ms must be between 0 and 10000".to_string()),
        None => None,
    };
    let capture = match opt_string(map, "capture")? {
        Some("on_change") => Some(VerifyCapture::OnChange),
        Some("always") => Some(VerifyCapture::Always),
        Some("never") => Some(VerifyCapture::Never),
        Some(other) => {
            return Err(format!(
                "verify.capture must be on_change, always or never, got {other:?}"
            ));
        }
        None => None,
    };
    if until == VerifyUntil::Foreground {
        if window.is_none() {
            return Err("foreground verification requires window".to_string());
        }
        if match_text.is_some() {
            return Err("match is not used by foreground verification".to_string());
        }
    } else {
        if match_text.is_none() {
            return Err(format!("{} verification requires match", until.name()));
        }
        if !until.is_ui() && window.is_some() {
            return Err("window is only used by foreground or UI verification".to_string());
        }
    }
    if !until.is_ui() && role.is_some() {
        return Err("role is only used by UI verification".to_string());
    }
    Ok(VerifySpec {
        until,
        window,
        match_text,
        role,
        timeout_ms,
        capture,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Crop {
    x: u64,
    y: u64,
    width: u64,
    height: u64,
}

fn parse_crop(value: &Value) -> Result<Crop, String> {
    let map = value
        .as_object()
        .ok_or_else(|| "captureCrop must be a JSON object".to_string())?;
    reject_unknown(map, &["x", "y", "width", "height"])?;
    let x = opt_u64(map, "x")?.ok_or_else(|| "captureCrop.x is required".to_string())?;
    let y = opt_u64(map, "y")?.ok_or_else(|| "captureCrop.y is required".to_string())?;
    let width =
        opt_u64(map, "width")?.ok_or_else(|| "captureCrop.width is required".to_string())?;
    let height =
        opt_u64(map, "height")?.ok_or_else(|| "captureCrop.height is required".to_string())?;
    if x > 100_000
        || y > 100_000
        || !(1..=100_000).contains(&width)
        || !(1..=100_000).contains(&height)
    {
        return Err("captureCrop is out of range".to_string());
    }
    Ok(Crop {
        x,
        y,
        width,
        height,
    })
}

#[derive(Debug)]
struct ComputerArgs {
    actions: Vec<ComputerAction>,
    frame_id: Option<u64>,
    verify: Option<VerifySpec>,
    capture_after: bool,
    capture_window: Option<u64>,
    capture_max_width: Option<u32>,
    capture_crop: Option<Crop>,
}

fn parse_computer_args(value: &Value) -> Result<ComputerArgs, String> {
    let map = value
        .as_object()
        .ok_or_else(|| "arguments must be a JSON object".to_string())?;
    reject_unknown(
        map,
        &[
            "actions",
            "frameId",
            "verify",
            "captureAfter",
            "captureWindow",
            "captureFull",
            "captureMaxWidth",
            "captureCrop",
        ],
    )?;
    let actions_value = map
        .get("actions")
        .ok_or_else(|| "actions is required".to_string())?;
    let actions_array = actions_value
        .as_array()
        .ok_or_else(|| "actions must be an array".to_string())?;
    if !(1..=20).contains(&actions_array.len()) {
        return Err("actions must contain 1 to 20 actions".to_string());
    }
    let actions = actions_array
        .iter()
        .map(parse_computer_action)
        .collect::<Result<Vec<_>, _>>()?;
    let frame_id = match opt_u64(map, "frameId")? {
        Some(id) if id >= 1 => Some(id),
        Some(_) => return Err("frameId must be at least 1".to_string()),
        None => None,
    };
    let verify = match map.get("verify") {
        Some(value) => Some(parse_verify(value)?),
        None => None,
    };
    let capture_after = opt_bool(map, "captureAfter")?.unwrap_or(false);
    let capture_window = match opt_u64(map, "captureWindow")? {
        Some(id) if (1..=u64::from(u32::MAX)).contains(&id) => Some(id),
        Some(_) => return Err("captureWindow must be between 1 and 4294967295".to_string()),
        None => None,
    };
    let capture_full = opt_bool(map, "captureFull")?.unwrap_or(false);
    let capture_max_width = match opt_u64(map, "captureMaxWidth")? {
        Some(width) if (320..=u64::from(MAX_SCREENSHOT_WIDTH)).contains(&width) => {
            Some(width as u32)
        }
        Some(_) => {
            return Err(format!(
                "captureMaxWidth must be between 320 and {MAX_SCREENSHOT_WIDTH}"
            ));
        }
        None => None,
    };
    let capture_crop = match map.get("captureCrop") {
        Some(value) => Some(parse_crop(value)?),
        None => None,
    };
    let verify_capture = verify.as_ref().and_then(|spec| spec.capture);
    let will_capture = capture_after
        || matches!(
            verify_capture,
            Some(VerifyCapture::Always) | Some(VerifyCapture::OnChange)
        );
    if !will_capture {
        for (name, present) in [
            ("captureWindow", capture_window.is_some()),
            ("captureFull", capture_full),
            ("captureMaxWidth", capture_max_width.is_some()),
            ("captureCrop", capture_crop.is_some()),
        ] {
            if present {
                return Err(format!(
                    "{name} requires captureAfter=true or verify.capture"
                ));
            }
        }
    }
    if capture_crop.is_some() && frame_id.is_none() {
        return Err("frameId is required with captureCrop".to_string());
    }
    let target_count = usize::from(capture_window.is_some())
        + usize::from(capture_full)
        + usize::from(capture_crop.is_some());
    if target_count > 1 {
        return Err(
            "captureWindow, captureFull=true, and captureCrop are mutually exclusive capture targets"
                .to_string(),
        );
    }
    let has_coordinate = actions.iter().any(ComputerAction::is_coordinate);
    if has_coordinate && frame_id.is_none() {
        return Err(
            "frameId is required for coordinate actions. Call observe first and use the returned frameId, or prefer a semantic ref action such as click_ref when available."
                .to_string(),
        );
    }
    Ok(ComputerArgs {
        actions,
        frame_id,
        verify,
        capture_after,
        capture_window,
        capture_max_width,
        capture_crop,
    })
}

impl CuaInner {
    fn computer(&self, arguments: &Value, capabilities: EffectiveCapabilities) -> ToolOutcome {
        let args = match parse_computer_args(arguments) {
            Ok(args) => args,
            Err(message) => return ToolOutcome::error(format!("INVALID_ARGUMENT: {message}")),
        };
        if !capabilities.control && !capabilities.clipboard_read && !capabilities.clipboard_write {
            return ToolOutcome::error(
                "TOOL_DISABLED: mouse and keyboard control is disabled and no clipboard permission is active.",
            );
        }
        if !capabilities.control && args.actions.iter().any(ComputerAction::requires_control) {
            return ToolOutcome::error(
                "TOOL_DISABLED: mouse and keyboard control is disabled by the current ComGu permissions. Ask the user to enable \"Control mouse and keyboard\" in the app, then retry.",
            );
        }
        if args
            .actions
            .iter()
            .any(|action| matches!(action, ComputerAction::ReadClipboard))
            && !capabilities.clipboard_read
        {
            return ToolOutcome::error(
                "TOOL_DISABLED: read_clipboard needs the Read the clipboard permission.",
            );
        }
        if args
            .actions
            .iter()
            .any(|action| matches!(action, ComputerAction::WriteClipboard { .. }))
            && !capabilities.clipboard_write
        {
            return ToolOutcome::error(
                "TOOL_DISABLED: write_clipboard needs the Replace clipboard text permission.",
            );
        }
        let verify_capture = args.verify.as_ref().and_then(|spec| spec.capture);
        let wants_capture = args.capture_after
            || matches!(
                verify_capture,
                Some(VerifyCapture::Always) | Some(VerifyCapture::OnChange)
            );
        if (args.verify.is_some() || wants_capture) && !capabilities.screen {
            return ToolOutcome::error(
                "TOOL_DISABLED: verification and result capture need the See the screen permission.",
            );
        }
        if args.capture_crop.is_some() {
            return ToolOutcome::error(
                "UNSUPPORTED: captureCrop is not supported by the wired CUA driver.",
            );
        }
        match self.computer_inner(&args) {
            Ok(outcome) => outcome,
            Err(message) => ToolOutcome::error(message),
        }
    }

    fn computer_inner(&self, args: &ComputerArgs) -> Result<ToolOutcome, String> {
        let has_coordinate = args.actions.iter().any(ComputerAction::is_coordinate);
        let frame = if has_coordinate {
            let frame_id = args.frame_id.ok_or_else(|| {
                "INVALID_ARGUMENT: frameId is required for coordinate actions.".to_string()
            })?;
            let frame = self.frame(frame_id).ok_or_else(|| {
                format!(
                    "STALE_FRAME: frame {frame_id} is no longer retained. Take a new screenshot or call observe again and point at the new frame."
                )
            })?;
            Some(frame)
        } else {
            None
        };
        let mut completed = 0usize;
        let mut routes: Vec<&'static str> = Vec::new();
        let mut clipboard_reads: Vec<String> = Vec::new();
        for (index, action) in args.actions.iter().enumerate() {
            let outcome: Result<Option<String>, String> = match action {
                ComputerAction::Wait { ms } => {
                    if *ms > 0 {
                        std::thread::sleep(Duration::from_millis(*ms));
                    }
                    Ok(None)
                }
                ComputerAction::ReadClipboard => self
                    .execute(Operation::ClipboardRead, json!({}))
                    .map(|payload| {
                        Some(
                            payload
                                .get("text")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                        )
                    }),
                ComputerAction::WriteClipboard { text } => self
                    .execute(Operation::ClipboardWrite, json!({"text": text}))
                    .map(|_| None),
                other => self.execute_action(other, frame.as_ref()),
            };
            match outcome {
                Ok(clipboard) => {
                    if let Some(text) = clipboard {
                        clipboard_reads.push(text);
                    }
                    routes.push(if matches!(action, ComputerAction::Wait { .. }) {
                        "local"
                    } else {
                        "driver"
                    });
                    completed += 1;
                }
                Err(message) => {
                    return Err(format!(
                        "PARTIAL_BATCH: completed_count={completed} failed_index={index}. {message}"
                    ));
                }
            }
        }
        let mut lines = vec![format!(
            "Done {completed}/{} via {}: {}.",
            args.actions.len(),
            route_summary(&routes),
            args.actions
                .iter()
                .map(ComputerAction::name)
                .collect::<Vec<_>>()
                .join(", ")
        )];
        let clipboard_lines = render_clipboard(&clipboard_reads);
        if !clipboard_lines.is_empty() {
            lines.push(clipboard_lines);
        }
        let mut verify_changed = false;
        if let Some(spec) = &args.verify {
            // The driver already acknowledged every action. A failed observation
            // must not look like a failed input batch that can be run again.
            let (detail, elapsed_ms, changed) = self.verify(spec).map_err(|message| {
                format!(
                    "POSTCONDITION_FAILED: completed_count={completed}. {message}. Do not replay the completed actions; observe the current state."
                )
            })?;
            verify_changed = changed;
            lines.push(format!(
                "Verified {} in {elapsed_ms} ms: {detail}.",
                spec.until.name()
            ));
        }
        let verify_capture = args.verify.as_ref().and_then(|spec| spec.capture);
        let capture_requested = args.capture_after
            || matches!(verify_capture, Some(VerifyCapture::Always))
            || (matches!(verify_capture, Some(VerifyCapture::OnChange)) && verify_changed);
        let mut image: Option<(String, String)> = None;
        if capture_requested {
            let target = match args.capture_window {
                Some(window_id) => FrameTarget::Window {
                    window_id,
                    pid: None,
                },
                None => FrameTarget::Desktop,
            };
            let mut payload = json!({"action": "screenshot"});
            if let FrameTarget::Window { window_id, .. } = target {
                payload["target"] = json!({"window": window_id});
            }
            if let Some(max_width) = args.capture_max_width {
                payload["max_width"] = json!(max_width);
            }
            let after_actions = |message: String| {
                format!(
                    "{message} completed_count={completed}. Do not replay the completed actions; request a fresh observation."
                )
            };
            let capture = self
                .execute_with_generation(Operation::Observe, payload)
                .map_err(after_actions)?;
            let (frame, data) = self
                .record_capture(&capture.payload, target, false, capture.generation)
                .ok_or_else(|| after_actions(INVALID_CAPTURE.to_string()))?;
            lines.push(format!(
                "Captured frame {}, {}x{}. Use this frame for the next coordinates.",
                frame.frame_id, frame.width, frame.height
            ));
            image = Some((data.to_string(), "image/png".to_string()));
        }
        let text = lines.join("\n");
        Ok(match image {
            Some((data, mime)) => ToolOutcome {
                content: vec![
                    ToolContent::Text(text),
                    ToolContent::Image {
                        data,
                        mime_type: mime,
                    },
                ],
                is_error: false,
                structured_content: None,
            },
            None => ToolOutcome::text(text),
        })
    }

    fn verify(&self, spec: &VerifySpec) -> Result<(String, u64, bool), String> {
        let started = Instant::now();
        let timeout_ms = spec
            .timeout_ms
            .unwrap_or(DEFAULT_VERIFY_TIMEOUT_MS)
            .min(10_000);
        let deadline = started + Duration::from_millis(timeout_ms);
        let needle = spec
            .match_text
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_lowercase();
        let mut changed = false;
        loop {
            match spec.until {
                VerifyUntil::Foreground => {
                    let payload =
                        self.execute(Operation::Observe, json!({"action": "list_windows"}))?;
                    let foreground =
                        payload
                            .get("windows")
                            .and_then(Value::as_array)
                            .and_then(|windows| {
                                windows.iter().find(|window| {
                                    window.get("foreground").and_then(Value::as_bool) == Some(true)
                                })
                            });
                    if foreground.and_then(window_id_of) == spec.window {
                        let elapsed = started.elapsed().as_millis() as u64;
                        return Ok((
                            format!("window {} is foreground", spec.window.unwrap_or(0)),
                            elapsed,
                            changed,
                        ));
                    }
                }
                VerifyUntil::WindowExists | VerifyUntil::WindowClosed => {
                    let payload =
                        self.execute(Operation::Observe, json!({"action": "list_windows"}))?;
                    let found =
                        payload
                            .get("windows")
                            .and_then(Value::as_array)
                            .and_then(|windows| {
                                windows.iter().find(|window| {
                                    window_title_of(window).to_lowercase().contains(&needle)
                                        || window_app_of(window).to_lowercase().contains(&needle)
                                })
                            });
                    let satisfied = match spec.until {
                        VerifyUntil::WindowExists => found.is_some(),
                        _ => found.is_none(),
                    };
                    if satisfied {
                        let elapsed = started.elapsed().as_millis() as u64;
                        let detail = match found {
                            Some(window) => format!(
                                "found window {} \"{}\"",
                                window_id_of(window).unwrap_or(0),
                                window_title_of(window)
                            ),
                            None => format!(
                                "no window matches {:?}",
                                spec.match_text.as_deref().unwrap_or("")
                            ),
                        };
                        return Ok((detail, elapsed, changed));
                    }
                }
                VerifyUntil::UiAppears | VerifyUntil::UiDisappears => {
                    let window_id = match spec.window {
                        Some(id) => Some(id),
                        None => self.foreground_window_id()?,
                    };
                    let present = match window_id {
                        Some(window_id) => {
                            match self.ui_present(window_id, &needle, spec.role.as_deref()) {
                                Ok(present) => present,
                                Err(message)
                                    if spec.until == VerifyUntil::UiDisappears
                                        && message.starts_with("WINDOW_NOT_FOUND:") =>
                                {
                                    false
                                }
                                Err(message) => return Err(message),
                            }
                        }
                        None => false,
                    };
                    let satisfied = match spec.until {
                        VerifyUntil::UiAppears => present,
                        _ => !present,
                    };
                    if satisfied {
                        let elapsed = started.elapsed().as_millis() as u64;
                        let detail = if present {
                            format!(
                                "found control matching {:?}",
                                spec.match_text.as_deref().unwrap_or("")
                            )
                        } else {
                            format!(
                                "no control matches {:?}",
                                spec.match_text.as_deref().unwrap_or("")
                            )
                        };
                        return Ok((detail, elapsed, changed));
                    }
                }
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "VERIFY_TIMEOUT: {} was not satisfied within {timeout_ms} ms",
                    spec.until.name()
                ));
            }
            changed = true;
            std::thread::sleep(Duration::from_millis(VERIFY_POLL_MS));
        }
    }

    fn foreground_window_id(&self) -> Result<Option<u64>, String> {
        let payload = self.execute(Operation::Observe, json!({"action": "list_windows"}))?;
        Ok(payload
            .get("windows")
            .and_then(Value::as_array)
            .and_then(|windows| {
                windows
                    .iter()
                    .find(|window| window.get("foreground").and_then(Value::as_bool) == Some(true))
                    .and_then(window_id_of)
            }))
    }

    fn ui_present(&self, window_id: u64, needle: &str, role: Option<&str>) -> Result<bool, String> {
        let payload = json!({
            "action": "get_window_state",
            "window_id": window_id,
            "include_accessibility_tree": true,
            "include_screenshot": false,
            "query": needle,
            "max_elements": 200,
        });
        let state = self.execute(Operation::Observe, payload)?;
        let elements = state.get("elements").and_then(Value::as_array);
        Ok(elements.is_some_and(|elements| {
            elements.iter().any(|element| {
                role.is_none_or(|role| {
                    element
                        .get("role")
                        .and_then(Value::as_str)
                        .is_some_and(|value| value.eq_ignore_ascii_case(role))
                })
            })
        }))
    }
}

fn action_request(
    action: &ComputerAction,
    frame: Option<&FrameInfo>,
) -> Result<GuiRequest, String> {
    match action {
        ComputerAction::ClickRef { reference } => Ok(click_ref_request(reference, "background")),
        ComputerAction::Click { x, y, button } => {
            let mut payload = json!({"action": "click", "x": x, "y": y});
            apply_button(&mut payload, *button);
            apply_frame(&mut payload, frame);
            Ok(GuiRequest::new(Operation::Control, payload))
        }
        ComputerAction::DoubleClick { x, y, button } => {
            let mut payload = json!({"action": "double_click", "x": x, "y": y});
            apply_button(&mut payload, *button);
            apply_frame(&mut payload, frame);
            Ok(GuiRequest::new(Operation::Control, payload))
        }
        ComputerAction::Move { x, y } => {
            let mut payload = json!({"action": "move", "x": x, "y": y});
            apply_frame(&mut payload, frame);
            Ok(GuiRequest::new(Operation::Control, payload))
        }
        ComputerAction::Drag { path, button } => {
            let points: Vec<Value> = path.iter().map(|(x, y)| json!({"x": x, "y": y})).collect();
            let mut payload = json!({"action": "drag", "path": points});
            apply_button(&mut payload, *button);
            apply_frame(&mut payload, frame);
            Ok(GuiRequest::new(Operation::Control, payload))
        }
        ComputerAction::Scroll {
            x,
            y,
            scroll_x,
            scroll_y,
        } => {
            let mut payload = json!({"action": "scroll", "x": x, "y": y});
            if let Some(value) = scroll_x {
                payload["scroll_x"] = json!(value);
            }
            if let Some(value) = scroll_y {
                payload["scroll_y"] = json!(value);
            }
            apply_frame(&mut payload, frame);
            Ok(GuiRequest::new(Operation::Control, payload))
        }
        ComputerAction::Type { text } => Ok(GuiRequest::new(
            Operation::Control,
            json!({"action": "type", "text": text}),
        )),
        ComputerAction::Keypress { keys } => Ok(GuiRequest::new(
            Operation::Control,
            json!({"action": "keypress", "keys": keys}),
        )),
        ComputerAction::Focus { window } => Ok(GuiRequest::new(
            Operation::Control,
            json!({"action": "focus", "window": window}),
        )),
        ComputerAction::SetValue { reference, text } => Ok(GuiRequest::new(
            Operation::Control,
            json!({"action": "set_value", "element_token": reference, "text": text}),
        )),
        ComputerAction::Wait { .. }
        | ComputerAction::ReadClipboard
        | ComputerAction::WriteClipboard { .. } => {
            Err("INTERNAL: local action reached the driver request builder".to_string())
        }
    }
}

fn click_ref_request(reference: &str, delivery_mode: &str) -> GuiRequest {
    GuiRequest::new(
        Operation::Control,
        json!({
            "action": "click",
            "element_token": reference,
            "delivery_mode": delivery_mode,
        }),
    )
}

fn click_ref_fallback(action: &ComputerAction, error: &CuaError) -> Option<GuiRequest> {
    let ComputerAction::ClickRef { reference } = action else {
        return None;
    };
    match error {
        CuaError::DriverRejected { code, .. }
            if matches!(
                code.as_str(),
                "BACKGROUND_UNAVAILABLE" | "BACKGROUND_OCCLUDED"
            ) =>
        {
            Some(click_ref_request(reference, "foreground"))
        }
        _ => None,
    }
}

fn apply_button(payload: &mut Value, button: Option<MouseButton>) {
    if let Some(button) = button {
        payload["button"] = json!(button.name());
    }
}

fn apply_frame(payload: &mut Value, frame: Option<&FrameInfo>) {
    let Some(frame) = frame else {
        return;
    };
    payload["coordinate_space"] = json!({"width": frame.width, "height": frame.height});
    if let FrameTarget::Window { window_id, .. } = frame.target {
        payload["target"] = json!({"window": window_id});
    }
}

fn route_summary(routes: &[&'static str]) -> String {
    let mut unique: Vec<&'static str> = Vec::new();
    for route in routes {
        if !unique.contains(route) {
            unique.push(route);
        }
    }
    if unique.is_empty() {
        "local".to_string()
    } else {
        unique.join("+")
    }
}

fn render_clipboard(reads: &[String]) -> String {
    let mut lines = Vec::new();
    let mut budget = MAX_CLIPBOARD_OUTPUT_CHARS;
    for (index, text) in reads.iter().enumerate() {
        if budget == 0 {
            lines.push(format!(
                "… {} more clipboard read(s) omitted by the output cap",
                reads.len() - index
            ));
            break;
        }
        let prefix = format!("Clipboard read {}: ", index + 1);
        let rendered = if text.is_empty() {
            "(empty)".to_string()
        } else {
            serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string())
        };
        let payload_cap = budget
            .saturating_sub(prefix.chars().count() + 80)
            .min(MAX_CLIPBOARD_LINE_CHARS);
        let payload = if char_len(&rendered) <= payload_cap {
            rendered
        } else {
            let truncated: String = rendered.chars().take(payload_cap).collect();
            format!(
                "{truncated}… [truncated; {} chars original]",
                char_len(text)
            )
        };
        let line = format!("{prefix}{payload}");
        let line: String = line.chars().take(budget).collect();
        budget = budget.saturating_sub(char_len(&line) + 1);
        lines.push(line);
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use comgu_cua_adapter::Cause;

    fn all_capabilities() -> EffectiveCapabilities {
        desktop_capabilities()
    }

    fn live(capabilities: EffectiveCapabilities) -> LiveContext {
        LiveContext { capabilities }
    }

    #[test]
    fn desktop_capabilities_enable_the_four_desktop_grants() {
        let capabilities = desktop_capabilities();
        assert!(capabilities.screen);
        assert!(capabilities.control);
        assert!(capabilities.clipboard_read);
        assert!(capabilities.clipboard_write);
        assert!(capabilities.read);
        assert!(capabilities.command);
        assert!(!crate::core_capabilities().screen);
        assert!(!crate::core_capabilities().control);
    }

    #[test]
    fn driver_path_rejects_symlinks_directories_and_non_executable_files() {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let base = std::env::var_os("COMGU_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!(
            "comgu-cua-driver-path-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("comgu-cua-driver");
        std::fs::write(&file, b"driver").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(!is_regular_driver_file(&file));
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(is_regular_driver_file(&file));
        assert!(!is_regular_driver_file(&dir));
        assert!(!is_regular_driver_file(&dir.join("missing")));
        #[cfg(unix)]
        {
            let link = dir.join("comgu-cua-driver-link");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            assert!(!is_regular_driver_file(&link));
        }
        #[cfg(windows)]
        {
            let link = dir.join("comgu-cua-driver-link.exe");
            if std::os::windows::fs::symlink_file(&file, &link).is_ok() {
                assert!(!is_regular_driver_file(&link));
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn observe_arguments_are_validated_strictly() {
        let args = parse_observe_args(&json!({})).unwrap();
        assert_eq!(args.what, ObserveWhat::Active);
        assert!(args.window.is_none());

        let args = parse_observe_args(&json!({"wait_for": "Installer"})).unwrap();
        assert_eq!(args.what, ObserveWhat::Window);
        assert_eq!(args.wait_for.as_deref(), Some("Installer"));

        let args = parse_observe_args(&json!({
            "what": "ui",
            "window": 7,
            "match": "Save",
            "max_elements": 10
        }))
        .unwrap();
        assert_eq!(args.what, ObserveWhat::Ui);
        assert_eq!(args.window, Some(7));
        assert_eq!(args.match_text.as_deref(), Some("Save"));
        assert_eq!(args.max_elements, Some(10));

        for (value, expected) in [
            (json!({"unknown": true}), "unknown field"),
            (json!({"what": "fly"}), "what must be"),
            (json!({"timeout_ms": 100}), "timeout_ms requires wait_for"),
            (json!({"window": 7}), "window is not used"),
            (
                json!({"what": "windows", "match": "x", "screenshot": true}),
                "screenshot=true",
            ),
            (
                json!({"what": "windows", "max_width": 800}),
                "max_width requires",
            ),
            (json!({"what": "window"}), "window is required"),
            (json!({"what": "ui"}), "window is required"),
            (
                json!({"wait_for": "x", "window": 7}),
                "window cannot be combined",
            ),
            (
                json!({"what": "active", "match": "x"}),
                "match is only used",
            ),
            (json!({"max_width": 100}), "max_width must be"),
            (json!({"max_elements": 0}), "max_elements must be"),
            (json!({"window": 0, "what": "window"}), "window must be"),
        ] {
            let error = parse_observe_args(&value).unwrap_err();
            assert!(error.contains(expected), "{value}: {error}");
        }
    }

    #[test]
    fn computer_arguments_are_validated_strictly() {
        let args = parse_computer_args(&json!({
            "actions": [{"type": "click_ref", "ref": "s00000001:0"}]
        }))
        .unwrap();
        assert_eq!(args.actions.len(), 1);
        assert!(args.frame_id.is_none());

        let args = parse_computer_args(&json!({
            "actions": [{"type": "click", "x": 10, "y": 20, "button": "right"}],
            "frameId": 3,
            "captureAfter": true,
            "captureWindow": 9,
            "captureMaxWidth": 800
        }))
        .unwrap();
        assert_eq!(args.frame_id, Some(3));
        assert!(args.capture_after);
        assert_eq!(args.capture_window, Some(9));
        assert_eq!(args.capture_max_width, Some(800));

        let args = parse_computer_args(&json!({
            "actions": [{"type": "wait", "ms": 5}],
            "verify": {"until": "window_exists", "match": "Done", "capture": "always"}
        }))
        .unwrap();
        assert_eq!(args.verify.unwrap().until, VerifyUntil::WindowExists);

        for (value, expected) in [
            (json!({}), "actions is required"),
            (json!({"actions": []}), "actions must contain"),
            (json!({"actions": [{"type": "fly"}]}), "unknown action type"),
            (
                json!({"actions": [{"type": "click", "x": 1, "y": 2}]}),
                "frameId is required",
            ),
            (
                json!({"actions": [{"type": "click_ref", "ref": "x", "extra": 1}]}),
                "unknown field",
            ),
            (
                json!({"actions": [{"type": "click_ref", "ref": ""}]}),
                "ref must be",
            ),
            (
                json!({"actions": [{"type": "click", "x": 1, "y": 2, "button": "side"}], "frameId": 1}),
                "button must be",
            ),
            (
                json!({"actions": [{"type": "drag", "path": [{"x": 1, "y": 2}]}], "frameId": 1}),
                "path must contain",
            ),
            (
                json!({"actions": [{"type": "wait", "ms": 20000}]}),
                "ms must be",
            ),
            (
                json!({"actions": [{"type": "wait"}], "captureWindow": 1}),
                "requires captureAfter",
            ),
            (
                json!({"actions": [{"type": "wait"}], "captureAfter": true, "captureCrop": {"x": 0, "y": 0, "width": 1, "height": 1}}),
                "frameId is required with captureCrop",
            ),
            (
                json!({"actions": [{"type": "wait"}], "captureAfter": true, "captureWindow": 1, "captureFull": true}),
                "mutually exclusive",
            ),
            (
                json!({"actions": [{"type": "wait"}], "verify": {"until": "foreground"}}),
                "foreground verification requires window",
            ),
            (
                json!({"actions": [{"type": "wait"}], "verify": {"until": "window_exists"}}),
                "window_exists verification requires match",
            ),
            (
                json!({"actions": [{"type": "wait"}], "verify": {"until": "window_exists", "match": "x", "role": "button"}}),
                "role is only used",
            ),
            (
                json!({"actions": [{"type": "wait"}], "verify": {"until": "foreground", "window": 1, "match": "x"}}),
                "match is not used",
            ),
            (
                json!({"actions": [{"type": "wait"}], "verify": {"until": "ui_appears", "match": "x", "window": 1, "role": "button"}}),
                "",
            ),
        ] {
            let result = parse_computer_args(&value);
            if expected.is_empty() {
                assert!(result.is_ok(), "{value}: {result:?}");
            } else {
                let error = result.unwrap_err();
                assert!(error.contains(expected), "{value}: {error}");
            }
        }
    }

    #[test]
    fn action_requests_map_to_driver_payloads() {
        let desktop_frame = FrameInfo {
            frame_id: 4,
            generation: 1,
            width: 800.0,
            height: 600.0,
            target: FrameTarget::Desktop,
        };
        let window_frame = FrameInfo {
            frame_id: 5,
            generation: 1,
            width: 400.0,
            height: 300.0,
            target: FrameTarget::Window {
                window_id: 9,
                pid: Some(12),
            },
        };
        let click = ComputerAction::Click {
            x: 10,
            y: 20,
            button: Some(MouseButton::Right),
        };
        let request = action_request(&click, Some(&desktop_frame)).unwrap();
        assert_eq!(request.operation, Operation::Control);
        assert_eq!(
            request.payload,
            json!({
                "action": "click",
                "x": 10,
                "y": 20,
                "button": "right",
                "coordinate_space": {"width": 800.0, "height": 600.0}
            })
        );
        let request = action_request(&click, Some(&window_frame)).unwrap();
        assert_eq!(request.payload["target"], json!({"window": 9}));
        assert_eq!(
            request.payload["coordinate_space"],
            json!({"width": 400.0, "height": 300.0})
        );

        let request = action_request(
            &ComputerAction::ClickRef {
                reference: "s00000001:0".to_string(),
            },
            None,
        )
        .unwrap();
        assert_eq!(
            request.payload,
            json!({
                "action": "click",
                "element_token": "s00000001:0",
                "delivery_mode": "background"
            })
        );

        let request = action_request(
            &ComputerAction::Drag {
                path: vec![(1, 2), (3, 4)],
                button: None,
            },
            Some(&desktop_frame),
        )
        .unwrap();
        assert_eq!(
            request.payload["path"],
            json!([{"x": 1, "y": 2}, {"x": 3, "y": 4}])
        );

        let request = action_request(
            &ComputerAction::Scroll {
                x: 5,
                y: 6,
                scroll_x: Some(-1),
                scroll_y: Some(2),
            },
            Some(&desktop_frame),
        )
        .unwrap();
        assert_eq!(request.payload["scroll_x"], json!(-1));
        assert_eq!(request.payload["scroll_y"], json!(2));

        let request = action_request(
            &ComputerAction::Keypress {
                keys: vec!["ctrl".to_string(), "s".to_string()],
            },
            None,
        )
        .unwrap();
        assert_eq!(
            request.payload,
            json!({"action": "keypress", "keys": ["ctrl", "s"]})
        );

        let request = action_request(&ComputerAction::Focus { window: 9 }, None).unwrap();
        assert_eq!(request.payload, json!({"action": "focus", "window": 9}));

        let request = action_request(
            &ComputerAction::SetValue {
                reference: "s00000001:0".to_string(),
                text: "x".to_string(),
            },
            None,
        )
        .unwrap();
        assert_eq!(
            request.payload,
            json!({"action": "set_value", "element_token": "s00000001:0", "text": "x"})
        );

        let click_ref = ComputerAction::ClickRef {
            reference: "s00000001:0".to_string(),
        };
        let fallback = click_ref_fallback(
            &click_ref,
            &CuaError::DriverRejected {
                code: "BACKGROUND_UNAVAILABLE".to_string(),
                message: "no invoke".to_string(),
            },
        )
        .unwrap();
        assert_eq!(
            fallback.payload,
            json!({
                "action": "click",
                "element_token": "s00000001:0",
                "delivery_mode": "foreground"
            })
        );
        assert!(
            click_ref_fallback(
                &click_ref,
                &CuaError::DriverRejected {
                    code: "BACKGROUND_OCCLUDED".to_string(),
                    message: "covered".to_string(),
                },
            )
            .is_some()
        );
        assert!(
            click_ref_fallback(
                &click_ref,
                &CuaError::DriverRejected {
                    code: "STALE_ELEMENT_TOKEN".to_string(),
                    message: "stale".to_string(),
                },
            )
            .is_none()
        );
        assert!(
            click_ref_fallback(
                &ComputerAction::Type {
                    text: "x".to_string(),
                },
                &CuaError::DriverRejected {
                    code: "BACKGROUND_UNAVAILABLE".to_string(),
                    message: "no".to_string(),
                },
            )
            .is_none()
        );
    }

    #[test]
    fn frame_store_retains_recent_frames_and_reports_stale() {
        let mut store = FrameStore::default();
        for frame_id in 1..=(MAX_RETAINED_FRAMES as u64 + 1) {
            store.record(FrameInfo {
                frame_id,
                generation: 1,
                width: 100.0,
                height: 50.0,
                target: FrameTarget::Desktop,
            });
        }
        assert!(store.get(1).is_none());
        assert!(store.get(2).is_some());
        assert!(store.get(MAX_RETAINED_FRAMES as u64 + 1).is_some());
    }

    #[test]
    fn window_state_result_records_the_frame_and_returns_image_content() {
        const WINDOW_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAZAAAAEsAQAAAADFzNhvAAAAJklEQVR42u3BMQEAAADCoPVPbQlPoAAAAAAAAAAAAAAAAAAAgKcBO8QAAfyeO9sAAAAASUVORK5CYII=";
        let backend = CuaDesktopBackend::new("Z:/definitely/missing/comgu-cua-driver.exe")
            .expect("adapter construction does not start the driver");
        let state = json!({
            "pid": 12,
            "window_id": 9,
            "app_name": "Notepad",
            "window_title": "Untitled",
            "window_bounds": {"x": 1.0, "y": 2.0, "width": 400.0, "height": 300.0},
            "snapshot_id": "s00000001",
            "elements": [{
                "element_index": 0,
                "role": "button",
                "depth": 1,
                "element_token": "s00000001:0",
                "label": "Save",
                "enabled": true,
                "is_password": false,
                "frame": {"x": 10.0, "y": 20.0, "w": 30.0, "h": 40.0}
            }],
            "screenshot": {
                "image_base64": WINDOW_PNG,
                "mime": "image/png",
                "width": 400,
                "height": 300,
                "frame_id": 7,
                "coordinate_space": {"width": 400, "height": 300}
            }
        });
        let result = backend.inner.window_state_result(&state, true, 1);
        assert!(result.body.contains("window: 9  Notepad  Untitled"));
        assert!(result.body.contains("frame: 7  400x300"));
        assert!(result.body.contains("s00000001:0  button \"Save\""));
        assert_eq!(
            result.image,
            Some((WINDOW_PNG.to_string(), "image/png".to_string()))
        );
        assert_eq!(
            backend.inner.frame(7),
            Some(FrameInfo {
                frame_id: 7,
                generation: 1,
                width: 400.0,
                height: 300.0,
                target: FrameTarget::Window {
                    window_id: 9,
                    pid: Some(12)
                }
            })
        );
        // The same raw ID from a later invalid response cannot preserve an old
        // coordinate mapping. A valid capture in the same generation can still
        // re-establish that ID and support intentional repeated clicks.
        let mut invalid = state.clone();
        invalid["screenshot"]["image_base64"] = json!("bad");
        let rejected = backend.inner.window_state_result(&invalid, true, 1);
        assert!(rejected.image.is_none());
        assert!(backend.inner.frame(7).is_none());
        assert!(
            backend
                .inner
                .window_state_result(&state, true, 1)
                .image
                .is_some()
        );
        assert_eq!(backend.inner.frame(7).unwrap().generation, 1);

        let restarted = backend.inner.window_state_result(&state, true, 2);
        assert!(restarted.body.contains("frame: 14  400x300"));
        assert!(backend.inner.frame(7).is_none());
        assert_eq!(backend.inner.frame(14).unwrap().generation, 2);
    }

    #[test]
    fn queued_desktop_call_checks_owner_authority_after_call_lock() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let backend =
            Arc::new(CuaDesktopBackend::new("Z:/definitely/missing/comgu-cua-driver.exe").unwrap());
        let granted = Arc::new(AtomicBool::new(true));
        let allowed = Arc::clone(&granted);
        let authority: DesktopOwnerAuthority = Arc::new(move || {
            if allowed.load(Ordering::Acquire) {
                all_capabilities()
            } else {
                EffectiveCapabilities::default()
            }
        });
        let lock = backend.inner.call_lock.lock().unwrap();
        let queued = Arc::clone(&backend);
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(0);
        let worker = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            queued.inner.call_with_authority(
                DesktopTool::Computer,
                &json!({"actions": [{"type": "wait", "ms": 0}]}),
                live(all_capabilities()),
                Some(authority),
            )
        });
        started_rx.recv().unwrap();
        granted.store(false, Ordering::Release);
        drop(lock);
        let result = worker.join().unwrap();
        assert!(result.is_error);
        assert!(
            matches!(&result.content[0], ToolContent::Text(text) if text.starts_with("TOOL_DISABLED:"))
        );
    }

    #[test]
    fn missing_driver_fails_closed_and_capability_refusals_precede_startup() {
        let backend = CuaDesktopBackend::new("Z:/definitely/missing/comgu-cua-driver.exe")
            .expect("adapter construction");
        let observe =
            backend
                .inner
                .call(DesktopTool::Observe, &json!({}), live(all_capabilities()));
        assert!(observe.is_error);
        let text = match &observe.content[0] {
            ToolContent::Text(text) => text.clone(),
            other => panic!("unexpected content: {other:?}"),
        };
        assert!(text.starts_with("TOOL_UNAVAILABLE:"), "{text}");

        let mut no_screen = all_capabilities();
        no_screen.screen = false;
        let observe = backend
            .inner
            .call(DesktopTool::Observe, &json!({}), live(no_screen));
        assert!(observe.is_error);
        assert_eq!(
            observe.content,
            vec![ToolContent::Text(
                "TOOL_DISABLED: screen observation was turned off.".to_string()
            )]
        );

        let mut no_desktop = all_capabilities();
        no_desktop.control = false;
        no_desktop.clipboard_read = false;
        no_desktop.clipboard_write = false;
        let computer = backend.inner.call(
            DesktopTool::Computer,
            &json!({"actions": [{"type": "wait", "ms": 0}]}),
            live(no_desktop),
        );
        assert!(computer.is_error);
        assert_eq!(
            computer.content,
            vec![ToolContent::Text(
                "TOOL_DISABLED: mouse and keyboard control is disabled and no clipboard permission is active.".to_string()
            )]
        );

        let mut clipboard_only = all_capabilities();
        clipboard_only.control = false;
        let computer = backend.inner.call(
            DesktopTool::Computer,
            &json!({"actions": [{"type": "click", "x": 1, "y": 2}], "frameId": 1}),
            live(clipboard_only),
        );
        assert!(computer.is_error);
        let text = match &computer.content[0] {
            ToolContent::Text(text) => text.clone(),
            other => panic!("unexpected content: {other:?}"),
        };
        assert!(
            text.starts_with("TOOL_DISABLED: mouse and keyboard control"),
            "{text}"
        );
    }

    #[test]
    fn desktop_backend_call_runs_on_a_blocking_task() {
        let backend = CuaDesktopBackend::new("Z:/definitely/missing/comgu-cua-driver.exe").unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let outcome = runtime.block_on(async {
            backend
                .call(DesktopToolCall {
                    tool: DesktopTool::Observe,
                    arguments: &json!({}),
                    request_id: None,
                    live: live(all_capabilities()),
                    owner_authority: None,
                })
                .await
        });
        assert!(outcome.is_error);
        let text = match &outcome.content[0] {
            ToolContent::Text(text) => text.clone(),
            other => panic!("unexpected content: {other:?}"),
        };
        assert!(text.starts_with("TOOL_UNAVAILABLE:"), "{text}");
    }

    #[test]
    fn cua_errors_map_to_fail_closed_tool_text() {
        assert!(
            cua_error_text(CuaError::NotStarted(Cause::StartupFailed))
                .starts_with("TOOL_UNAVAILABLE:")
        );
        assert!(
            cua_error_text(CuaError::Interrupted(Cause::DriverExited))
                .starts_with("TOOL_UNAVAILABLE:")
        );
        assert_eq!(
            cua_error_text(CuaError::DriverRejected {
                code: "DISPLAY_UNAVAILABLE".to_string(),
                message: "no display".to_string()
            }),
            "DISPLAY_UNAVAILABLE: no display"
        );
        assert!(
            cua_error_text(CuaError::Refused(Refusal::MissingGrant(
                CapabilitySet::SCREEN
            )))
            .starts_with("TOOL_DISABLED:")
        );
        assert!(
            cua_error_text(CuaError::Refused(Refusal::UnsupportedByDriver(
                CapabilitySet::CONTROL
            )))
            .starts_with("TOOL_UNAVAILABLE:")
        );
    }

    #[test]
    fn clipboard_rendering_is_bounded() {
        let reads = vec!["a".repeat(MAX_CLIPBOARD_LINE_CHARS + 100)];
        let rendered = render_clipboard(&reads);
        assert!(rendered.starts_with("Clipboard read 1: "));
        assert!(rendered.contains("truncated"));
        assert!(rendered.chars().count() <= MAX_CLIPBOARD_OUTPUT_CHARS);
        assert_eq!(
            render_clipboard(&["".to_string()]),
            "Clipboard read 1: (empty)"
        );
    }
}
