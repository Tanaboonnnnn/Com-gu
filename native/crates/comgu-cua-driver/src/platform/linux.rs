//! Linux platform backend for the owned CUA driver.
//!
//! Two fail-closed paths share this module:
//!
//! - **X11** (`x11.rs`): pure-Rust `x11rb` protocol client. Root/window
//!   `GetImage` capture converted from the server's visual masks to RGBA,
//!   EWMH window discovery and geometry, XTEST input with a remapped spare
//!   keycode for Unicode typing, background `XSendEvent` delivery for
//!   window targets, EWMH focus/frame requests with readback, an owned
//!   `CLIPBOARD` selection with `UTF8_STRING`/`STRING`/`TARGETS` and INCR
//!   transfers, and a bounded AT-SPI2 accessibility walk over D-Bus.
//! - **Wayland** (`portal.rs`): `xdg-desktop-portal` over the session bus.
//!   Capture uses the `Screenshot` portal (explicit user grant, PNG file read
//!   once and removed), input uses a `RemoteDesktop` session combined with a
//!   `ScreenCast` source selection so absolute pointer coordinates map to the
//!   granted stream's logical size. Session creation waits for an explicit
//!   portal consent response and fails closed with `PORTAL_*` codes.
//!
//! Selection rules: `DISPLAY` selects the X11 path (including XWayland);
//! only `WAYLAND_DISPLAY` selects the portal path; neither fails closed with
//! `DISPLAY_UNAVAILABLE`. No compositor security boundary is bypassed.

mod atspi;
mod lock;
mod portal;
mod x11;

use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use comgu_cua_adapter::capability::CapabilitySet;
use serde_json::Value;

use super::{
    AppInfo, CaptureRequest, CaptureResponse, ClipboardRequest, ClipboardResponse, CursorPosition,
    DesktopState, FrameRequest, InputBatch, Platform, RawCapture, ScreenSize, WindowInfo,
    WindowState, WindowStateQuery, WindowsRequest, WindowsResponse,
};
use crate::DriverError;
use crate::linux_guard::LockScope;
use crate::payload::{
    ClickRequest, DragRequest, HotkeyRequest, InvokeMenuRequest, MoveCursorRequest,
    PressKeyRequest, ScrollRequest, SetWindowFrameRequest, Target, TypeTextRequest,
};

pub(crate) const MAX_CAPTURE_PIXELS: i64 = 64_000_000;
pub(crate) const MAX_WINDOWS: usize = 512;
pub(crate) const MAX_APPS: usize = 512;
pub(crate) const MAX_TITLE_CHARS: usize = 512;
pub(crate) const MAX_LABEL_CHARS: usize = 512;
pub(crate) const MAX_VALUE_CHARS: usize = 512;

pub(crate) const KS_RETURN: u32 = 0xff0d;
pub(crate) const KS_TAB: u32 = 0xff09;

pub(crate) fn rejected(code: &'static str, message: &'static str) -> DriverError {
    DriverError::rejected(code, message)
}

pub(crate) fn applied_error(code: &'static str, message: &'static str) -> DriverError {
    DriverError::applied(code, message)
}

pub(crate) fn truncate_chars(text: String, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text;
    }
    text.chars().take(limit).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Backend {
    X11,
    Wayland,
    None,
}

impl Backend {
    pub(crate) const fn capabilities(self) -> CapabilitySet {
        match self {
            Self::X11 => CapabilitySet::ALL,
            // The portal can provide desktop capture and input, with consent.
            // Window/element targeting is not represented separately in v1;
            // it remains a fail-closed WAYLAND_WINDOW_UNAVAILABLE operation.
            Self::Wayland => CapabilitySet::SCREEN.union(CapabilitySet::CONTROL),
            Self::None => CapabilitySet::NONE,
        }
    }
}

pub(crate) fn classify_backend(
    display: Option<&std::ffi::OsStr>,
    wayland: Option<&std::ffi::OsStr>,
) -> Backend {
    let display_set = display.is_some_and(|value| !value.is_empty());
    let wayland_set = wayland.is_some_and(|value| !value.is_empty());
    if display_set {
        Backend::X11
    } else if wayland_set {
        Backend::Wayland
    } else {
        Backend::None
    }
}

pub(crate) fn current_backend() -> Backend {
    classify_backend(
        std::env::var_os("DISPLAY").as_deref(),
        std::env::var_os("WAYLAND_DISPLAY").as_deref(),
    )
}

/// Modifier key names to X11 keysyms (also used with portal keysym input).
pub(crate) fn modifier_keysym(name: &str) -> Option<u32> {
    match name.to_ascii_uppercase().as_str() {
        "CTRL" | "CONTROL" => Some(0xffe3),
        "ALT" => Some(0xffe9),
        "SHIFT" => Some(0xffe1),
        "WIN" | "SUPER" | "CMD" => Some(0xffeb),
        _ => None,
    }
}

/// Key names accepted by the protocol to X11 keysyms.
pub(crate) fn key_name_to_keysym(name: &str) -> Option<u32> {
    if let Some(keysym) = modifier_keysym(name) {
        return Some(keysym);
    }
    let upper = name.to_ascii_uppercase();
    let named = match upper.as_str() {
        "ENTER" | "RETURN" => KS_RETURN,
        "TAB" => KS_TAB,
        "ESC" | "ESCAPE" => 0xff1b,
        "SPACE" => 0x0020,
        "BACKSPACE" => 0xff08,
        "DELETE" | "DEL" => 0xffff,
        "INSERT" => 0xff63,
        "HOME" => 0xff50,
        "END" => 0xff57,
        "PAGEUP" => 0xff55,
        "PAGEDOWN" => 0xff56,
        "UP" => 0xff52,
        "DOWN" => 0xff54,
        "LEFT" => 0xff51,
        "RIGHT" => 0xff53,
        "PRINTSCREEN" => 0xff61,
        "CAPSLOCK" => 0xffe5,
        "F1" => 0xffbe,
        "F2" => 0xffbf,
        "F3" => 0xffc0,
        "F4" => 0xffc1,
        "F5" => 0xffc2,
        "F6" => 0xffc3,
        "F7" => 0xffc4,
        "F8" => 0xffc5,
        "F9" => 0xffc6,
        "F10" => 0xffc7,
        "F11" => 0xffc8,
        "F12" => 0xffc9,
        _ => {
            let mut chars = name.chars();
            match (chars.next(), chars.next()) {
                (Some(ch), None) if ch.is_ascii_graphic() => ch as u32,
                _ => return None,
            }
        }
    };
    Some(named)
}

/// Unicode code point to X11 keysym (Unicode keysyms use the 0x01000000
/// prefix outside Latin-1).
pub(crate) fn unicode_keysym(ch: char) -> u32 {
    let code = ch as u32;
    if (0x20..=0x7e).contains(&code) || (0xa0..=0xff).contains(&code) {
        code
    } else {
        0x0100_0000 | code
    }
}

/// Decode a PNG screenshot returned by the portal into RGBA pixels.
pub(crate) fn decode_png_rgba(bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), DriverError> {
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().map_err(|_| {
        rejected(
            "CAPTURE_FAILED",
            "the portal screenshot is not a readable PNG",
        )
    })?;
    let info = reader.info();
    let width = info.width;
    let height = info.height;
    if width == 0 || height == 0 {
        return Err(rejected(
            "CAPTURE_FAILED",
            "the portal screenshot has no pixels",
        ));
    }
    if i64::from(width) * i64::from(height) > MAX_CAPTURE_PIXELS {
        return Err(rejected(
            "CAPTURE_TOO_LARGE",
            "capture area exceeds the pixel bound",
        ));
    }
    let color_type = info.color_type;
    let bit_depth = info.bit_depth;
    if bit_depth != png::BitDepth::Eight {
        return Err(rejected(
            "CAPTURE_FAILED",
            "the portal screenshot uses an unsupported PNG bit depth",
        ));
    }
    let channels = match color_type {
        png::ColorType::Rgba => 4,
        png::ColorType::Rgb => 3,
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Indexed => {
            return Err(rejected(
                "CAPTURE_FAILED",
                "the portal screenshot uses an unsupported PNG color type",
            ));
        }
    };
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(channels))
        .ok_or_else(|| rejected("CAPTURE_FAILED", "the portal screenshot is too large"))?;
    let mut buffer = vec![0u8; expected];
    reader.next_frame(&mut buffer).map_err(|_| {
        rejected(
            "CAPTURE_FAILED",
            "the portal screenshot could not be decoded",
        )
    })?;
    let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
    match color_type {
        png::ColorType::Rgba => rgba = buffer,
        png::ColorType::Rgb => {
            for pixel in buffer.chunks_exact(3) {
                rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
        }
        png::ColorType::Grayscale => {
            for &value in &buffer {
                rgba.extend_from_slice(&[value, value, value, 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for pixel in buffer.chunks_exact(2) {
                rgba.extend_from_slice(&[pixel[0], pixel[0], pixel[0], pixel[1]]);
            }
        }
        png::ColorType::Indexed => unreachable!("indexed PNG rejected above"),
    }
    Ok((rgba, width, height))
}

pub struct LinuxPlatform {
    clipboard: Mutex<Option<x11::ClipboardHandle>>,
    portal: Mutex<Option<portal::PortalClient>>,
}

impl Default for LinuxPlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl LinuxPlatform {
    #[must_use]
    pub fn new() -> Self {
        Self {
            clipboard: Mutex::new(None),
            portal: Mutex::new(None),
        }
    }

    fn backend(&self) -> Result<Backend, DriverError> {
        match current_backend() {
            Backend::None => Err(rejected(
                "DISPLAY_UNAVAILABLE",
                "no X11 display or Wayland session is available",
            )),
            backend => Ok(backend),
        }
    }

    fn guard_input(&self, backend: Backend, target: Option<&Target>) -> Result<(), DriverError> {
        if backend == Backend::Wayland && matches!(target, Some(Target::Window { .. })) {
            return Err(wayland_window_unavailable());
        }
        lock::check_lock(LockScope::DesktopInput)?;
        lock::check_input_prompt(target)
    }

    fn with_portal<R>(
        &self,
        operation: impl FnOnce(&portal::PortalClient) -> Result<R, DriverError>,
    ) -> Result<R, DriverError> {
        let mut guard = self
            .portal
            .lock()
            .map_err(|_| rejected("INTERNAL", "portal state is unavailable"))?;
        if guard.is_none() {
            *guard = Some(portal::PortalClient::connect()?);
        }
        let client = guard
            .as_ref()
            .ok_or_else(|| rejected("PORTAL_UNAVAILABLE", "the desktop portal is unavailable"))?;
        operation(client)
    }

    fn clipboard_handle(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, Option<x11::ClipboardHandle>>, DriverError> {
        let mut guard = self
            .clipboard
            .lock()
            .map_err(|_| rejected("INTERNAL", "clipboard state is unavailable"))?;
        if guard.as_ref().is_none_or(|handle| !handle.is_connected()) {
            *guard = Some(x11::ClipboardHandle::spawn()?);
        }
        Ok(guard)
    }
}

fn wayland_window_unavailable() -> DriverError {
    rejected(
        "WAYLAND_WINDOW_UNAVAILABLE",
        "Wayland portals do not provide window enumeration or window targeting",
    )
}

impl LinuxPlatform {
    fn screenshot(
        &self,
        target: &Target,
        _max_image_dimension: Option<u32>,
        cancel: &AtomicBool,
    ) -> Result<RawCapture, DriverError> {
        let backend = self.backend()?;
        if backend == Backend::Wayland && matches!(target, Target::Window { .. }) {
            return Err(wayland_window_unavailable());
        }
        lock::check_lock(LockScope::Capture)?;
        match backend {
            Backend::X11 => x11::screenshot(target, cancel),
            Backend::Wayland => match target {
                Target::Desktop => self.with_portal(|client| client.screenshot(cancel)),
                Target::Window { .. } => Err(wayland_window_unavailable()),
            },
            Backend::None => unreachable!("backend() rejects none"),
        }
    }

    fn list_windows(
        &self,
        pid: Option<u32>,
        on_screen_only: bool,
    ) -> Result<Vec<WindowInfo>, DriverError> {
        match self.backend()? {
            Backend::X11 => x11::list_windows(pid, on_screen_only),
            Backend::Wayland => Err(wayland_window_unavailable()),
            Backend::None => unreachable!("backend() rejects none"),
        }
    }

    fn list_apps(&self) -> Result<Vec<AppInfo>, DriverError> {
        let active_pid = if current_backend() == Backend::X11 {
            x11::active_window_pid()
        } else {
            None
        };
        x11::list_apps(active_pid)
    }

    fn get_window_state(
        &self,
        query: &WindowStateQuery,
        cancel: &AtomicBool,
    ) -> Result<WindowState, DriverError> {
        let backend = self.backend()?;
        if backend == Backend::Wayland {
            return Err(wayland_window_unavailable());
        }
        if query.include_screenshot {
            lock::check_lock(LockScope::Capture)?;
        }
        match backend {
            Backend::X11 => x11::get_window_state(query, cancel),
            Backend::Wayland => Err(wayland_window_unavailable()),
            Backend::None => unreachable!("backend() rejects none"),
        }
    }

    fn get_desktop_state(
        &self,
        _max_image_dimension: Option<u32>,
        cancel: &AtomicBool,
    ) -> Result<DesktopState, DriverError> {
        let backend = self.backend()?;
        lock::check_lock(LockScope::Capture)?;
        match backend {
            Backend::X11 => x11::get_desktop_state(cancel),
            Backend::Wayland => self.with_portal(|client| client.desktop_state(cancel)),
            Backend::None => unreachable!("backend() rejects none"),
        }
    }

    fn get_screen_size(&self) -> Result<ScreenSize, DriverError> {
        match self.backend()? {
            Backend::X11 => x11::get_screen_size(),
            Backend::Wayland => self.with_portal(|client| client.screen_size()),
            Backend::None => unreachable!("backend() rejects none"),
        }
    }

    fn get_cursor_position(&self) -> Result<CursorPosition, DriverError> {
        match self.backend()? {
            Backend::X11 => x11::get_cursor_position(),
            Backend::Wayland => Err(rejected(
                "CURSOR_UNAVAILABLE",
                "Wayland portals do not expose the global pointer position",
            )),
            Backend::None => unreachable!("backend() rejects none"),
        }
    }

    fn move_cursor(&self, request: &MoveCursorRequest) -> Result<Value, DriverError> {
        let backend = self.backend()?;
        self.guard_input(backend, Some(&request.target))?;
        match backend {
            Backend::X11 => x11::move_cursor(request),
            Backend::Wayland => match request.target {
                Target::Desktop => self.with_portal(|client| client.move_cursor(request)),
                Target::Window { .. } => Err(wayland_window_unavailable()),
            },
            Backend::None => unreachable!("backend() rejects none"),
        }
    }

    fn set_window_frame(&self, request: &SetWindowFrameRequest) -> Result<Value, DriverError> {
        match self.backend()? {
            Backend::X11 => x11::set_window_frame(request),
            Backend::Wayland => Err(wayland_window_unavailable()),
            Backend::None => unreachable!("backend() rejects none"),
        }
    }

    fn invoke_menu(&self, request: &InvokeMenuRequest) -> Result<Value, DriverError> {
        let backend = self.backend()?;
        let target = Target::Window {
            window_id: request.window_id,
            pid: request.pid,
        };
        self.guard_input(backend, Some(&target))?;
        match backend {
            Backend::X11 => x11::invoke_menu(request),
            Backend::Wayland => Err(wayland_window_unavailable()),
            Backend::None => unreachable!("backend() rejects none"),
        }
    }

    fn click(&self, request: &ClickRequest) -> Result<Value, DriverError> {
        let backend = self.backend()?;
        self.guard_input(backend, Some(&request.target))?;
        match backend {
            Backend::X11 => x11::click(request),
            Backend::Wayland => match request.target {
                Target::Desktop => self.with_portal(|client| client.click(request)),
                Target::Window { .. } => Err(wayland_window_unavailable()),
            },
            Backend::None => unreachable!("backend() rejects none"),
        }
    }

    fn drag(&self, request: &DragRequest, cancel: &AtomicBool) -> Result<Value, DriverError> {
        let backend = self.backend()?;
        self.guard_input(backend, Some(&request.target))?;
        match backend {
            Backend::X11 => x11::drag(request, cancel),
            Backend::Wayland => match request.target {
                Target::Desktop => self.with_portal(|client| client.drag(request, cancel)),
                Target::Window { .. } => Err(wayland_window_unavailable()),
            },
            Backend::None => unreachable!("backend() rejects none"),
        }
    }

    fn scroll(&self, request: &ScrollRequest) -> Result<Value, DriverError> {
        let backend = self.backend()?;
        self.guard_input(backend, Some(&request.target))?;
        match backend {
            Backend::X11 => x11::scroll(request),
            Backend::Wayland => match request.target {
                Target::Desktop => self.with_portal(|client| client.scroll(request)),
                Target::Window { .. } => Err(wayland_window_unavailable()),
            },
            Backend::None => unreachable!("backend() rejects none"),
        }
    }

    fn type_text(
        &self,
        request: &TypeTextRequest,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
        let backend = self.backend()?;
        self.guard_input(backend, Some(&request.target))?;
        match backend {
            Backend::X11 => x11::type_text(request, cancel),
            Backend::Wayland => match request.target {
                Target::Desktop => self.with_portal(|client| client.type_text(request, cancel)),
                Target::Window { .. } => Err(wayland_window_unavailable()),
            },
            Backend::None => unreachable!("backend() rejects none"),
        }
    }

    fn press_key(&self, request: &PressKeyRequest) -> Result<Value, DriverError> {
        let backend = self.backend()?;
        self.guard_input(backend, Some(&request.target))?;
        match backend {
            Backend::X11 => x11::press_key(request),
            Backend::Wayland => match request.target {
                Target::Desktop => self.with_portal(|client| client.press_key(request)),
                Target::Window { .. } => Err(wayland_window_unavailable()),
            },
            Backend::None => unreachable!("backend() rejects none"),
        }
    }

    fn hotkey(&self, request: &HotkeyRequest) -> Result<Value, DriverError> {
        let backend = self.backend()?;
        self.guard_input(backend, Some(&request.target))?;
        match backend {
            Backend::X11 => x11::hotkey(request),
            Backend::Wayland => match request.target {
                Target::Desktop => self.with_portal(|client| client.hotkey(request)),
                Target::Window { .. } => Err(wayland_window_unavailable()),
            },
            Backend::None => unreachable!("backend() rejects none"),
        }
    }

    fn focus_window(&self, window_id: u64) -> Result<Value, DriverError> {
        match self.backend()? {
            Backend::X11 => x11::focus_window(window_id),
            Backend::Wayland => {
                let _ = window_id;
                Err(wayland_window_unavailable())
            }
            Backend::None => unreachable!("backend() rejects none"),
        }
    }

    fn clipboard_read(&self, limit_chars: usize) -> Result<String, DriverError> {
        match self.backend()? {
            Backend::X11 => {
                let guard = self.clipboard_handle()?;
                let handle = guard.as_ref().ok_or_else(|| {
                    rejected("CLIPBOARD_FAILED", "the clipboard service is unavailable")
                })?;
                handle.read(limit_chars)
            }
            Backend::Wayland => Err(rejected(
                "CLIPBOARD_UNAVAILABLE",
                "the Wayland clipboard is not exposed through xdg-desktop-portal in this build",
            )),
            Backend::None => unreachable!("backend() rejects none"),
        }
    }

    fn clipboard_write(&self, text: &str) -> Result<(), DriverError> {
        match self.backend()? {
            Backend::X11 => {
                let guard = self.clipboard_handle()?;
                let handle = guard.as_ref().ok_or_else(|| {
                    rejected("CLIPBOARD_FAILED", "the clipboard service is unavailable")
                })?;
                handle.write(text)
            }
            Backend::Wayland => Err(rejected(
                "CLIPBOARD_UNAVAILABLE",
                "the Wayland clipboard is not exposed through xdg-desktop-portal in this build",
            )),
            Backend::None => unreachable!("backend() rejects none"),
        }
    }
}

impl Platform for LinuxPlatform {
    fn capture(
        &self,
        request: &CaptureRequest,
        cancel: &AtomicBool,
    ) -> Result<CaptureResponse, DriverError> {
        match request {
            CaptureRequest::Screenshot { target } => self
                .screenshot(target, None, cancel)
                .map(CaptureResponse::Screenshot),
            CaptureRequest::DesktopState => self
                .get_desktop_state(None, cancel)
                .map(CaptureResponse::DesktopState),
        }
    }

    fn windows(
        &self,
        request: &WindowsRequest,
        cancel: &AtomicBool,
    ) -> Result<WindowsResponse, DriverError> {
        match request {
            WindowsRequest::List {
                pid,
                on_screen_only,
            } => self
                .list_windows(*pid, *on_screen_only)
                .map(WindowsResponse::List),
            WindowsRequest::State(query) => self
                .get_window_state(query, cancel)
                .map(WindowsResponse::State),
            WindowsRequest::ScreenSize => self.get_screen_size().map(WindowsResponse::ScreenSize),
            WindowsRequest::CursorPosition => self
                .get_cursor_position()
                .map(WindowsResponse::CursorPosition),
        }
    }

    fn apps(&self) -> Result<Vec<AppInfo>, DriverError> {
        self.list_apps()
    }

    fn input(&self, batch: &InputBatch, cancel: &AtomicBool) -> Result<Value, DriverError> {
        match batch {
            InputBatch::MoveCursor(request) => self.move_cursor(request),
            InputBatch::Click(request) => self.click(request),
            InputBatch::Drag(request) => self.drag(request, cancel),
            InputBatch::Scroll(request) => self.scroll(request),
            InputBatch::TypeText(request) => self.type_text(request, cancel),
            InputBatch::SetValue(_) => Err(DriverError::unsupported()),
            InputBatch::PressKey(request) => self.press_key(request),
            InputBatch::Hotkey(request) => self.hotkey(request),
            InputBatch::InvokeMenu(request) => self.invoke_menu(request),
        }
    }

    fn frame(&self, request: &FrameRequest) -> Result<Value, DriverError> {
        match request {
            FrameRequest::SetWindowFrame(request) => self.set_window_frame(request),
            FrameRequest::FocusWindow { window_id } => self.focus_window(*window_id),
        }
    }

    fn clipboard(&self, request: &ClipboardRequest) -> Result<ClipboardResponse, DriverError> {
        match request {
            ClipboardRequest::Read { limit_chars } => self
                .clipboard_read(*limit_chars)
                .map(ClipboardResponse::Text),
            ClipboardRequest::Write { text } => self
                .clipboard_write(text)
                .map(|()| ClipboardResponse::Written),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_selection_prefers_x11_when_display_is_set() {
        assert_eq!(
            classify_backend(Some(std::ffi::OsStr::new(":0")), None),
            Backend::X11
        );
        assert_eq!(
            classify_backend(
                Some(std::ffi::OsStr::new(":0")),
                Some(std::ffi::OsStr::new("wayland-0"))
            ),
            Backend::X11
        );
        assert_eq!(
            classify_backend(None, Some(std::ffi::OsStr::new("wayland-0"))),
            Backend::Wayland
        );
        assert_eq!(classify_backend(None, None), Backend::None);
        assert_eq!(
            classify_backend(
                Some(std::ffi::OsStr::new("")),
                Some(std::ffi::OsStr::new(""))
            ),
            Backend::None
        );
    }

    #[test]
    fn key_names_map_to_expected_keysyms() {
        assert_eq!(key_name_to_keysym("enter"), Some(0xff0d));
        assert_eq!(key_name_to_keysym("ESC"), Some(0xff1b));
        assert_eq!(key_name_to_keysym("f12"), Some(0xffc9));
        assert_eq!(key_name_to_keysym("ctrl"), Some(0xffe3));
        assert_eq!(key_name_to_keysym("Super"), Some(0xffeb));
        assert_eq!(key_name_to_keysym("a"), Some(0x61));
        assert_eq!(key_name_to_keysym("A"), Some(0x41));
        assert_eq!(key_name_to_keysym("!"), Some(0x21));
        assert_eq!(key_name_to_keysym(""), None);
        assert_eq!(key_name_to_keysym("nope"), None);
    }

    #[test]
    fn unicode_keysyms_follow_x11_convention() {
        assert_eq!(unicode_keysym('a'), 0x61);
        assert_eq!(unicode_keysym(' '), 0x20);
        assert_eq!(unicode_keysym('\u{00e9}'), 0xe9);
        assert_eq!(unicode_keysym('\u{20ac}'), 0x0100_20ac);
    }

    #[test]
    fn png_decoding_converts_rgb_and_rgba() {
        let rgba_pixels = vec![1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let png = crate::encode_png(&rgba_pixels, 2, 2).unwrap();
        let (decoded, width, height) = decode_png_rgba(&png).unwrap();
        assert_eq!((width, height), (2, 2));
        assert_eq!(decoded, rgba_pixels);

        let rgb_pixels = vec![10u8, 20, 30, 40, 50, 60];
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, 2, 1);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&rgb_pixels).unwrap();
        }
        let (decoded, width, height) = decode_png_rgba(&out).unwrap();
        assert_eq!((width, height), (2, 1));
        assert_eq!(decoded, vec![10, 20, 30, 255, 40, 50, 60, 255]);
    }

    #[test]
    fn png_decoding_rejects_garbage() {
        let error = decode_png_rgba(b"not a png").unwrap_err();
        assert_eq!(error.code, "CAPTURE_FAILED");
        assert!(!error.applied);
    }
}
