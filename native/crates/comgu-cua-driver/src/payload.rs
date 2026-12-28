//! Strict payload parsing and validation for the owned CUA driver.
//!
//! Every payload is a JSON object with a narrow, documented schema. Unknown
//! fields, wrong types, missing required fields and out-of-range values are
//! rejected before any platform call, so a malformed request never reaches
//! Win32/X11/AX and never has a side effect.

use serde::Deserialize;
use serde::de::{self, Deserializer};
use serde_json::Value;

use crate::DriverError;

pub const MAX_TEXT_CHARS: usize = 4_000;
pub const MAX_SET_VALUE_CHARS: usize = 20_000;
pub const MAX_CLIPBOARD_WRITE_CHARS: usize = 100_000;
pub const MAX_CLIPBOARD_READ_CHARS: usize = 64_000;
pub const MAX_WAIT_MS: u64 = 10_000;
pub const MAX_DRAG_DURATION_MS: u64 = 10_000;
pub const MAX_DRAG_STEPS: u64 = 200;
pub const MAX_DRAG_PATH_POINTS: usize = 64;
pub const MAX_SCROLL_AMOUNT: u64 = 50;
pub const MAX_SCROLL_DELTA: i64 = 10_000;
pub const MAX_KEYS: usize = 6;
pub const MAX_MODIFIERS: usize = 4;
pub const MAX_MENU_PATH: usize = 16;
pub const MAX_MENU_LABEL_CHARS: usize = 200;
pub const MAX_SESSION_LABEL_CHARS: usize = 200;
pub const DEFAULT_MAX_WIDTH: u32 = 1280;
pub const MAX_IMAGE_WIDTH: u32 = 2560;
pub const DEFAULT_MAX_ELEMENTS: u32 = 200;
pub const MAX_ELEMENTS: u32 = 1_000;
pub const DEFAULT_MAX_DEPTH: u32 = 12;
pub const MAX_DEPTH: u32 = 64;
pub const DEFAULT_TIMEOUT_MS: u32 = 1_000;
pub const MIN_TIMEOUT_MS: u32 = 100;
pub const MAX_TIMEOUT_MS: u32 = 10_000;
pub const MAX_QUERY_CHARS: usize = 300;

fn invalid(message: impl Into<String>) -> DriverError {
    DriverError::rejected("INVALID_ARGUMENT", message)
}

fn background_unavailable(message: &'static str) -> DriverError {
    DriverError::rejected("BACKGROUND_UNAVAILABLE", message)
}

/// Capture/input target. `"screen"` and `{"kind":"desktop","display_id":"primary"}`
/// both address the primary desktop; `{"window": id}` and
/// `{"kind":"window","pid":p,"window_id":id}` address one exact top-level window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Desktop,
    Window { window_id: u64, pid: Option<u32> },
}

impl<'de> Deserialize<'de> for Target {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        match value {
            Value::String(text) if text == "screen" => Ok(Self::Desktop),
            Value::Object(map) => {
                for key in map.keys() {
                    if !matches!(
                        key.as_str(),
                        "window" | "kind" | "pid" | "window_id" | "display_id"
                    ) {
                        return Err(de::Error::custom("unknown target field"));
                    }
                }
                if let Some(window) = map.get("window") {
                    if map.len() != 1 {
                        return Err(de::Error::custom(
                            "window target must contain only the window id",
                        ));
                    }
                    let window_id = window
                        .as_u64()
                        .filter(|id| *id > 0)
                        .ok_or_else(|| de::Error::custom("window id must be a positive integer"))?;
                    return Ok(Self::Window {
                        window_id,
                        pid: None,
                    });
                }
                let kind = map
                    .get("kind")
                    .and_then(Value::as_str)
                    .ok_or_else(|| de::Error::custom("target requires kind or window"))?;
                match kind {
                    "window" => {
                        if map.len() != 3 {
                            return Err(de::Error::custom(
                                "window target requires exactly kind, pid and window_id",
                            ));
                        }
                        let pid = map
                            .get("pid")
                            .and_then(Value::as_u64)
                            .and_then(|value| u32::try_from(value).ok())
                            .filter(|pid| *pid > 0)
                            .ok_or_else(|| de::Error::custom("target pid must be positive"))?;
                        let window_id = map
                            .get("window_id")
                            .and_then(Value::as_u64)
                            .filter(|id| *id > 0)
                            .ok_or_else(|| {
                                de::Error::custom("target window_id must be positive")
                            })?;
                        Ok(Self::Window {
                            window_id,
                            pid: Some(pid),
                        })
                    }
                    "desktop" => {
                        if map.len() != 2 {
                            return Err(de::Error::custom(
                                "desktop target requires exactly kind and display_id",
                            ));
                        }
                        let display =
                            map.get("display_id")
                                .and_then(Value::as_str)
                                .ok_or_else(|| {
                                    de::Error::custom("desktop target requires display_id")
                                })?;
                        if display != "primary" {
                            return Err(de::Error::custom("only display_id primary is supported"));
                        }
                        Ok(Self::Desktop)
                    }
                    _ => Err(de::Error::custom("unknown target kind")),
                }
            }
            _ => Err(de::Error::custom(
                "target must be \"screen\" or a target object",
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Left,
    Right,
    Middle,
}

impl Button {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Middle => "middle",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMode {
    Background,
    Foreground,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollDirection {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollBy {
    Line,
    Page,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// Pixel dimensions of a screenshot image the caller read coordinates from,
/// when a host or model client rescaled the image returned by the driver.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CoordinateSpace {
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScreenshotRequest {
    pub target: Target,
    pub max_width: Option<u32>,
    pub max_image_dimension: Option<u32>,
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListWindowsRequest {
    pub pid: Option<u32>,
    pub on_screen_only: bool,
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GetWindowStateRequest {
    pub pid: Option<u32>,
    pub window_id: u64,
    pub query: Option<String>,
    pub include_accessibility_tree: bool,
    pub include_screenshot: bool,
    pub max_elements: u32,
    pub max_depth: u32,
    pub max_image_dimension: Option<u32>,
    pub timeout_ms: u32,
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GetDesktopStateRequest {
    pub max_image_dimension: Option<u32>,
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MoveCursorRequest {
    pub x: f64,
    pub y: f64,
    pub target: Target,
    pub coordinate_space: Option<CoordinateSpace>,
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SetWindowFrameRequest {
    pub pid: Option<u32>,
    pub window_id: u64,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InvokeMenuRequest {
    pub pid: Option<u32>,
    pub window_id: u64,
    pub path: Vec<String>,
    pub delivery_mode: DeliveryMode,
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ClickPosition {
    Point { x: f64, y: f64 },
    ElementToken(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClickRequest {
    pub target: Target,
    pub position: ClickPosition,
    pub delivery_mode: DeliveryMode,
    pub button: Button,
    pub count: u32,
    pub coordinate_space: Option<CoordinateSpace>,
    pub session: Option<String>,
    /// Set by the action layer when the point came from a snapshot element
    /// token, so a background click must use the element's Invoke pattern
    /// rather than a raw window message.
    pub from_element: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DragRequest {
    pub points: Vec<Point>,
    pub target: Target,
    pub delivery_mode: DeliveryMode,
    pub duration_ms: u64,
    pub steps: u32,
    pub button: Button,
    pub modifiers: Vec<String>,
    pub coordinate_space: Option<CoordinateSpace>,
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScrollRequest {
    pub x: f64,
    pub y: f64,
    pub scroll_x: i32,
    pub scroll_y: i32,
    pub page: bool,
    pub target: Target,
    pub delivery_mode: DeliveryMode,
    pub coordinate_space: Option<CoordinateSpace>,
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeTextRequest {
    pub text: String,
    pub target: Target,
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SetValueRequest {
    pub element_token: String,
    pub text: String,
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PressKeyRequest {
    pub key: String,
    pub modifiers: Vec<String>,
    pub target: Target,
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HotkeyRequest {
    pub keys: Vec<String>,
    pub target: Target,
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FocusWindowRequest {
    pub window_id: u64,
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WaitRequest {
    pub ms: u64,
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionRequest {
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClipboardReadRequest {
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClipboardWriteRequest {
    pub text: String,
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Screenshot(ScreenshotRequest),
    ListWindows(ListWindowsRequest),
    ListApps { session: Option<String> },
    GetWindowState(GetWindowStateRequest),
    GetDesktopState(GetDesktopStateRequest),
    GetScreenSize { session: Option<String> },
    GetCursorPosition { session: Option<String> },
    MoveCursor(MoveCursorRequest),
    SetWindowFrame(SetWindowFrameRequest),
    InvokeMenu(InvokeMenuRequest),
    Click(ClickRequest),
    Drag(DragRequest),
    Scroll(ScrollRequest),
    TypeText(TypeTextRequest),
    SetValue(SetValueRequest),
    PressKey(PressKeyRequest),
    Hotkey(HotkeyRequest),
    FocusWindow(FocusWindowRequest),
    Wait(WaitRequest),
    StartSession(SessionRequest),
    GetSession(SessionRequest),
    ListSessions,
    EndSession(SessionRequest),
    ClipboardRead(ClipboardReadRequest),
    ClipboardWrite(ClipboardWriteRequest),
}

impl Action {
    #[must_use]
    pub fn session(&self) -> Option<&str> {
        match self {
            Self::Screenshot(request) => request.session.as_deref(),
            Self::ListWindows(request) => request.session.as_deref(),
            Self::ListApps { session } => session.as_deref(),
            Self::GetWindowState(request) => request.session.as_deref(),
            Self::GetDesktopState(request) => request.session.as_deref(),
            Self::GetScreenSize { session } => session.as_deref(),
            Self::GetCursorPosition { session } => session.as_deref(),
            Self::MoveCursor(request) => request.session.as_deref(),
            Self::SetWindowFrame(request) => request.session.as_deref(),
            Self::InvokeMenu(request) => request.session.as_deref(),
            Self::Click(request) => request.session.as_deref(),
            Self::Drag(request) => request.session.as_deref(),
            Self::Scroll(request) => request.session.as_deref(),
            Self::TypeText(request) => request.session.as_deref(),
            Self::SetValue(request) => request.session.as_deref(),
            Self::PressKey(request) => request.session.as_deref(),
            Self::Hotkey(request) => request.session.as_deref(),
            Self::FocusWindow(request) => request.session.as_deref(),
            Self::Wait(request) => request.session.as_deref(),
            Self::StartSession(_)
            | Self::GetSession(_)
            | Self::ListSessions
            | Self::EndSession(_) => None,
            Self::ClipboardRead(request) => request.session.as_deref(),
            Self::ClipboardWrite(request) => request.session.as_deref(),
        }
    }
}

fn split_action(payload: &Value) -> Result<(String, Value), DriverError> {
    let object = payload
        .as_object()
        .ok_or_else(|| invalid("payload must be a JSON object"))?;
    let action = object
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("payload requires a string action"))?
        .to_string();
    let mut rest = object.clone();
    rest.remove("action");
    Ok((action, Value::Object(rest)))
}

fn parse_rest<T: for<'de> Deserialize<'de>>(rest: Value) -> Result<T, DriverError> {
    serde_json::from_value(rest).map_err(|error| {
        let message = error.to_string();
        if message.contains("unknown field") {
            invalid("payload contains an unknown field")
        } else if message.contains("missing field") {
            invalid("payload is missing a required field")
        } else if message.contains("invalid type") {
            invalid("payload field has the wrong type")
        } else {
            invalid("payload does not match the action schema")
        }
    })
}

fn validate_session_label(label: &Option<String>) -> Result<(), DriverError> {
    if let Some(label) = label {
        if label.is_empty() || label.chars().count() > MAX_SESSION_LABEL_CHARS {
            return Err(invalid("session label must be 1 to 200 characters"));
        }
        if label.chars().any(char::is_control) {
            return Err(invalid("session label must not contain control characters"));
        }
    }
    Ok(())
}

fn validate_coord(value: f64, name: &'static str) -> Result<(), DriverError> {
    if !value.is_finite() || value.abs() > 1_000_000.0 {
        return Err(invalid(format!("{name} must be a finite coordinate")));
    }
    Ok(())
}

fn validate_positive_size(value: f64, name: &'static str) -> Result<(), DriverError> {
    if !value.is_finite() || value <= 0.0 || value > 100_000.0 {
        return Err(invalid(format!("{name} must be a positive finite size")));
    }
    Ok(())
}

fn validate_target(target: &Target) -> Result<(), DriverError> {
    if let Target::Window { window_id, pid } = target {
        if *window_id == 0 {
            return Err(invalid("window id must be positive"));
        }
        if *pid == Some(0) {
            return Err(invalid("pid must be positive"));
        }
    }
    Ok(())
}

fn validate_max_width(value: Option<u32>) -> Result<(), DriverError> {
    if let Some(width) = value {
        if !(1..=MAX_IMAGE_WIDTH).contains(&width) {
            return Err(invalid("max_width must be between 1 and 2560"));
        }
    }
    Ok(())
}

fn validate_max_image_dimension(value: Option<u32>) -> Result<(), DriverError> {
    if let Some(dimension) = value {
        if dimension > MAX_IMAGE_WIDTH {
            return Err(invalid("max_image_dimension must be between 0 and 2560"));
        }
    }
    Ok(())
}

fn validate_text(text: &str, max_chars: usize, name: &'static str) -> Result<(), DriverError> {
    if text.chars().count() > max_chars {
        return Err(invalid(format!("{name} exceeds {max_chars} characters")));
    }
    Ok(())
}

/// Key names accepted by `press_key`, `hotkey` and `keypress`.
#[must_use]
pub fn is_valid_key_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "CTRL"
            | "CONTROL"
            | "ALT"
            | "SHIFT"
            | "WIN"
            | "SUPER"
            | "CMD"
            | "ENTER"
            | "RETURN"
            | "TAB"
            | "ESC"
            | "ESCAPE"
            | "SPACE"
            | "BACKSPACE"
            | "DELETE"
            | "DEL"
            | "INSERT"
            | "HOME"
            | "END"
            | "PAGEUP"
            | "PAGEDOWN"
            | "UP"
            | "DOWN"
            | "LEFT"
            | "RIGHT"
            | "PRINTSCREEN"
            | "CAPSLOCK"
            | "F1"
            | "F2"
            | "F3"
            | "F4"
            | "F5"
            | "F6"
            | "F7"
            | "F8"
            | "F9"
            | "F10"
            | "F11"
            | "F12"
    ) {
        return true;
    }
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(ch), None) => ch.is_ascii_graphic(),
        _ => false,
    }
}

fn validate_key_list(
    keys: &[String],
    min: usize,
    max: usize,
    name: &'static str,
) -> Result<(), DriverError> {
    if keys.len() < min || keys.len() > max {
        return Err(invalid(format!("{name} must contain {min} to {max} keys")));
    }
    for key in keys {
        if key.is_empty() || key.chars().count() > 20 || !is_valid_key_name(key) {
            return Err(invalid("unknown key name"));
        }
    }
    Ok(())
}

fn validate_modifiers(modifiers: &[String]) -> Result<(), DriverError> {
    if modifiers.len() > MAX_MODIFIERS {
        return Err(invalid("too many modifiers"));
    }
    for modifier in modifiers {
        let upper = modifier.to_ascii_uppercase();
        if !matches!(
            upper.as_str(),
            "CTRL" | "CONTROL" | "ALT" | "SHIFT" | "WIN" | "SUPER" | "CMD"
        ) {
            return Err(invalid("modifier must be ctrl, alt, shift or win"));
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScreenshotRaw {
    #[serde(default)]
    target: Option<Target>,
    #[serde(default)]
    max_width: Option<u32>,
    #[serde(default)]
    max_image_dimension: Option<u32>,
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListWindowsRaw {
    #[serde(default)]
    pid: Option<u32>,
    #[serde(default)]
    on_screen_only: Option<bool>,
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GetWindowStateRaw {
    #[serde(default)]
    pid: Option<u32>,
    window_id: u64,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    include_accessibility_tree: Option<bool>,
    #[serde(default)]
    include_screenshot: Option<bool>,
    #[serde(default)]
    max_elements: Option<u32>,
    #[serde(default)]
    max_depth: Option<u32>,
    #[serde(default)]
    max_image_dimension: Option<u32>,
    #[serde(default)]
    timeout_ms: Option<u32>,
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GetDesktopStateRaw {
    #[serde(default)]
    max_image_dimension: Option<u32>,
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionOnlyRaw {
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CoordinateSpaceRaw {
    width: f64,
    height: f64,
}

fn parse_coordinate_space(
    raw: Option<CoordinateSpaceRaw>,
) -> Result<Option<CoordinateSpace>, DriverError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    if !raw.width.is_finite() || raw.width <= 0.0 || raw.width > 100_000.0 {
        return Err(invalid(
            "coordinate_space.width must be a positive finite number",
        ));
    }
    if !raw.height.is_finite() || raw.height <= 0.0 || raw.height > 100_000.0 {
        return Err(invalid(
            "coordinate_space.height must be a positive finite number",
        ));
    }
    Ok(Some(CoordinateSpace {
        width: raw.width,
        height: raw.height,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveCursorRaw {
    x: f64,
    y: f64,
    #[serde(default)]
    target: Option<Target>,
    #[serde(default)]
    coordinate_space: Option<CoordinateSpaceRaw>,
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetWindowFrameRaw {
    #[serde(default)]
    pid: Option<u32>,
    window_id: u64,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InvokeMenuRaw {
    #[serde(default)]
    pid: Option<u32>,
    window_id: u64,
    path: Vec<String>,
    #[serde(default)]
    delivery_mode: Option<DeliveryMode>,
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClickRaw {
    #[serde(default)]
    target: Option<Target>,
    #[serde(default)]
    x: Option<f64>,
    #[serde(default)]
    y: Option<f64>,
    #[serde(default)]
    element_token: Option<String>,
    #[serde(default)]
    delivery_mode: Option<DeliveryMode>,
    #[serde(default)]
    button: Option<Button>,
    #[serde(default)]
    count: Option<u32>,
    #[serde(default)]
    coordinate_space: Option<CoordinateSpaceRaw>,
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DragRaw {
    #[serde(default)]
    from_x: Option<f64>,
    #[serde(default)]
    from_y: Option<f64>,
    #[serde(default)]
    to_x: Option<f64>,
    #[serde(default)]
    to_y: Option<f64>,
    #[serde(default)]
    path: Option<Vec<PointRaw>>,
    #[serde(default)]
    target: Option<Target>,
    #[serde(default)]
    duration_ms: Option<u64>,
    #[serde(default)]
    steps: Option<u64>,
    #[serde(default)]
    button: Option<Button>,
    #[serde(default)]
    modifier: Option<Vec<String>>,
    #[serde(default)]
    delivery_mode: Option<DeliveryMode>,
    #[serde(default)]
    coordinate_space: Option<CoordinateSpaceRaw>,
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PointRaw {
    x: f64,
    y: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScrollRaw {
    x: f64,
    y: f64,
    #[serde(default)]
    direction: Option<ScrollDirection>,
    #[serde(default)]
    amount: Option<u64>,
    #[serde(default)]
    by: Option<ScrollBy>,
    #[serde(default)]
    scroll_x: Option<i64>,
    #[serde(default)]
    scroll_y: Option<i64>,
    #[serde(default)]
    target: Option<Target>,
    #[serde(default)]
    delivery_mode: Option<DeliveryMode>,
    #[serde(default)]
    coordinate_space: Option<CoordinateSpaceRaw>,
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TypeTextRaw {
    text: String,
    #[serde(default)]
    target: Option<Target>,
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetValueRaw {
    element_token: String,
    text: String,
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PressKeyRaw {
    key: String,
    #[serde(default)]
    modifiers: Option<Vec<String>>,
    #[serde(default)]
    target: Option<Target>,
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HotkeyRaw {
    keys: Vec<String>,
    #[serde(default)]
    target: Option<Target>,
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FocusWindowRaw {
    window: u64,
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WaitRaw {
    #[serde(default)]
    ms: Option<u64>,
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClipboardReadRaw {
    #[serde(default)]
    include_text: Option<bool>,
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClipboardWriteRaw {
    text: String,
    #[serde(default)]
    session: Option<String>,
}

fn parse_screenshot(rest: Value) -> Result<Action, DriverError> {
    let raw: ScreenshotRaw = parse_rest(rest)?;
    validate_max_width(raw.max_width)?;
    validate_max_image_dimension(raw.max_image_dimension)?;
    if raw.max_width.is_some() && raw.max_image_dimension.is_some() {
        return Err(invalid(
            "max_width and max_image_dimension cannot be combined",
        ));
    }
    validate_session_label(&raw.session)?;
    let target = raw.target.unwrap_or(Target::Desktop);
    validate_target(&target)?;
    Ok(Action::Screenshot(ScreenshotRequest {
        target,
        max_width: raw.max_width,
        max_image_dimension: raw.max_image_dimension,
        session: raw.session,
    }))
}

fn parse_list_windows(rest: Value) -> Result<Action, DriverError> {
    let raw: ListWindowsRaw = parse_rest(rest)?;
    if raw.pid == Some(0) {
        return Err(invalid("pid must be positive"));
    }
    validate_session_label(&raw.session)?;
    Ok(Action::ListWindows(ListWindowsRequest {
        pid: raw.pid,
        on_screen_only: raw.on_screen_only.unwrap_or(false),
        session: raw.session,
    }))
}

fn parse_get_window_state(rest: Value) -> Result<Action, DriverError> {
    let raw: GetWindowStateRaw = parse_rest(rest)?;
    if raw.window_id == 0 {
        return Err(invalid("window_id must be positive"));
    }
    if raw.pid == Some(0) {
        return Err(invalid("pid must be positive"));
    }
    if let Some(query) = &raw.query {
        if query.chars().count() > MAX_QUERY_CHARS {
            return Err(invalid("query exceeds 300 characters"));
        }
    }
    let max_elements = raw.max_elements.unwrap_or(DEFAULT_MAX_ELEMENTS);
    if !(1..=MAX_ELEMENTS).contains(&max_elements) {
        return Err(invalid("max_elements must be between 1 and 1000"));
    }
    let max_depth = raw.max_depth.unwrap_or(DEFAULT_MAX_DEPTH);
    if !(1..=MAX_DEPTH).contains(&max_depth) {
        return Err(invalid("max_depth must be between 1 and 64"));
    }
    let timeout_ms = raw.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&timeout_ms) {
        return Err(invalid("timeout_ms must be between 100 and 10000"));
    }
    validate_max_image_dimension(raw.max_image_dimension)?;
    validate_session_label(&raw.session)?;
    let include_accessibility_tree = raw.include_accessibility_tree.unwrap_or(true);
    let include_screenshot = raw.include_screenshot.unwrap_or(true);
    if !include_accessibility_tree && !include_screenshot {
        return Err(invalid(
            "window observation requires accessibility or screenshot capture",
        ));
    }
    Ok(Action::GetWindowState(GetWindowStateRequest {
        pid: raw.pid,
        window_id: raw.window_id,
        query: raw.query,
        include_accessibility_tree,
        include_screenshot,
        max_elements,
        max_depth,
        max_image_dimension: raw.max_image_dimension,
        timeout_ms,
        session: raw.session,
    }))
}

fn parse_get_desktop_state(rest: Value) -> Result<Action, DriverError> {
    let raw: GetDesktopStateRaw = parse_rest(rest)?;
    validate_max_image_dimension(raw.max_image_dimension)?;
    validate_session_label(&raw.session)?;
    Ok(Action::GetDesktopState(GetDesktopStateRequest {
        max_image_dimension: raw.max_image_dimension,
        session: raw.session,
    }))
}

fn parse_session_only(rest: Value) -> Result<SessionRequest, DriverError> {
    let raw: SessionOnlyRaw = parse_rest(rest)?;
    validate_session_label(&raw.session)?;
    Ok(SessionRequest {
        session: raw.session,
    })
}

fn parse_move_cursor(rest: Value) -> Result<Action, DriverError> {
    let raw: MoveCursorRaw = parse_rest(rest)?;
    validate_coord(raw.x, "x")?;
    validate_coord(raw.y, "y")?;
    let coordinate_space = parse_coordinate_space(raw.coordinate_space)?;
    validate_session_label(&raw.session)?;
    let target = raw.target.unwrap_or(Target::Desktop);
    validate_target(&target)?;
    Ok(Action::MoveCursor(MoveCursorRequest {
        x: raw.x,
        y: raw.y,
        target,
        coordinate_space,
        session: raw.session,
    }))
}

fn parse_set_window_frame(rest: Value) -> Result<Action, DriverError> {
    let raw: SetWindowFrameRaw = parse_rest(rest)?;
    if raw.window_id == 0 {
        return Err(invalid("window_id must be positive"));
    }
    if raw.pid == Some(0) {
        return Err(invalid("pid must be positive"));
    }
    validate_coord(raw.x, "x")?;
    validate_coord(raw.y, "y")?;
    validate_positive_size(raw.width, "width")?;
    validate_positive_size(raw.height, "height")?;
    validate_session_label(&raw.session)?;
    Ok(Action::SetWindowFrame(SetWindowFrameRequest {
        pid: raw.pid,
        window_id: raw.window_id,
        x: raw.x,
        y: raw.y,
        width: raw.width,
        height: raw.height,
        session: raw.session,
    }))
}

fn parse_invoke_menu(rest: Value) -> Result<Action, DriverError> {
    let raw: InvokeMenuRaw = parse_rest(rest)?;
    if raw.window_id == 0 {
        return Err(invalid("window_id must be positive"));
    }
    if raw.pid == Some(0) {
        return Err(invalid("pid must be positive"));
    }
    if raw.path.is_empty() || raw.path.len() > MAX_MENU_PATH {
        return Err(invalid("menu path must contain 1 to 16 labels"));
    }
    let mut path = Vec::with_capacity(raw.path.len());
    for label in raw.path {
        let trimmed = label.trim();
        if trimmed.is_empty() || trimmed.chars().count() > MAX_MENU_LABEL_CHARS {
            return Err(invalid("menu label must be 1 to 200 characters"));
        }
        path.push(trimmed.to_string());
    }
    validate_session_label(&raw.session)?;
    Ok(Action::InvokeMenu(InvokeMenuRequest {
        pid: raw.pid,
        window_id: raw.window_id,
        path,
        delivery_mode: raw.delivery_mode.unwrap_or(DeliveryMode::Background),
        session: raw.session,
    }))
}

fn parse_click(rest: Value) -> Result<Action, DriverError> {
    let raw: ClickRaw = parse_rest(rest)?;
    validate_session_label(&raw.session)?;
    let has_explicit_target = raw.target.is_some();
    let target = raw.target.unwrap_or(Target::Desktop);
    validate_target(&target)?;
    let coordinate_space = parse_coordinate_space(raw.coordinate_space)?;
    let position = match (raw.x, raw.y, raw.element_token) {
        (Some(x), Some(y), None) => {
            validate_coord(x, "x")?;
            validate_coord(y, "y")?;
            ClickPosition::Point { x, y }
        }
        (None, None, Some(token)) => {
            if coordinate_space.is_some() {
                return Err(invalid(
                    "coordinate_space requires x and y coordinates, not element_token",
                ));
            }
            if token.is_empty() || token.len() > 64 {
                return Err(invalid("element_token is invalid"));
            }
            if matches!(target, Target::Desktop) && has_explicit_target {
                return Err(invalid("element clicks require an exact window target"));
            }
            ClickPosition::ElementToken(token)
        }
        _ => return Err(invalid("click requires exactly x and y, or element_token")),
    };
    let count = raw.count.unwrap_or(1);
    if !(1..=3).contains(&count) {
        return Err(invalid("click count must be between 1 and 3"));
    }
    let delivery_mode = raw.delivery_mode.unwrap_or(DeliveryMode::Foreground);
    if matches!(&position, ClickPosition::Point { .. })
        && matches!(target, Target::Desktop)
        && delivery_mode == DeliveryMode::Background
    {
        return Err(background_unavailable(
            "desktop clicks require delivery_mode foreground",
        ));
    }
    Ok(Action::Click(ClickRequest {
        target,
        position,
        delivery_mode,
        button: raw.button.unwrap_or(Button::Left),
        count,
        coordinate_space,
        session: raw.session,
        from_element: false,
    }))
}

fn parse_drag(rest: Value) -> Result<Action, DriverError> {
    let raw: DragRaw = parse_rest(rest)?;
    validate_session_label(&raw.session)?;
    let target = raw.target.unwrap_or(Target::Desktop);
    validate_target(&target)?;
    let coordinate_space = parse_coordinate_space(raw.coordinate_space)?;
    let points = match (raw.path, raw.from_x, raw.from_y, raw.to_x, raw.to_y) {
        (Some(path), None, None, None, None) => {
            if path.len() < 2 || path.len() > MAX_DRAG_PATH_POINTS {
                return Err(invalid("drag path must contain 2 to 64 points"));
            }
            let mut points = Vec::with_capacity(path.len());
            for point in path {
                validate_coord(point.x, "x")?;
                validate_coord(point.y, "y")?;
                points.push(Point {
                    x: point.x,
                    y: point.y,
                });
            }
            points
        }
        (None, Some(from_x), Some(from_y), Some(to_x), Some(to_y)) => {
            validate_coord(from_x, "from_x")?;
            validate_coord(from_y, "from_y")?;
            validate_coord(to_x, "to_x")?;
            validate_coord(to_y, "to_y")?;
            vec![
                Point {
                    x: from_x,
                    y: from_y,
                },
                Point { x: to_x, y: to_y },
            ]
        }
        _ => {
            return Err(invalid(
                "drag requires from_x/from_y/to_x/to_y or a path of 2 to 64 points",
            ));
        }
    };
    let duration_ms = raw.duration_ms.unwrap_or(0);
    if duration_ms > MAX_DRAG_DURATION_MS {
        return Err(invalid("duration_ms must be between 0 and 10000"));
    }
    let steps = raw.steps.unwrap_or(12);
    if !(1..=MAX_DRAG_STEPS).contains(&steps) {
        return Err(invalid("steps must be between 1 and 200"));
    }
    let modifiers = raw.modifier.unwrap_or_default();
    validate_modifiers(&modifiers)?;
    let delivery_mode = raw.delivery_mode.unwrap_or(DeliveryMode::Foreground);
    if matches!(target, Target::Desktop) && delivery_mode == DeliveryMode::Background {
        return Err(background_unavailable(
            "desktop drags require delivery_mode foreground",
        ));
    }
    Ok(Action::Drag(DragRequest {
        points,
        target,
        delivery_mode,
        duration_ms,
        steps: u32::try_from(steps).map_err(|_| invalid("steps is out of range"))?,
        button: raw.button.unwrap_or(Button::Left),
        modifiers,
        coordinate_space,
        session: raw.session,
    }))
}

fn parse_scroll(rest: Value) -> Result<Action, DriverError> {
    let raw: ScrollRaw = parse_rest(rest)?;
    validate_session_label(&raw.session)?;
    validate_coord(raw.x, "x")?;
    validate_coord(raw.y, "y")?;
    let target = raw.target.unwrap_or(Target::Desktop);
    validate_target(&target)?;
    let coordinate_space = parse_coordinate_space(raw.coordinate_space)?;
    let delivery_mode = raw.delivery_mode.unwrap_or(DeliveryMode::Foreground);
    if matches!(target, Target::Desktop) && delivery_mode == DeliveryMode::Background {
        return Err(background_unavailable(
            "desktop scrolls require delivery_mode foreground",
        ));
    }
    let (scroll_x, scroll_y, page) = if let Some(direction) = raw.direction {
        if raw.scroll_x.is_some() || raw.scroll_y.is_some() {
            return Err(invalid(
                "direction cannot be combined with scroll_x/scroll_y",
            ));
        }
        let amount = raw.amount.unwrap_or(1);
        if !(1..=MAX_SCROLL_AMOUNT).contains(&amount) {
            return Err(invalid("scroll amount must be between 1 and 50"));
        }
        let amount = i32::try_from(amount).map_err(|_| invalid("scroll amount is out of range"))?;
        let (x, y) = match direction {
            ScrollDirection::Up => (0, -amount),
            ScrollDirection::Down => (0, amount),
            ScrollDirection::Left => (-amount, 0),
            ScrollDirection::Right => (amount, 0),
        };
        (x, y, matches!(raw.by, Some(ScrollBy::Page)))
    } else {
        if raw.amount.is_some() || raw.by.is_some() {
            return Err(invalid("amount and by require direction"));
        }
        let x = raw.scroll_x.unwrap_or(0);
        let y = raw.scroll_y.unwrap_or(0);
        if x.abs() > MAX_SCROLL_DELTA || y.abs() > MAX_SCROLL_DELTA {
            return Err(invalid("scroll delta must be between -10000 and 10000"));
        }
        (
            i32::try_from(x).map_err(|_| invalid("scroll_x is out of range"))?,
            i32::try_from(y).map_err(|_| invalid("scroll_y is out of range"))?,
            false,
        )
    };
    Ok(Action::Scroll(ScrollRequest {
        x: raw.x,
        y: raw.y,
        scroll_x,
        scroll_y,
        page,
        target,
        delivery_mode,
        coordinate_space,
        session: raw.session,
    }))
}

fn parse_type_text(rest: Value) -> Result<Action, DriverError> {
    let raw: TypeTextRaw = parse_rest(rest)?;
    validate_text(&raw.text, MAX_TEXT_CHARS, "text")?;
    validate_session_label(&raw.session)?;
    let target = raw.target.unwrap_or(Target::Desktop);
    validate_target(&target)?;
    Ok(Action::TypeText(TypeTextRequest {
        text: raw.text,
        target,
        session: raw.session,
    }))
}

fn parse_set_value(rest: Value) -> Result<Action, DriverError> {
    let raw: SetValueRaw = parse_rest(rest)?;
    if raw.element_token.is_empty() || raw.element_token.len() > 64 {
        return Err(invalid("element_token is invalid"));
    }
    validate_text(&raw.text, MAX_SET_VALUE_CHARS, "text")?;
    validate_session_label(&raw.session)?;
    Ok(Action::SetValue(SetValueRequest {
        element_token: raw.element_token,
        text: raw.text,
        session: raw.session,
    }))
}

fn parse_press_key(rest: Value) -> Result<Action, DriverError> {
    let raw: PressKeyRaw = parse_rest(rest)?;
    if raw.key.is_empty() || raw.key.chars().count() > 20 || !is_valid_key_name(&raw.key) {
        return Err(invalid("unknown key name"));
    }
    let modifiers = raw.modifiers.unwrap_or_default();
    validate_modifiers(&modifiers)?;
    validate_session_label(&raw.session)?;
    let target = raw.target.unwrap_or(Target::Desktop);
    validate_target(&target)?;
    Ok(Action::PressKey(PressKeyRequest {
        key: raw.key,
        modifiers,
        target,
        session: raw.session,
    }))
}

fn parse_hotkey(rest: Value) -> Result<Action, DriverError> {
    let raw: HotkeyRaw = parse_rest(rest)?;
    validate_key_list(&raw.keys, 2, MAX_KEYS, "hotkey.keys")?;
    validate_session_label(&raw.session)?;
    let target = raw.target.unwrap_or(Target::Desktop);
    validate_target(&target)?;
    Ok(Action::Hotkey(HotkeyRequest {
        keys: raw.keys,
        target,
        session: raw.session,
    }))
}

fn parse_keypress(rest: Value) -> Result<Action, DriverError> {
    let raw: HotkeyRaw = parse_rest(rest)?;
    validate_key_list(&raw.keys, 1, MAX_KEYS, "keypress.keys")?;
    validate_session_label(&raw.session)?;
    let target = raw.target.unwrap_or(Target::Desktop);
    validate_target(&target)?;
    Ok(Action::Hotkey(HotkeyRequest {
        keys: raw.keys,
        target,
        session: raw.session,
    }))
}

fn parse_focus_window(rest: Value) -> Result<Action, DriverError> {
    let raw: FocusWindowRaw = parse_rest(rest)?;
    if raw.window == 0 {
        return Err(invalid("window must be positive"));
    }
    validate_session_label(&raw.session)?;
    Ok(Action::FocusWindow(FocusWindowRequest {
        window_id: raw.window,
        session: raw.session,
    }))
}

fn parse_wait(rest: Value) -> Result<Action, DriverError> {
    let raw: WaitRaw = parse_rest(rest)?;
    let ms = raw.ms.unwrap_or(0);
    if ms > MAX_WAIT_MS {
        return Err(invalid("wait ms must be between 0 and 10000"));
    }
    validate_session_label(&raw.session)?;
    Ok(Action::Wait(WaitRequest {
        ms,
        session: raw.session,
    }))
}

/// Parses one `execute` payload for the given operation name.
pub fn parse_action(op: &str, payload: &Value) -> Result<Action, DriverError> {
    match op {
        "observe" => {
            let (action, rest) = split_action(payload)?;
            match action.as_str() {
                "screenshot" => parse_screenshot(rest),
                "list_windows" => parse_list_windows(rest),
                "list_apps" => {
                    let raw: SessionOnlyRaw = parse_rest(rest)?;
                    validate_session_label(&raw.session)?;
                    Ok(Action::ListApps {
                        session: raw.session,
                    })
                }
                "get_window_state" => parse_get_window_state(rest),
                "get_desktop_state" => parse_get_desktop_state(rest),
                "get_screen_size" => {
                    let raw: SessionOnlyRaw = parse_rest(rest)?;
                    validate_session_label(&raw.session)?;
                    Ok(Action::GetScreenSize {
                        session: raw.session,
                    })
                }
                "get_cursor_position" => {
                    let raw: SessionOnlyRaw = parse_rest(rest)?;
                    validate_session_label(&raw.session)?;
                    Ok(Action::GetCursorPosition {
                        session: raw.session,
                    })
                }
                "start_session" => Ok(Action::StartSession(parse_session_only(rest)?)),
                "get_session" => Ok(Action::GetSession(parse_session_only(rest)?)),
                "list_sessions" => {
                    let _: SessionOnlyRaw = parse_rest(rest)?;
                    Ok(Action::ListSessions)
                }
                "end_session" => Ok(Action::EndSession(parse_session_only(rest)?)),
                "sessions" => parse_sessions(rest),
                _ => Err(invalid("unknown observe action")),
            }
        }
        "control" => {
            let (action, rest) = split_action(payload)?;
            match action.as_str() {
                "click" => parse_click(rest),
                "double_click" => {
                    let mut value = rest;
                    if let Some(object) = value.as_object_mut() {
                        if object.contains_key("count") {
                            return Err(invalid("double_click does not accept count"));
                        }
                        object.insert("count".to_string(), Value::from(2));
                    }
                    parse_click(value)
                }
                "move" | "move_cursor" => parse_move_cursor(rest),
                "drag" => parse_drag(rest),
                "scroll" => parse_scroll(rest),
                "type" | "type_text" => parse_type_text(rest),
                "set_value" => parse_set_value(rest),
                "press_key" => parse_press_key(rest),
                "hotkey" => parse_hotkey(rest),
                "keypress" => parse_keypress(rest),
                "focus" | "focus_window" => parse_focus_window(rest),
                "set_window_frame" => parse_set_window_frame(rest),
                "invoke_menu" => parse_invoke_menu(rest),
                "wait" => parse_wait(rest),
                "start_session" => Ok(Action::StartSession(parse_session_only(rest)?)),
                "get_session" => Ok(Action::GetSession(parse_session_only(rest)?)),
                "list_sessions" => {
                    let _: SessionOnlyRaw = parse_rest(rest)?;
                    Ok(Action::ListSessions)
                }
                "end_session" => Ok(Action::EndSession(parse_session_only(rest)?)),
                "sessions" => parse_sessions(rest),
                _ => Err(invalid("unknown control action")),
            }
        }
        "clipboard_read" => {
            let raw: ClipboardReadRaw = parse_rest(payload.clone())?;
            let _ = raw.include_text;
            validate_session_label(&raw.session)?;
            Ok(Action::ClipboardRead(ClipboardReadRequest {
                session: raw.session,
            }))
        }
        "clipboard_write" => {
            let raw: ClipboardWriteRaw = parse_rest(payload.clone())?;
            validate_text(&raw.text, MAX_CLIPBOARD_WRITE_CHARS, "text")?;
            validate_session_label(&raw.session)?;
            Ok(Action::ClipboardWrite(ClipboardWriteRequest {
                text: raw.text,
                session: raw.session,
            }))
        }
        _ => Err(invalid("unknown operation")),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionsRaw {
    operation: String,
    #[serde(default)]
    session: Option<String>,
}

fn parse_sessions(rest: Value) -> Result<Action, DriverError> {
    let raw: SessionsRaw = parse_rest(rest)?;
    validate_session_label(&raw.session)?;
    let request = SessionRequest {
        session: raw.session,
    };
    match raw.operation.as_str() {
        "start" => Ok(Action::StartSession(request)),
        "get" => Ok(Action::GetSession(request)),
        "list" => Ok(Action::ListSessions),
        "end" => Ok(Action::EndSession(request)),
        _ => Err(invalid("unknown sessions operation")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(op: &str, payload: Value) -> Result<Action, DriverError> {
        parse_action(op, &payload)
    }

    #[test]
    fn screenshot_payload_defaults_and_bounds() {
        let action = parse("observe", json!({"action": "screenshot"})).unwrap();
        match action {
            Action::Screenshot(request) => {
                assert_eq!(request.target, Target::Desktop);
                assert_eq!(request.max_width, None);
                assert_eq!(request.max_image_dimension, None);
            }
            other => panic!("unexpected action: {other:?}"),
        }
        assert!(parse("observe", json!({"action": "screenshot", "max_width": 0})).is_err());
        assert!(
            parse(
                "observe",
                json!({"action": "screenshot", "max_width": 2561})
            )
            .is_err()
        );
        assert!(
            parse(
                "observe",
                json!({"action": "screenshot", "max_width": 2560})
            )
            .is_ok()
        );
        assert!(
            parse(
                "observe",
                json!({"action": "screenshot", "max_width": 800, "max_image_dimension": 800})
            )
            .is_err()
        );
        assert!(
            parse(
                "observe",
                json!({"action": "screenshot", "target": {"window": 7}})
            )
            .is_ok()
        );
        assert!(
            parse(
                "observe",
                json!({"action": "screenshot", "target": {"window": 0}})
            )
            .is_err()
        );
        assert!(parse(
            "observe",
            json!({"action": "screenshot", "target": {"kind": "window", "pid": 1, "window_id": 2}})
        )
        .is_ok());
        assert!(parse(
            "observe",
            json!({"action": "screenshot", "target": {"kind": "desktop", "display_id": "primary"}})
        )
        .is_ok());
        assert!(parse(
            "observe",
            json!({"action": "screenshot", "target": {"kind": "desktop", "display_id": "secondary"}})
        )
        .is_err());
        assert!(
            parse(
                "observe",
                json!({"action": "screenshot", "target": {"window": 7, "extra": 1}})
            )
            .is_err()
        );
        assert!(parse("observe", json!({"action": "screenshot", "unknown": true})).is_err());
    }

    #[test]
    fn unknown_operations_and_actions_are_invalid_arguments() {
        for (op, payload) in [
            ("fly", json!({})),
            ("observe", json!({"action": "teleport"})),
            ("control", json!({"action": "explode"})),
            ("observe", json!({})),
            ("observe", json!("not-an-object")),
            ("control", json!({"action": "click", "x": 1})),
            (
                "control",
                json!({"action": "click", "x": 1, "y": 2, "element_token": "s00000001:0"}),
            ),
        ] {
            let error = parse(op, payload).unwrap_err();
            assert_eq!(error.code, "INVALID_ARGUMENT");
            assert!(!error.applied);
        }
    }

    #[test]
    fn click_validation_and_background_desktop_refusal() {
        let action = parse("control", json!({"action": "click", "x": 10, "y": 20})).unwrap();
        match action {
            Action::Click(request) => {
                assert_eq!(request.target, Target::Desktop);
                assert_eq!(request.delivery_mode, DeliveryMode::Foreground);
                assert_eq!(request.button, Button::Left);
                assert_eq!(request.count, 1);
                assert_eq!(request.position, ClickPosition::Point { x: 10.0, y: 20.0 });
            }
            other => panic!("unexpected action: {other:?}"),
        }
        let double = parse("control", json!({"action": "double_click", "x": 1, "y": 2})).unwrap();
        match double {
            Action::Click(request) => assert_eq!(request.count, 2),
            other => panic!("unexpected action: {other:?}"),
        }
        let error = parse(
            "control",
            json!({"action": "click", "x": 1, "y": 2, "delivery_mode": "background"}),
        )
        .unwrap_err();
        assert_eq!(error.code, "BACKGROUND_UNAVAILABLE");
        assert!(!error.applied);
        assert!(parse(
            "control",
            json!({"action": "click", "x": 1, "y": 2, "target": {"window": 9}, "delivery_mode": "background"})
        )
        .is_ok());
        assert!(
            parse(
                "control",
                json!({"action": "click", "x": 1, "y": 2, "count": 4})
            )
            .is_err()
        );
        assert!(
            parse(
                "control",
                json!({"action": "click", "x": 1, "y": 2, "button": "side"})
            )
            .is_err()
        );
        assert!(
            parse(
                "control",
                json!({"action": "click", "element_token": "s00000001:0"})
            )
            .is_ok()
        );
    }

    #[test]
    fn set_value_validation_and_background_element_click() {
        let action = parse(
            "control",
            json!({"action": "set_value", "element_token": "s00000001:0", "text": "hello"}),
        )
        .unwrap();
        match action {
            Action::SetValue(request) => {
                assert_eq!(request.element_token, "s00000001:0");
                assert_eq!(request.text, "hello");
                assert_eq!(request.session, None);
            }
            other => panic!("unexpected action: {other:?}"),
        }
        assert!(
            parse(
                "control",
                json!({"action": "set_value", "element_token": "s00000001:0", "text": ""})
            )
            .is_ok()
        );
        assert!(
            parse(
                "control",
                json!({"action": "set_value", "element_token": "", "text": "x"})
            )
            .is_err()
        );
        assert!(
            parse(
                "control",
                json!({"action": "set_value", "element_token": "s00000001:0"})
            )
            .is_err()
        );
        assert!(
            parse(
                "control",
                json!({"action": "set_value", "element_token": "s00000001:0", "text": "x", "extra": 1})
            )
            .is_err()
        );
        let long = "x".repeat(MAX_SET_VALUE_CHARS + 1);
        assert!(
            parse(
                "control",
                json!({"action": "set_value", "element_token": "s00000001:0", "text": long})
            )
            .is_err()
        );
        let background = parse(
            "control",
            json!({"action": "click", "element_token": "s00000001:0", "delivery_mode": "background"}),
        )
        .unwrap();
        match background {
            Action::Click(request) => assert_eq!(request.delivery_mode, DeliveryMode::Background),
            other => panic!("unexpected action: {other:?}"),
        }
    }

    #[test]
    fn drag_scroll_type_key_and_wait_bounds() {
        assert!(
            parse(
                "control",
                json!({"action": "drag", "from_x": 0, "from_y": 0, "to_x": 10, "to_y": 10})
            )
            .is_ok()
        );
        assert!(
            parse(
                "control",
                json!({"action": "drag", "path": [{"x": 0, "y": 0}]})
            )
            .is_err()
        );
        assert!(parse(
            "control",
            json!({"action": "drag", "from_x": 0, "from_y": 0, "to_x": 10, "to_y": 10, "duration_ms": 10001})
        )
        .is_err());
        assert!(parse(
            "control",
            json!({"action": "drag", "from_x": 0, "from_y": 0, "to_x": 10, "to_y": 10, "steps": 201})
        )
        .is_err());
        assert!(parse(
            "control",
            json!({"action": "drag", "from_x": 0, "from_y": 0, "to_x": 10, "to_y": 10, "modifier": ["ctrl"]})
        )
        .is_ok());

        let scroll = parse(
            "control",
            json!({"action": "scroll", "x": 5, "y": 6, "direction": "down", "amount": 3}),
        )
        .unwrap();
        match scroll {
            Action::Scroll(request) => {
                assert_eq!(request.scroll_y, 3);
                assert_eq!(request.scroll_x, 0);
                assert!(!request.page);
            }
            other => panic!("unexpected action: {other:?}"),
        }
        let page = parse(
            "control",
            json!({"action": "scroll", "x": 5, "y": 6, "direction": "up", "amount": 2, "by": "page"}),
        )
        .unwrap();
        match page {
            Action::Scroll(request) => {
                assert_eq!(request.scroll_y, -2);
                assert!(request.page);
            }
            other => panic!("unexpected action: {other:?}"),
        }
        assert!(
            parse(
                "control",
                json!({"action": "scroll", "x": 5, "y": 6, "direction": "down", "scroll_y": 1})
            )
            .is_err()
        );
        assert!(
            parse(
                "control",
                json!({"action": "scroll", "x": 5, "y": 6, "scroll_y": 10001})
            )
            .is_err()
        );

        assert!(
            parse(
                "control",
                json!({"action": "type_text", "text": "x".repeat(MAX_TEXT_CHARS)})
            )
            .is_ok()
        );
        assert!(
            parse(
                "control",
                json!({"action": "type_text", "text": "x".repeat(MAX_TEXT_CHARS + 1)})
            )
            .is_err()
        );
        assert!(parse("control", json!({"action": "press_key", "key": "enter"})).is_ok());
        assert!(parse("control", json!({"action": "press_key", "key": "bogus"})).is_err());
        assert!(parse("control", json!({"action": "hotkey", "keys": ["ctrl"]})).is_err());
        assert!(
            parse(
                "control",
                json!({"action": "hotkey", "keys": ["ctrl", "s"]})
            )
            .is_ok()
        );
        assert!(parse("control", json!({"action": "keypress", "keys": ["a"]})).is_ok());
        assert!(parse("control", json!({"action": "wait", "ms": 10000})).is_ok());
        assert!(parse("control", json!({"action": "wait", "ms": 10001})).is_err());
    }

    #[test]
    fn window_state_and_menu_bounds() {
        assert!(
            parse(
                "observe",
                json!({"action": "get_window_state", "window_id": 1})
            )
            .is_ok()
        );
        assert!(
            parse(
                "observe",
                json!({"action": "get_window_state", "window_id": 1, "max_elements": 0})
            )
            .is_err()
        );
        assert!(
            parse(
                "observe",
                json!({"action": "get_window_state", "window_id": 1, "timeout_ms": 99})
            )
            .is_err()
        );
        assert!(parse(
            "observe",
            json!({"action": "get_window_state", "window_id": 1, "include_accessibility_tree": false, "include_screenshot": false})
        )
        .is_err());
        assert!(
            parse(
                "control",
                json!({"action": "invoke_menu", "window_id": 1, "path": []})
            )
            .is_err()
        );
        assert!(
            parse(
                "control",
                json!({"action": "invoke_menu", "window_id": 1, "path": ["File", "Save"]})
            )
            .is_ok()
        );
        assert!(parse(
            "control",
            json!({"action": "set_window_frame", "window_id": 1, "x": 0, "y": 0, "width": 0, "height": 10})
        )
        .is_err());
        assert!(parse(
            "control",
            json!({"action": "set_window_frame", "window_id": 1, "x": 0, "y": 0, "width": 10, "height": 10})
        )
        .is_ok());
    }

    #[test]
    fn clipboard_and_session_payloads_are_strict() {
        assert!(parse("clipboard_read", json!({})).is_ok());
        assert!(parse("clipboard_read", json!({"include_text": true})).is_ok());
        assert!(parse("clipboard_read", json!({"extra": 1})).is_err());
        assert!(parse("clipboard_write", json!({"text": "hello"})).is_ok());
        assert!(parse("clipboard_write", json!({})).is_err());
        assert!(
            parse(
                "clipboard_write",
                json!({"text": "x".repeat(MAX_CLIPBOARD_WRITE_CHARS + 1)})
            )
            .is_err()
        );
        assert!(
            parse(
                "observe",
                json!({"action": "start_session", "session": "run-1"})
            )
            .is_ok()
        );
        assert!(
            parse(
                "observe",
                json!({"action": "sessions", "operation": "list"})
            )
            .is_ok()
        );
        assert!(
            parse(
                "observe",
                json!({"action": "sessions", "operation": "bogus"})
            )
            .is_err()
        );
        assert!(parse("observe", json!({"action": "start_session", "session": ""})).is_err());
    }

    #[test]
    fn key_names_are_bounded() {
        for name in [
            "ctrl",
            "ALT",
            "shift",
            "win",
            "enter",
            "esc",
            "f12",
            "a",
            "7",
            "printscreen",
        ] {
            assert!(is_valid_key_name(name), "{name}");
        }
        for name in ["", "ctrl+s", "f13", "unknown", "ab"] {
            assert!(!is_valid_key_name(name), "{name}");
        }
    }

    #[test]
    fn coordinate_space_is_strict_and_optional() {
        let action = parse(
            "control",
            json!({
                "action": "click",
                "x": 10,
                "y": 20,
                "coordinate_space": {"width": 500, "height": 250}
            }),
        )
        .unwrap();
        match action {
            Action::Click(request) => {
                assert_eq!(
                    request.coordinate_space,
                    Some(CoordinateSpace {
                        width: 500.0,
                        height: 250.0
                    })
                );
            }
            other => panic!("unexpected action: {other:?}"),
        }
        for action in [
            json!({"action": "click", "x": 1, "y": 2, "coordinate_space": {"width": 0, "height": 10}}),
            json!({"action": "click", "x": 1, "y": 2, "coordinate_space": {"width": 10, "height": -1}}),
            json!({"action": "click", "x": 1, "y": 2, "coordinate_space": {"width": 10}}),
            json!({"action": "click", "x": 1, "y": 2, "coordinate_space": {"width": 10, "height": 10, "extra": 1}}),
            json!({"action": "click", "x": 1, "y": 2, "coordinate_space": 10}),
            json!({"action": "click", "element_token": "s00000001:0", "coordinate_space": {"width": 10, "height": 10}}),
            json!({"action": "move_cursor", "x": 1, "y": 2, "coordinate_space": {"width": 0, "height": 10}}),
            json!({"action": "scroll", "x": 1, "y": 2, "coordinate_space": {"width": 10, "height": 0}}),
            json!({"action": "drag", "from_x": 0, "from_y": 0, "to_x": 1, "to_y": 1, "coordinate_space": {"width": 10, "height": 0}}),
        ] {
            let error = parse("control", action.clone()).unwrap_err();
            assert_eq!(error.code, "INVALID_ARGUMENT", "{action}");
            assert!(!error.applied);
        }
        for action in [
            json!({"action": "move_cursor", "x": 1, "y": 2, "coordinate_space": {"width": 10, "height": 10}}),
            json!({"action": "scroll", "x": 1, "y": 2, "coordinate_space": {"width": 10, "height": 10}}),
            json!({"action": "drag", "from_x": 0, "from_y": 0, "to_x": 1, "to_y": 1, "coordinate_space": {"width": 10, "height": 10}}),
        ] {
            assert!(parse("control", action.clone()).is_ok(), "{action}");
        }
    }
}
