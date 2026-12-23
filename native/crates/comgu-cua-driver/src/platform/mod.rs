//! Platform boundary for the owned CUA driver.
//!
//! Shared protocol, validation, capture scaling/encoding, sessions and
//! snapshots live in the crate root. Each operating system implements this
//! trait in its own `cfg(target_os)` module:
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

pub trait Platform: Send + Sync {
    fn screenshot(
        &self,
        target: &Target,
        max_image_dimension: Option<u32>,
        cancel: &AtomicBool,
    ) -> Result<RawCapture, DriverError>;

    fn list_windows(
        &self,
        pid: Option<u32>,
        on_screen_only: bool,
    ) -> Result<Vec<WindowInfo>, DriverError>;

    fn list_apps(&self) -> Result<Vec<AppInfo>, DriverError>;

    fn get_window_state(
        &self,
        query: &WindowStateQuery,
        cancel: &AtomicBool,
    ) -> Result<WindowState, DriverError>;

    fn get_desktop_state(
        &self,
        max_image_dimension: Option<u32>,
        cancel: &AtomicBool,
    ) -> Result<DesktopState, DriverError>;

    fn get_screen_size(&self) -> Result<ScreenSize, DriverError>;

    fn get_cursor_position(&self) -> Result<CursorPosition, DriverError>;

    fn move_cursor(&self, request: &MoveCursorRequest) -> Result<Value, DriverError>;

    fn set_window_frame(&self, request: &SetWindowFrameRequest) -> Result<Value, DriverError>;

    fn invoke_menu(&self, request: &InvokeMenuRequest) -> Result<Value, DriverError>;

    fn click(&self, request: &ClickRequest) -> Result<Value, DriverError>;

    fn drag(&self, request: &DragRequest, cancel: &AtomicBool) -> Result<Value, DriverError>;

    fn scroll(&self, request: &ScrollRequest) -> Result<Value, DriverError>;

    fn type_text(
        &self,
        request: &TypeTextRequest,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError>;

    fn press_key(&self, request: &PressKeyRequest) -> Result<Value, DriverError>;

    fn hotkey(&self, request: &HotkeyRequest) -> Result<Value, DriverError>;

    fn focus_window(&self, window_id: u64) -> Result<Value, DriverError>;

    fn clipboard_read(&self, limit_chars: usize) -> Result<String, DriverError>;

    fn clipboard_write(&self, text: &str) -> Result<(), DriverError>;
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
