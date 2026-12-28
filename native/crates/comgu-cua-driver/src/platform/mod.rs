//! Platform boundary for the owned CUA driver.
//!
//! `Platform` is narrowed to six OS primitives:
//!
//! - `capture`: desktop/window pixel capture and desktop state;
//! - `windows`: window listing/state, screen size and cursor position;
//! - `apps`: running application listing;
//! - `input`: pointer, keyboard, text and menu input;
//! - `frame`: window frame changes and focus;
//! - `clipboard`: clipboard read/write.
//!
//! Action-level validation, cancel checkpoints, target mapping and `applied`
//! semantics live in `crate::ops::Ops`, which `Runtime` and every backend
//! share. Each operating system implements the six primitives in its own
//! `cfg(target_os)` module:
//!
//! - `windows.rs`: Win32 GDI/PrintWindow capture, SendInput, clipboard,
//!   EnumWindows, MSAA accessibility walk with budgets, Win32 menus.
//! - `macos.rs`: `AXUIElement` window listing and bounded tree walk,
//!   ScreenCaptureKit capture, `CGEvent` input, `CGDisplay` geometry,
//!   `NSPasteboard` clipboard and `NSWorkspace` app listing, with fail-closed
//!   TCC preflight gates.
//! - `linux.rs` (+ `linux/`): X11 capture/input/window/clipboard through
//!   `x11rb`, bounded AT-SPI2 accessibility and menus, and Wayland portal
//!   capture/input through `zbus`; `unsupported.rs` fails closed with
//!   `UNSUPPORTED_PLATFORM` on other targets.

use std::sync::atomic::AtomicBool;

use comgu_cua_adapter::capability::CapabilitySet;
use serde_json::Value;

use crate::DriverError;
use crate::payload::{
    ClickRequest, DragRequest, HotkeyRequest, InvokeMenuRequest, MoveCursorRequest,
    PressKeyRequest, ScrollRequest, SetWindowFrameRequest, Target, TypeTextRequest,
};

#[cfg(windows)]
pub mod windows;

#[cfg(target_os = "linux")]
pub mod linux;

#[cfg(target_os = "macos")]
pub mod macos;

pub mod unsupported;

pub struct RawCapture {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub origin_x: i32,
    pub origin_y: i32,
}

#[derive(Clone, Debug)]
pub struct WindowInfo {
    pub window_id: u64,
    pub pid: Option<u32>,
    pub app_name: String,
    pub title: String,
    pub class: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub is_on_screen: bool,
    pub minimized: bool,
    pub foreground: bool,
    pub z_index: i64,
}

#[derive(Clone, Debug)]
pub struct AppInfo {
    pub pid: u32,
    pub name: String,
    pub running: bool,
    pub active: bool,
    pub launch_path: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ElementInfo {
    pub role: String,
    pub depth: u32,
    pub automation_id: Option<String>,
    pub label: Option<String>,
    pub value: Option<String>,
    pub enabled: Option<bool>,
    pub selected: Option<bool>,
    pub is_password: Option<bool>,
    pub actions: Option<Vec<String>>,
    pub parent_index: Option<u64>,
    pub frame: Option<(f64, f64, f64, f64)>,
}

#[derive(Clone, Debug)]
pub struct WindowStateQuery {
    pub pid: Option<u32>,
    pub window_id: u64,
    pub query: Option<String>,
    pub include_accessibility_tree: bool,
    pub include_screenshot: bool,
    pub max_elements: u32,
    pub max_depth: u32,
    pub max_image_dimension: Option<u32>,
    pub timeout_ms: u32,
}

pub struct WindowState {
    pub pid: Option<u32>,
    pub window_id: u64,
    pub app_name: String,
    pub window_title: String,
    pub bounds: (f64, f64, f64, f64),
    pub elements: Vec<ElementInfo>,
    pub truncated: bool,
    pub truncation_reason: Option<String>,
    pub degraded: bool,
    pub degraded_reason: Option<String>,
    pub elements_complete: bool,
    pub screenshot: Option<RawCapture>,
}

pub struct DesktopState {
    pub screen_width: u32,
    pub screen_height: u32,
    pub scale_factor: f64,
    pub capture: RawCapture,
}

pub struct ScreenSize {
    pub width: f64,
    pub height: f64,
    pub scale_factor: f64,
    pub virtual_x: i32,
    pub virtual_y: i32,
    pub virtual_width: i32,
    pub virtual_height: i32,
}

pub struct CursorPosition {
    pub x: f64,
    pub y: f64,
}

/// One of the six OS primitives: pixel capture and desktop state.
#[derive(Clone, Debug)]
pub enum CaptureRequest {
    Screenshot { target: Target },
    DesktopState,
}

pub enum CaptureResponse {
    Screenshot(RawCapture),
    DesktopState(DesktopState),
}

/// One of the six OS primitives: window and desktop observation.
#[derive(Clone, Debug)]
pub enum WindowsRequest {
    List {
        pid: Option<u32>,
        on_screen_only: bool,
    },
    State(WindowStateQuery),
    ScreenSize,
    CursorPosition,
}

pub enum WindowsResponse {
    List(Vec<WindowInfo>),
    State(WindowState),
    ScreenSize(ScreenSize),
    CursorPosition(CursorPosition),
}

/// One of the six OS primitives: input delivery. The batch carries one
/// action-level input request; a backend may expand it into several OS input
/// events (for example a click is a pointer move plus button down/up).
#[derive(Clone, Debug)]
pub enum InputBatch {
    MoveCursor(MoveCursorRequest),
    Click(ClickRequest),
    Drag(DragRequest),
    Scroll(ScrollRequest),
    TypeText(TypeTextRequest),
    SetValue(SetValueTarget),
    PressKey(PressKeyRequest),
    Hotkey(HotkeyRequest),
    InvokeMenu(InvokeMenuRequest),
}

/// A snapshot element resolved to its window and center point, for a
/// backend that can set the control's value through an accessibility pattern.
#[derive(Clone, Debug)]
pub struct SetValueTarget {
    pub window_id: u64,
    pub pid: Option<u32>,
    pub x: f64,
    pub y: f64,
    pub text: String,
}

/// One of the six OS primitives: window frame changes and focus.
#[derive(Clone, Debug)]
pub enum FrameRequest {
    SetWindowFrame(SetWindowFrameRequest),
    FocusWindow { window_id: u64 },
}

/// One of the six OS primitives: clipboard access.
#[derive(Clone, Debug)]
pub enum ClipboardRequest {
    Read { limit_chars: usize },
    Write { text: String },
}

pub enum ClipboardResponse {
    Text(String),
    Written,
}

/// The six OS primitives every platform backend implements.
///
/// Action-level validation, cancel checkpoints, target mapping and `applied`
/// semantics live in `crate::ops::Ops`; backends only implement the
/// operating-system mechanics behind these six entry points.
pub trait Platform: Send + Sync {
    fn capture(
        &self,
        request: &CaptureRequest,
        cancel: &AtomicBool,
    ) -> Result<CaptureResponse, DriverError>;

    fn windows(
        &self,
        request: &WindowsRequest,
        cancel: &AtomicBool,
    ) -> Result<WindowsResponse, DriverError>;

    fn apps(&self) -> Result<Vec<AppInfo>, DriverError>;

    fn input(&self, batch: &InputBatch, cancel: &AtomicBool) -> Result<Value, DriverError>;

    fn frame(&self, request: &FrameRequest) -> Result<Value, DriverError>;

    fn clipboard(&self, request: &ClipboardRequest) -> Result<ClipboardResponse, DriverError>;
}

/// Reports implemented protocol-v1 routes for the selected platform/session.
/// These capabilities are not grants: request authorization and live operating
/// system permission checks (including portal consent) are still required.
/// Startup does not capture, inject input, inspect clipboard, or open consent UI.
#[must_use]
pub fn capabilities() -> CapabilitySet {
    #[cfg(target_os = "linux")]
    {
        linux::current_backend().capabilities()
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        // Both native implementations have all four routes; the actual OS
        // decides whether each action is permitted when it is requested.
        CapabilitySet::ALL
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        CapabilitySet::NONE
    }
}

#[must_use]
pub fn current() -> Box<dyn Platform> {
    #[cfg(windows)]
    {
        Box::new(windows::WindowsPlatform::new())
    }
    #[cfg(target_os = "linux")]
    {
        Box::new(linux::LinuxPlatform::new())
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(macos::MacosPlatform)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        Box::new(unsupported::UnsupportedPlatform)
    }
}
