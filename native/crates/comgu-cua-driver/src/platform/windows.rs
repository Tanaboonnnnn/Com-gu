#![allow(unsafe_code)]

//! Windows x64 platform backend for the owned CUA driver.
//!
//! Capture uses GDI `BitBlt` of the virtual screen (the `CopyFromScreen`
//! equivalent) or `PrintWindow(PW_RENDERFULLCONTENT)` for one exact window.
//! Input uses `SendInput` with absolute virtual-desktop coordinates, Unicode
//! keyboard events and wheel events. Window discovery uses `EnumWindows`;
//! accessibility uses a bounded UI Automation walk with an MSAA (`IAccessible`)
//! fallback and then a child-window fallback; background clicks use UIA
//! `Invoke` at the requested point when the control exposes it and otherwise
//! fall back to posted window messages; `set_value` uses the UIA `Value`
//! pattern; menus use the Win32 menu API. No shell helper, Node, network,
//! telemetry or update service code is involved.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use windows_sys::Win32::Foundation::{
    CloseHandle, GlobalFree, HWND, LPARAM, POINT, RECT, SysAllocString, SysFreeString, SysStringLen,
};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, ClientToScreen, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HBITMAP, HDC,
    HGDIOBJ, MONITOR_DEFAULTTONEAREST, MonitorFromWindow, ReleaseDC, SRCCOPY, SelectObject,
};
use windows_sys::Win32::Storage::Xps::PrintWindow;
use windows_sys::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows_sys::Win32::System::Variant::{VARIANT, VT_I4, VariantClear, VariantInit};
use windows_sys::Win32::UI::Accessibility::{AccessibleObjectFromWindow, CUIAutomation};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_PER_MONITOR_AWARE, DPI_AWARENESS_SYSTEM_AWARE, DPI_AWARENESS_UNAWARE,
    GetAwarenessFromDpiAwarenessContext, GetDpiForMonitor, GetDpiForSystem, GetDpiForWindow,
    GetThreadDpiAwarenessContext, GetWindowDpiAwarenessContext, MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, IsWindowEnabled, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
    MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK,
    MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput, VIRTUAL_KEY, VK_BACK, VK_CAPITAL, VK_CONTROL,
    VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_F2, VK_F3, VK_F4, VK_F5, VK_F6, VK_F7, VK_F8,
    VK_F9, VK_F10, VK_F11, VK_F12, VK_HOME, VK_INSERT, VK_LEFT, VK_LWIN, VK_MENU, VK_NEXT,
    VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SNAPSHOT, VK_SPACE, VK_TAB, VK_UP, VkKeyScanW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GA_ROOT, GWL_EXSTYLE, GetAncestor, GetClassNameW, GetClipCursor,
    GetCursorPos, GetForegroundWindow, GetMenu, GetMenuItemCount, GetMenuItemID, GetMenuState,
    GetMenuStringW, GetSubMenu, GetSystemMetrics, GetWindowLongW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, MF_BYPOSITION, MF_DISABLED, MF_GRAYED, OBJID_CLIENT, PW_RENDERFULLCONTENT,
    PostMessageW, SM_CXDRAG, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYDRAG, SM_CYSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_RESTORE, SWP_NOACTIVATE,
    SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindow, WM_COMMAND, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WS_EX_TOOLWINDOW, WindowFromPoint,
};
use windows_sys::core::BOOL;
use windows_sys::core::{GUID, HRESULT};

use super::{
    AppInfo, CaptureRequest, CaptureResponse, ClipboardRequest, ClipboardResponse, CursorPosition,
    DesktopState, ElementInfo, FrameRequest, InputBatch, Platform, RawCapture, ScreenSize,
    SetValueTarget, WindowInfo, WindowState, WindowStateQuery, WindowsRequest, WindowsResponse,
};
use crate::DriverError;
use crate::payload::{
    Button, ClickPosition, ClickRequest, DeliveryMode, DragRequest, HotkeyRequest,
    InvokeMenuRequest, MoveCursorRequest, PressKeyRequest, ScrollRequest, SetWindowFrameRequest,
    Target, TypeTextRequest,
};
use crate::scale_rgba;
use crate::win_plan;

const MAX_CAPTURE_PIXELS: i64 = 64_000_000;
const MAX_WINDOWS: usize = 512;
const MAX_APPS: usize = 512;
const MAX_ELEMENTS_VISITED_FACTOR: u32 = 4;
const MAX_ELEMENTS_VISITED_CAP: u32 = 4_000;
const MAX_LABEL_CHARS: usize = 512;
const MAX_VALUE_CHARS: usize = 512;
const MAX_TITLE_CHARS: usize = 512;
const MAX_CLASS_CHARS: usize = 256;
const MAX_MENU_TEXT: usize = 512;
const CLIPBOARD_RETRIES: u32 = 10;
const CLIPBOARD_RETRY_MS: u64 = 20;
const MK_LBUTTON: usize = 0x0001;
const MK_RBUTTON: usize = 0x0002;
const MK_MBUTTON: usize = 0x0010;

const IID_IACCESSIBLE: GUID = GUID::from_u128(0x618736e0_3c3d_11cf_810c_00aa00389b71);
const IID_IUIAUTOMATION: GUID = GUID::from_u128(0x30cbe57d_d9d0_452a_ab13_7ac5ac4825ee);
const IID_IUIAUTOMATION_INVOKE_PATTERN: GUID =
    GUID::from_u128(0xfb377fbe_8ea6_46d5_9c73_6499642d3059);
const IID_IUIAUTOMATION_VALUE_PATTERN: GUID =
    GUID::from_u128(0xa94cd8b1_0844_4cd6_9d2d_640537ab39e9);
const UIA_INVOKE_PATTERN: i32 = 10000;
const UIA_VALUE_PATTERN: i32 = 10002;
const UIA_EXPAND_COLLAPSE_PATTERN: i32 = 10005;
const UIA_SELECTION_ITEM_PATTERN: i32 = 10010;
const UIA_TOGGLE_PATTERN: i32 = 10015;
const UIA_MAX_SET_VALUE_ELEMENTS: u32 = 2_000;

#[derive(Default)]
pub struct WindowsPlatform;

impl WindowsPlatform {
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

fn rejected(code: &'static str, message: &'static str) -> DriverError {
    DriverError::rejected(code, message)
}

fn applied_error(code: &'static str, message: &'static str) -> DriverError {
    DriverError::applied(code, message)
}

fn from_wide(buffer: &[u16]) -> String {
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

fn truncate_chars(text: String, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text;
    }
    text.chars().take(limit).collect()
}

fn window_text(hwnd: HWND) -> String {
    unsafe {
        let length = GetWindowTextLengthW(hwnd);
        if length <= 0 {
            return String::new();
        }
        let mut buffer = vec![0u16; (length as usize).min(MAX_TITLE_CHARS) + 1];
        let copied = GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32);
        if copied <= 0 {
            return String::new();
        }
        from_wide(&buffer[..copied as usize])
    }
}

fn class_name(hwnd: HWND) -> String {
    unsafe {
        let mut buffer = vec![0u16; MAX_CLASS_CHARS + 1];
        let copied = GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32);
        if copied <= 0 {
            return String::new();
        }
        from_wide(&buffer[..copied as usize])
    }
}

fn window_rect(hwnd: HWND) -> Option<(i32, i32, i32, i32)> {
    unsafe {
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return None;
        }
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        if width <= 0 || height <= 0 {
            return None;
        }
        Some((rect.left, rect.top, width, height))
    }
}

fn window_pid(hwnd: HWND) -> u32 {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        pid
    }
}

fn process_image_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buffer = vec![0u16; 1024];
        let mut size = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size);
        CloseHandle(handle);
        if ok == 0 || size == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buffer[..size as usize]))
    }
}

fn process_name(pid: u32) -> String {
    let Some(path) = process_image_path(pid) else {
        return String::new();
    };
    let base = path.rsplit(['\\', '/']).next().unwrap_or("").to_string();
    if base.len() > 4 && base[base.len() - 4..].eq_ignore_ascii_case(".exe") {
        base[..base.len() - 4].to_string()
    } else {
        base
    }
}

fn virtual_screen() -> (i32, i32, i32, i32) {
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let mut width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let mut height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if width <= 0 || height <= 0 {
            width = GetSystemMetrics(SM_CXSCREEN);
            height = GetSystemMetrics(SM_CYSCREEN);
            return (0, 0, width.max(1), height.max(1));
        }
        (x, y, width, height)
    }
}

fn primary_screen() -> (i32, i32) {
    unsafe {
        let width = GetSystemMetrics(SM_CXSCREEN).max(1);
        let height = GetSystemMetrics(SM_CYSCREEN).max(1);
        (width, height)
    }
}

fn scale_factor() -> f64 {
    unsafe {
        let dpi = GetDpiForSystem();
        if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 }
    }
}

/// Owns the screen DC, compatible memory DC and selected bitmap for one
/// capture so every early return or error path releases GDI handles in
/// reverse acquisition order.
struct CaptureDc {
    screen_dc: HDC,
    mem_dc: HDC,
    bitmap: HBITMAP,
    previous: Option<HGDIOBJ>,
}

impl CaptureDc {
    fn new(width: i32, height: i32) -> Result<Self, DriverError> {
        unsafe {
            let screen_dc = GetDC(std::ptr::null_mut());
            if screen_dc.is_null() {
                return Err(rejected(
                    "CAPTURE_FAILED",
                    "could not open the screen device context",
                ));
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.is_null() {
                ReleaseDC(std::ptr::null_mut(), screen_dc);
                return Err(rejected(
                    "CAPTURE_FAILED",
                    "could not create a capture device context",
                ));
            }
            let bitmap = CreateCompatibleBitmap(screen_dc, width, height);
            if bitmap.is_null() {
                DeleteDC(mem_dc);
                ReleaseDC(std::ptr::null_mut(), screen_dc);
                return Err(rejected(
                    "CAPTURE_FAILED",
                    "could not allocate a capture bitmap",
                ));
            }
            let previous = SelectObject(mem_dc, bitmap);
            Ok(Self {
                screen_dc,
                mem_dc,
                bitmap,
                previous: Some(previous),
            })
        }
    }

    fn deselect(&mut self) {
        if let Some(previous) = self.previous.take() {
            unsafe {
                SelectObject(self.mem_dc, previous);
            }
        }
    }

    fn read_bgra(&mut self, width: i32, height: i32) -> Result<Vec<u8>, DriverError> {
        self.deselect();
        unsafe {
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = width;
            info.bmiHeader.biHeight = -height;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB;
            let mut bgra = vec![0u8; (width as usize) * (height as usize) * 4];
            let lines = GetDIBits(
                self.mem_dc,
                self.bitmap,
                0,
                height as u32,
                bgra.as_mut_ptr().cast::<c_void>(),
                &mut info,
                DIB_RGB_COLORS,
            );
            if lines == 0 {
                return Err(rejected("CAPTURE_FAILED", "could not read captured pixels"));
            }
            Ok(bgra)
        }
    }
}

impl Drop for CaptureDc {
    fn drop(&mut self) {
        self.deselect();
        unsafe {
            DeleteObject(self.bitmap);
            DeleteDC(self.mem_dc);
            ReleaseDC(std::ptr::null_mut(), self.screen_dc);
        }
    }
}

/// Logical `(width, height)` that `PrintWindow` renders into for a
/// DPI-virtualized window when called from a per-monitor-aware thread.
fn print_window_logical_size(hwnd: HWND, width: i32, height: i32) -> Option<(i32, i32)> {
    unsafe {
        if GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext())
            != DPI_AWARENESS_PER_MONITOR_AWARE
        {
            return None;
        }
        if !matches!(
            GetAwarenessFromDpiAwarenessContext(GetWindowDpiAwarenessContext(hwnd)),
            DPI_AWARENESS_UNAWARE | DPI_AWARENESS_SYSTEM_AWARE
        ) {
            return None;
        }
        let root = GetAncestor(hwnd, GA_ROOT);
        let monitor = MonitorFromWindow(
            if root.is_null() { hwnd } else { root },
            MONITOR_DEFAULTTONEAREST,
        );
        if monitor.is_null() {
            return None;
        }
        let (mut monitor_x, mut monitor_y) = (0u32, 0u32);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut monitor_x, &mut monitor_y) < 0 {
            return None;
        }
        win_plan::scale_logical_dims(width, height, GetDpiForWindow(hwnd), (monitor_x, monitor_y))
    }
}

fn finish_capture(
    bgra: Vec<u8>,
    capture_width: i32,
    capture_height: i32,
    target_width: i32,
    target_height: i32,
    origin_x: i32,
    origin_y: i32,
) -> RawCapture {
    let mut rgba = vec![0u8; bgra.len()];
    for (source, target) in bgra.chunks_exact(4).zip(rgba.chunks_exact_mut(4)) {
        target[0] = source[2];
        target[1] = source[1];
        target[2] = source[0];
        target[3] = 255;
    }
    let rgba = if (capture_width, capture_height) != (target_width, target_height) {
        scale_rgba(
            &rgba,
            capture_width as u32,
            capture_height as u32,
            target_width as u32,
            target_height as u32,
        )
    } else {
        rgba
    };
    RawCapture {
        rgba,
        width: target_width as u32,
        height: target_height as u32,
        origin_x,
        origin_y,
    }
}

fn capture_rect(
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    window: Option<HWND>,
) -> Result<RawCapture, DriverError> {
    if width <= 0 || height <= 0 {
        return Err(rejected("CAPTURE_FAILED", "target has no drawable area"));
    }
    let pixels = i64::from(width) * i64::from(height);
    if pixels > MAX_CAPTURE_PIXELS {
        return Err(rejected(
            "CAPTURE_TOO_LARGE",
            "capture area exceeds the pixel bound",
        ));
    }
    if win_plan::checked_bgra_byte_len(width, height).is_none() {
        return Err(rejected(
            "CAPTURE_TOO_LARGE",
            "capture area exceeds the pixel bound",
        ));
    }
    let logical = window.and_then(|hwnd| print_window_logical_size(hwnd, width, height));
    let (capture_width, capture_height) = logical.unwrap_or((width, height));
    let mut dc = CaptureDc::new(capture_width, capture_height)?;
    let ok = unsafe {
        match window {
            Some(hwnd) => PrintWindow(hwnd, dc.mem_dc, PW_RENDERFULLCONTENT) != 0,
            None => {
                BitBlt(
                    dc.mem_dc,
                    0,
                    0,
                    capture_width,
                    capture_height,
                    dc.screen_dc,
                    x,
                    y,
                    SRCCOPY,
                ) != 0
            }
        }
    };
    if !ok {
        if let (Some(hwnd), Some(_)) = (window, logical) {
            drop(dc);
            let mut physical = CaptureDc::new(width, height)?;
            if unsafe { PrintWindow(hwnd, physical.mem_dc, PW_RENDERFULLCONTENT) } == 0 {
                return Err(rejected(
                    "CAPTURE_FAILED",
                    "the platform capture call failed",
                ));
            }
            let bgra = physical.read_bgra(width, height)?;
            return Ok(finish_capture(bgra, width, height, width, height, x, y));
        }
        return Err(rejected(
            "CAPTURE_FAILED",
            "the platform capture call failed",
        ));
    }
    let bgra = dc.read_bgra(capture_width, capture_height)?;
    Ok(finish_capture(
        bgra,
        capture_width,
        capture_height,
        width,
        height,
        x,
        y,
    ))
}

fn mouse_input(flags: u32, dx: i32, dy: i32, data: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn key_input(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk as VIRTUAL_KEY,
                wScan: scan,
                dwFlags: flags as KEYBD_EVENT_FLAGS,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send_inputs(inputs: &[INPUT]) -> Result<(), DriverError> {
    if inputs.is_empty() {
        return Ok(());
    }
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    };
    if sent == inputs.len() as u32 {
        Ok(())
    } else if sent == 0 {
        Err(rejected(
            "SEND_INPUT_BLOCKED",
            "SendInput was blocked by the desktop",
        ))
    } else {
        Err(applied_error(
            "SEND_INPUT_PARTIAL",
            "SendInput delivered only part of the input batch",
        ))
    }
}

fn normalize_point(x: i32, y: i32) -> (i32, i32) {
    let (vx, vy, vw, vh) = virtual_screen();
    let nx = ((f64::from(x - vx) * 65535.0) / f64::from((vw - 1).max(1))).round() as i32;
    let ny = ((f64::from(y - vy) * 65535.0) / f64::from((vh - 1).max(1))).round() as i32;
    (nx.clamp(0, 65535), ny.clamp(0, 65535))
}

fn move_pointer(x: i32, y: i32) -> Result<(), DriverError> {
    let (nx, ny) = normalize_point(x, y);
    let input = mouse_input(
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        nx,
        ny,
        0,
    );
    send_inputs(&[input])
}

fn cursor_position() -> Option<(i32, i32)> {
    unsafe {
        let mut point = POINT::default();
        if GetCursorPos(&mut point) == 0 {
            None
        } else {
            Some((point.x, point.y))
        }
    }
}

fn cursor_clip() -> Option<(i32, i32, i32, i32)> {
    unsafe {
        let mut rect = RECT::default();
        if GetClipCursor(&mut rect) == 0 {
            None
        } else {
            Some((rect.left, rect.top, rect.right, rect.bottom))
        }
    }
}

fn wait_for_cursor_placement(x: i32, y: i32) -> bool {
    let deadline = Instant::now() + Duration::from_millis(100);
    loop {
        if win_plan::cursor_placement_matches((x, y), cursor_position()) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn ensure_point_on_desktop(x: i32, y: i32) -> Result<(), DriverError> {
    let (vx, vy, vw, vh) = virtual_screen();
    if x < vx || y < vy || x >= vx.saturating_add(vw) || y >= vy.saturating_add(vh) {
        return Err(rejected(
            "INVALID_ARGUMENT",
            "point is outside the virtual desktop",
        ));
    }
    Ok(())
}

fn button_flags(button: Button) -> (u32, u32) {
    match button {
        Button::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
        Button::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        Button::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
    }
}

fn vk_for_key(name: &str) -> Option<u16> {
    let upper = name.to_ascii_uppercase();
    let vk = match upper.as_str() {
        "CTRL" | "CONTROL" => VK_CONTROL,
        "ALT" => VK_MENU,
        "SHIFT" => VK_SHIFT,
        "WIN" | "SUPER" | "CMD" => VK_LWIN,
        "ENTER" | "RETURN" => VK_RETURN,
        "TAB" => VK_TAB,
        "ESC" | "ESCAPE" => VK_ESCAPE,
        "SPACE" => VK_SPACE,
        "BACKSPACE" => VK_BACK,
        "DELETE" | "DEL" => VK_DELETE,
        "INSERT" => VK_INSERT,
        "HOME" => VK_HOME,
        "END" => VK_END,
        "PAGEUP" => VK_PRIOR,
        "PAGEDOWN" => VK_NEXT,
        "UP" => VK_UP,
        "DOWN" => VK_DOWN,
        "LEFT" => VK_LEFT,
        "RIGHT" => VK_RIGHT,
        "PRINTSCREEN" => VK_SNAPSHOT,
        "CAPSLOCK" => VK_CAPITAL,
        "F1" => VK_F1,
        "F2" => VK_F2,
        "F3" => VK_F3,
        "F4" => VK_F4,
        "F5" => VK_F5,
        "F6" => VK_F6,
        "F7" => VK_F7,
        "F8" => VK_F8,
        "F9" => VK_F9,
        "F10" => VK_F10,
        "F11" => VK_F11,
        "F12" => VK_F12,
        _ => {
            let mut chars = name.chars();
            match (chars.next(), chars.next()) {
                (Some(ch), None) if ch.is_ascii_alphanumeric() => ch.to_ascii_uppercase() as u16,
                (Some(ch), None) if ch.is_ascii_graphic() => {
                    let scan = unsafe { VkKeyScanW(ch as u16) };
                    if scan == -1 {
                        return None;
                    }
                    (scan & 0xFF) as u16
                }
                _ => return None,
            }
        }
    };
    Some(vk)
}

fn press_keys(vks: &[u16]) -> Result<(), DriverError> {
    let mut down = Vec::with_capacity(vks.len());
    let mut up = Vec::with_capacity(vks.len());
    for &vk in vks {
        down.push(key_input(vk, 0, 0));
    }
    for &vk in vks.iter().rev() {
        up.push(key_input(vk, 0, KEYEVENTF_KEYUP));
    }
    send_inputs(&down)?;
    std::thread::sleep(Duration::from_millis(35));
    send_inputs(&up).map_err(|error| {
        if error.applied {
            error
        } else {
            DriverError::applied(error.code, error.message)
        }
    })
}

fn type_text_impl(text: &str, cancel: &AtomicBool) -> Result<(), DriverError> {
    let mut batch: Vec<INPUT> = Vec::new();
    let mut sent_any = false;
    let flush = |batch: &mut Vec<INPUT>, sent_any: &mut bool| -> Result<(), DriverError> {
        if batch.is_empty() {
            return Ok(());
        }
        let result = send_inputs(batch);
        batch.clear();
        match result {
            Ok(()) => {
                *sent_any = true;
                Ok(())
            }
            Err(error) if *sent_any && !error.applied => {
                Err(DriverError::applied(error.code, error.message))
            }
            Err(error) => Err(error),
        }
    };
    for ch in text.chars() {
        if cancel.load(Ordering::SeqCst) {
            return Err(DriverError::cancelled());
        }
        if ch == '\r' {
            continue;
        }
        if ch == '\n' {
            batch.push(key_input(VK_RETURN, 0, 0));
            batch.push(key_input(VK_RETURN, 0, KEYEVENTF_KEYUP));
        } else {
            let mut units = [0u16; 2];
            for &unit in ch.encode_utf16(&mut units).iter() {
                batch.push(key_input(0, unit, KEYEVENTF_UNICODE));
                batch.push(key_input(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
            }
        }
        if batch.len() >= 200 {
            flush(&mut batch, &mut sent_any)?;
        }
    }
    flush(&mut batch, &mut sent_any)?;
    Ok(())
}

fn resolve_window_target(target: &Target) -> Result<Option<HWND>, DriverError> {
    match target {
        Target::Desktop => Ok(None),
        Target::Window { window_id, pid } => {
            let hwnd = *window_id as usize as HWND;
            unsafe {
                if IsWindow(hwnd) == 0 {
                    return Err(rejected(
                        "WINDOW_NOT_FOUND",
                        "no window with that id is open",
                    ));
                }
            }
            if let Some(expected) = pid {
                if window_pid(hwnd) != *expected {
                    return Err(rejected(
                        "WINDOW_NOT_FOUND",
                        "the window does not belong to the requested process",
                    ));
                }
            }
            Ok(Some(hwnd))
        }
    }
}

fn desktop_point_for(target: &Target, x: f64, y: f64) -> Result<(i32, i32), DriverError> {
    match target {
        Target::Desktop => Ok((x.round() as i32, y.round() as i32)),
        Target::Window { window_id, .. } => {
            let hwnd = *window_id as usize as HWND;
            let (wx, wy, _, _) = window_rect(hwnd)
                .ok_or_else(|| rejected("WINDOW_NOT_FOUND", "the window has no drawable area"))?;
            Ok((wx + x.round() as i32, wy + y.round() as i32))
        }
    }
}

fn focus_window_impl(hwnd: HWND) -> bool {
    unsafe {
        if IsWindow(hwnd) == 0 {
            return false;
        }
        if GetForegroundWindow() == hwnd {
            return true;
        }
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        let mut dummy = 0u32;
        GetWindowThreadProcessId(hwnd, &mut dummy);
        let foreground = GetForegroundWindow();
        let foreground_thread = if foreground.is_null() {
            0
        } else {
            let mut foreground_pid = 0u32;
            GetWindowThreadProcessId(foreground, &mut foreground_pid)
        };
        let self_thread = GetCurrentThreadId();
        let attached = foreground_thread != 0
            && foreground_thread != self_thread
            && AttachThreadInput(foreground_thread, self_thread, 1) != 0;
        let mut ok = SetForegroundWindow(hwnd) != 0;
        if !ok {
            let alt_down = key_input(VK_MENU, 0, 0);
            let alt_up = key_input(VK_MENU, 0, KEYEVENTF_KEYUP);
            let _ = send_inputs(&[alt_down]);
            let _ = send_inputs(&[alt_up]);
            ok = SetForegroundWindow(hwnd) != 0;
        }
        if attached {
            AttachThreadInput(foreground_thread, self_thread, 0);
        }
        if !ok {
            return false;
        }
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(250) {
            if GetForegroundWindow() == hwnd {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        GetForegroundWindow() == hwnd
    }
}

fn open_clipboard() -> bool {
    for _ in 0..CLIPBOARD_RETRIES {
        if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
            return true;
        }
        std::thread::sleep(Duration::from_millis(CLIPBOARD_RETRY_MS));
    }
    false
}

fn clipboard_read_impl(limit_chars: usize) -> Result<String, DriverError> {
    if !open_clipboard() {
        return Err(rejected("CLIPBOARD_FAILED", "could not open the clipboard"));
    }
    let result = unsafe {
        if IsClipboardFormatAvailable(u32::from(CF_UNICODETEXT)) == 0 {
            Ok(String::new())
        } else {
            let handle = GetClipboardData(u32::from(CF_UNICODETEXT));
            if handle.is_null() {
                Ok(String::new())
            } else {
                let pointer = GlobalLock(handle) as *const u16;
                if pointer.is_null() {
                    Err(rejected(
                        "CLIPBOARD_FAILED",
                        "could not lock clipboard text",
                    ))
                } else {
                    let mut units = Vec::new();
                    let mut index = 0usize;
                    while index < limit_chars {
                        let unit = *pointer.add(index);
                        if unit == 0 {
                            break;
                        }
                        units.push(unit);
                        index += 1;
                    }
                    GlobalUnlock(handle);
                    if units
                        .last()
                        .is_some_and(|unit| (0xD800..=0xDBFF).contains(unit))
                    {
                        units.pop();
                    }
                    Ok(String::from_utf16_lossy(&units))
                }
            }
        }
    };
    unsafe {
        CloseClipboard();
    }
    result
}

fn clipboard_write_impl(text: &str) -> Result<(), DriverError> {
    if !open_clipboard() {
        return Err(rejected("CLIPBOARD_FAILED", "could not open the clipboard"));
    }
    let result = unsafe {
        if EmptyClipboard() == 0 {
            Err(rejected(
                "CLIPBOARD_FAILED",
                "could not clear the clipboard",
            ))
        } else {
            let units: Vec<u16> = text.encode_utf16().collect();
            let bytes = (units.len() + 1) * size_of::<u16>();
            let global = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if global.is_null() {
                Err(applied_error(
                    "CLIPBOARD_FAILED",
                    "could not allocate clipboard memory",
                ))
            } else {
                let pointer = GlobalLock(global) as *mut u16;
                if pointer.is_null() {
                    GlobalFree(global);
                    Err(applied_error(
                        "CLIPBOARD_FAILED",
                        "could not lock clipboard memory",
                    ))
                } else {
                    for (index, unit) in units.iter().enumerate() {
                        *pointer.add(index) = *unit;
                    }
                    *pointer.add(units.len()) = 0;
                    GlobalUnlock(global);
                    if SetClipboardData(u32::from(CF_UNICODETEXT), global).is_null() {
                        GlobalFree(global);
                        Err(applied_error(
                            "CLIPBOARD_FAILED",
                            "could not publish clipboard text",
                        ))
                    } else {
                        Ok(())
                    }
                }
            }
        }
    };
    unsafe {
        CloseClipboard();
    }
    result
}

struct EnumWindowsContext {
    windows: Vec<WindowInfo>,
    pid_filter: Option<u32>,
    on_screen_only: bool,
    foreground: HWND,
    z_counter: i64,
    names: HashMap<u32, String>,
    truncated: bool,
}

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let Some(context) = (unsafe { (lparam as *mut EnumWindowsContext).as_mut() }) else {
        return 0;
    };
    if context.windows.len() >= MAX_WINDOWS {
        context.truncated = true;
        return 0;
    }
    unsafe {
        if IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        if GetWindowTextLengthW(hwnd) <= 0 {
            return 1;
        }
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        if (ex_style & WS_EX_TOOLWINDOW as i32) != 0 {
            return 1;
        }
        let Some((x, y, width, height)) = window_rect(hwnd) else {
            return 1;
        };
        let pid = window_pid(hwnd);
        if let Some(filter) = context.pid_filter {
            if pid != filter {
                return 1;
            }
        }
        let minimized = IsIconic(hwnd) != 0;
        let (vx, vy, vw, vh) = virtual_screen();
        let intersects = x < vx.saturating_add(vw)
            && y < vy.saturating_add(vh)
            && x.saturating_add(width) > vx
            && y.saturating_add(height) > vy;
        let is_on_screen = !minimized && intersects;
        if context.on_screen_only && !is_on_screen {
            return 1;
        }
        let app_name = context
            .names
            .entry(pid)
            .or_insert_with(|| process_name(pid))
            .clone();
        let z_index = context.z_counter;
        context.z_counter -= 1;
        context.windows.push(WindowInfo {
            window_id: hwnd as usize as u64,
            pid: Some(pid),
            app_name,
            title: truncate_chars(window_text(hwnd), MAX_TITLE_CHARS),
            class: class_name(hwnd),
            x: f64::from(x),
            y: f64::from(y),
            width: f64::from(width),
            height: f64::from(height),
            is_on_screen,
            minimized,
            foreground: hwnd == context.foreground,
            z_index,
        });
    }
    1
}

fn list_windows_impl(
    pid: Option<u32>,
    on_screen_only: bool,
) -> Result<Vec<WindowInfo>, DriverError> {
    let mut context = EnumWindowsContext {
        windows: Vec::new(),
        pid_filter: pid,
        on_screen_only,
        foreground: unsafe { GetForegroundWindow() },
        z_counter: 0,
        names: HashMap::new(),
        truncated: false,
    };
    unsafe {
        EnumWindows(
            Some(enum_windows_proc),
            (&mut context as *mut EnumWindowsContext) as LPARAM,
        );
    }
    Ok(context.windows)
}

fn list_apps_impl() -> Result<Vec<AppInfo>, DriverError> {
    let foreground_pid = unsafe {
        let foreground = GetForegroundWindow();
        if foreground.is_null() {
            0
        } else {
            window_pid(foreground)
        }
    };
    let mut apps = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot.is_null() || snapshot == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return Err(rejected("APP_LIST_FAILED", "could not enumerate processes"));
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snapshot, &mut entry);
        while ok != 0 && apps.len() < MAX_APPS {
            let pid = entry.th32ProcessID;
            if pid != 0 {
                let raw = from_wide(&entry.szExeFile);
                let lower = raw.to_ascii_lowercase();
                let name = if lower.ends_with(".exe") {
                    raw[..raw.len() - 4].to_string()
                } else {
                    raw
                };
                apps.push(AppInfo {
                    pid,
                    name,
                    running: true,
                    active: pid == foreground_pid,
                    launch_path: process_image_path(pid),
                });
            }
            ok = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    apps.sort_by(|left, right| {
        left.name
            .to_ascii_lowercase()
            .cmp(&right.name.to_ascii_lowercase())
            .then(left.pid.cmp(&right.pid))
    });
    Ok(apps)
}

// ---------------------------------------------------------------------------
// Bounded MSAA accessibility walk
// ---------------------------------------------------------------------------

#[repr(C)]
struct IAccessibleVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_type_info_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
    get_type_info: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT,
    get_ids_of_names: unsafe extern "system" fn(
        *mut c_void,
        *const GUID,
        *const *const u16,
        u32,
        u32,
        *mut i32,
    ) -> HRESULT,
    invoke: unsafe extern "system" fn(
        *mut c_void,
        i32,
        *const GUID,
        u32,
        u16,
        *mut c_void,
        *mut VARIANT,
        *mut c_void,
        *mut u32,
    ) -> HRESULT,
    get_acc_parent: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    get_acc_child_count: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    get_acc_child: unsafe extern "system" fn(*mut c_void, VARIANT, *mut *mut c_void) -> HRESULT,
    get_acc_name: unsafe extern "system" fn(*mut c_void, VARIANT, *mut *const u16) -> HRESULT,
    get_acc_value: unsafe extern "system" fn(*mut c_void, VARIANT, *mut *const u16) -> HRESULT,
    get_acc_description:
        unsafe extern "system" fn(*mut c_void, VARIANT, *mut *const u16) -> HRESULT,
    get_acc_role: unsafe extern "system" fn(*mut c_void, VARIANT, *mut VARIANT) -> HRESULT,
    get_acc_state: unsafe extern "system" fn(*mut c_void, VARIANT, *mut VARIANT) -> HRESULT,
    get_acc_help: unsafe extern "system" fn(*mut c_void, VARIANT, *mut *const u16) -> HRESULT,
    get_acc_help_topic:
        unsafe extern "system" fn(*mut c_void, *mut *const u16, VARIANT, *mut i32) -> HRESULT,
    get_acc_keyboard_shortcut:
        unsafe extern "system" fn(*mut c_void, VARIANT, *mut *const u16) -> HRESULT,
    get_acc_focus: unsafe extern "system" fn(*mut c_void, *mut VARIANT) -> HRESULT,
    get_acc_selection: unsafe extern "system" fn(*mut c_void, *mut VARIANT) -> HRESULT,
    get_acc_default_action:
        unsafe extern "system" fn(*mut c_void, VARIANT, *mut *const u16) -> HRESULT,
    acc_select: unsafe extern "system" fn(*mut c_void, i32, VARIANT) -> HRESULT,
    acc_location: unsafe extern "system" fn(
        *mut c_void,
        *mut i32,
        *mut i32,
        *mut i32,
        *mut i32,
        VARIANT,
    ) -> HRESULT,
    acc_navigate: unsafe extern "system" fn(*mut c_void, i32, VARIANT, *mut VARIANT) -> HRESULT,
    acc_hit_test: unsafe extern "system" fn(*mut c_void, i32, i32, *mut VARIANT) -> HRESULT,
    acc_do_default_action: unsafe extern "system" fn(*mut c_void, VARIANT) -> HRESULT,
    put_acc_name: unsafe extern "system" fn(*mut c_void, VARIANT, *const u16) -> HRESULT,
    put_acc_value: unsafe extern "system" fn(*mut c_void, VARIANT, *const u16) -> HRESULT,
}

struct Accessible {
    pointer: *mut c_void,
    owned: bool,
}

impl Accessible {
    unsafe fn from_raw(pointer: *mut c_void) -> Self {
        Self {
            pointer,
            owned: true,
        }
    }

    unsafe fn borrow(pointer: *mut c_void) -> Self {
        Self {
            pointer,
            owned: false,
        }
    }

    unsafe fn vtable(&self) -> &IAccessibleVtbl {
        unsafe { &**(self.pointer as *mut *const IAccessibleVtbl) }
    }

    unsafe fn child_count(&self) -> i32 {
        let mut count = 0i32;
        let hr = unsafe { (self.vtable().get_acc_child_count)(self.pointer, &mut count) };
        if hr < 0 || count < 0 { 0 } else { count }
    }

    unsafe fn child_object(&self, child_id: i32) -> Option<Accessible> {
        let mut dispatch: *mut c_void = std::ptr::null_mut();
        let hr = unsafe {
            (self.vtable().get_acc_child)(self.pointer, child_variant(child_id), &mut dispatch)
        };
        if hr < 0 || dispatch.is_null() {
            return None;
        }
        let mut accessible: *mut c_void = std::ptr::null_mut();
        let vtbl = unsafe { &**(dispatch as *mut *const IAccessibleVtbl) };
        let query_hr =
            unsafe { (vtbl.query_interface)(dispatch, &IID_IACCESSIBLE, &mut accessible) };
        unsafe {
            (vtbl.release)(dispatch);
        }
        if query_hr < 0 || accessible.is_null() {
            None
        } else {
            Some(unsafe { Accessible::from_raw(accessible) })
        }
    }

    unsafe fn name(&self, child_id: i32) -> Option<String> {
        let mut bstr: *const u16 = std::ptr::null();
        let hr = unsafe {
            (self.vtable().get_acc_name)(self.pointer, child_variant(child_id), &mut bstr)
        };
        if hr < 0 || bstr.is_null() {
            return None;
        }
        let text = unsafe { bstr_to_string(bstr) };
        Some(truncate_chars(text, MAX_LABEL_CHARS))
    }

    unsafe fn value(&self, child_id: i32) -> Option<String> {
        let mut bstr: *const u16 = std::ptr::null();
        let hr = unsafe {
            (self.vtable().get_acc_value)(self.pointer, child_variant(child_id), &mut bstr)
        };
        if hr < 0 || bstr.is_null() {
            return None;
        }
        let text = unsafe { bstr_to_string(bstr) };
        Some(truncate_chars(text, MAX_VALUE_CHARS))
    }

    unsafe fn default_action(&self, child_id: i32) -> Option<String> {
        let mut bstr: *const u16 = std::ptr::null();
        let hr = unsafe {
            (self.vtable().get_acc_default_action)(self.pointer, child_variant(child_id), &mut bstr)
        };
        if hr < 0 || bstr.is_null() {
            return None;
        }
        let text = unsafe { bstr_to_string(bstr) };
        Some(truncate_chars(text, 64))
    }

    unsafe fn role(&self, child_id: i32) -> Option<i32> {
        let mut variant = VARIANT::default();
        unsafe { VariantInit(&mut variant) };
        let hr = unsafe {
            (self.vtable().get_acc_role)(self.pointer, child_variant(child_id), &mut variant)
        };
        let value = unsafe { variant_i32(&variant) };
        unsafe { VariantClear(&mut variant) };
        if hr < 0 { None } else { value }
    }

    unsafe fn state(&self, child_id: i32) -> Option<i32> {
        let mut variant = VARIANT::default();
        unsafe { VariantInit(&mut variant) };
        let hr = unsafe {
            (self.vtable().get_acc_state)(self.pointer, child_variant(child_id), &mut variant)
        };
        let value = unsafe { variant_i32(&variant) };
        unsafe { VariantClear(&mut variant) };
        if hr < 0 { None } else { value }
    }

    unsafe fn location(&self, child_id: i32) -> Option<(f64, f64, f64, f64)> {
        let mut left = 0i32;
        let mut top = 0i32;
        let mut width = 0i32;
        let mut height = 0i32;
        let hr = unsafe {
            (self.vtable().acc_location)(
                self.pointer,
                &mut left,
                &mut top,
                &mut width,
                &mut height,
                child_variant(child_id),
            )
        };
        if hr < 0 || width <= 0 || height <= 0 {
            None
        } else {
            Some((
                f64::from(left),
                f64::from(top),
                f64::from(width),
                f64::from(height),
            ))
        }
    }
}

impl Drop for Accessible {
    fn drop(&mut self) {
        if self.owned && !self.pointer.is_null() {
            unsafe {
                (self.vtable().release)(self.pointer);
            }
        }
    }
}

fn child_variant(child_id: i32) -> VARIANT {
    let mut variant = VARIANT::default();
    variant.Anonymous.Anonymous.vt = VT_I4;
    variant.Anonymous.Anonymous.Anonymous.lVal = child_id;
    variant
}

unsafe fn variant_i32(variant: &VARIANT) -> Option<i32> {
    unsafe {
        if variant.Anonymous.Anonymous.vt == VT_I4 {
            Some(variant.Anonymous.Anonymous.Anonymous.lVal)
        } else {
            None
        }
    }
}

unsafe fn bstr_to_string(bstr: *const u16) -> String {
    unsafe {
        let length = SysStringLen(bstr) as usize;
        let slice = std::slice::from_raw_parts(bstr, length);
        let text = String::from_utf16_lossy(slice);
        SysFreeString(bstr);
        text
    }
}

fn role_name(role: i32) -> &'static str {
    match role {
        1 => "titlebar",
        2 => "menubar",
        3 => "scrollbar",
        8 => "alert",
        9 => "window",
        10 => "client",
        11 => "menupopup",
        12 => "menuitem",
        13 => "tooltip",
        14 => "application",
        15 => "document",
        16 => "pane",
        18 => "dialog",
        20 => "group",
        21 => "separator",
        22 => "toolbar",
        23 => "statusbar",
        24 => "table",
        25 => "columnheader",
        26 => "rowheader",
        27 => "column",
        28 => "row",
        29 => "cell",
        30 => "link",
        33 => "list",
        34 => "listitem",
        35 => "outline",
        36 => "outlineitem",
        37 => "tab",
        38 => "propertypage",
        39 => "indicator",
        40 => "graphic",
        41 => "text",
        42 => "edit",
        43 => "button",
        44 => "checkbox",
        45 => "radio",
        46 => "combobox",
        47 => "droplist",
        48 => "progressbar",
        51 => "slider",
        52 => "spinbutton",
        _ => "unknown",
    }
}

fn class_role(class: &str) -> &'static str {
    let lower = class.to_ascii_lowercase();
    match lower.as_str() {
        "button" => "button",
        "edit" | "richedit20w" | "richedit50w" => "edit",
        "static" => "text",
        "combobox" => "combobox",
        "listbox" => "list",
        "syslistview32" => "list",
        "systreeview32" => "outline",
        "sysheader32" => "columnheader",
        "systabcontrol32" => "tab",
        "msctls_progress32" => "progressbar",
        "msctls_trackbar32" => "slider",
        "msctls_updown32" => "spinbutton",
        "msctls_statusbar32" => "statusbar",
        "toolbarwindow32" => "toolbar",
        _ => "pane",
    }
}

struct WalkBudget {
    max_elements: u32,
    max_depth: u32,
    timeout_ms: u32,
    started: Instant,
    visited: u32,
    max_visited: u32,
    truncated: bool,
    truncation_reason: Option<&'static str>,
}

impl WalkBudget {
    fn new(max_elements: u32, max_depth: u32, timeout_ms: u32) -> Self {
        let max_visited = max_elements
            .saturating_mul(MAX_ELEMENTS_VISITED_FACTOR)
            .clamp(64, MAX_ELEMENTS_VISITED_CAP);
        Self {
            max_elements,
            max_depth,
            timeout_ms,
            started: Instant::now(),
            visited: 0,
            max_visited,
            truncated: false,
            truncation_reason: None,
        }
    }

    fn stop(&mut self, reason: &'static str) -> bool {
        self.truncated = true;
        if self.truncation_reason.is_none() {
            self.truncation_reason = Some(reason);
        }
        true
    }

    fn exhausted(&mut self, cancel: &AtomicBool) -> bool {
        if cancel.load(Ordering::SeqCst) {
            return self.stop("cancelled");
        }
        if self.started.elapsed() >= Duration::from_millis(u64::from(self.timeout_ms)) {
            return self.stop("timeout");
        }
        if self.visited >= self.max_visited {
            return self.stop("budget");
        }
        false
    }
}

fn matches_query(
    query: &str,
    role: &str,
    label: Option<&str>,
    automation_id: Option<&str>,
) -> bool {
    if query.is_empty() {
        return true;
    }
    let needle = query.to_ascii_lowercase();
    role.to_ascii_lowercase().contains(&needle)
        || label.is_some_and(|text| text.to_ascii_lowercase().contains(&needle))
        || automation_id.is_some_and(|text| text.to_ascii_lowercase().contains(&needle))
}

fn msaa_walk(
    hwnd: HWND,
    query: &str,
    max_elements: u32,
    max_depth: u32,
    timeout_ms: u32,
    cancel: &AtomicBool,
) -> Result<(Vec<ElementInfo>, bool, Option<&'static str>), DriverError> {
    unsafe {
        CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let mut pointer: *mut c_void = std::ptr::null_mut();
        let hr =
            AccessibleObjectFromWindow(hwnd, OBJID_CLIENT as u32, &IID_IACCESSIBLE, &mut pointer);
        if hr < 0 || pointer.is_null() {
            return Err(rejected(
                "ACCESSIBILITY_UNAVAILABLE",
                "the window did not expose an accessibility object",
            ));
        }
        let root = Accessible::from_raw(pointer);
        let mut owned: Vec<Accessible> = Vec::new();
        let mut budget = WalkBudget::new(max_elements, max_depth, timeout_ms);
        let mut elements: Vec<ElementInfo> = Vec::new();
        let mut stack: Vec<(*mut c_void, i32, u32, Option<u64>)> = Vec::new();
        let root_count = root.child_count();
        for child_id in (1..=root_count).rev() {
            stack.push((root.pointer, child_id, 1, None));
        }
        while let Some((owner_pointer, child_id, depth, parent_index)) = stack.pop() {
            if budget.exhausted(cancel) {
                break;
            }
            if elements.len() as u32 >= budget.max_elements {
                budget.stop("max_elements");
                break;
            }
            budget.visited += 1;
            let owner = Accessible::borrow(owner_pointer);
            let role_code = owner.role(child_id).unwrap_or(0);
            let role = role_name(role_code);
            let label = owner.name(child_id).filter(|text| !text.is_empty());
            let state = owner.state(child_id);
            let is_password =
                role_code == 42 && state.is_some_and(|value| (value & 0x2000_0000) != 0);
            let value = if is_password {
                None
            } else {
                owner.value(child_id).filter(|text| !text.is_empty())
            };
            let enabled = state.map(|value| (value & 0x1) == 0);
            let selected = state.map(|value| (value & 0x2) != 0);
            let frame = owner.location(child_id);
            let action = owner
                .default_action(child_id)
                .filter(|text| !text.is_empty());
            let include = matches_query(query, role, label.as_deref(), None);
            let mut index = None;
            if include {
                let element_index = elements.len() as u64;
                index = Some(element_index);
                elements.push(ElementInfo {
                    role: role.to_string(),
                    depth,
                    automation_id: None,
                    label,
                    value,
                    enabled,
                    selected,
                    is_password: if is_password { Some(true) } else { None },
                    actions: action.map(|name| vec![name]),
                    parent_index,
                    frame,
                });
            }
            if depth < budget.max_depth {
                if let Some(child_object) = owner.child_object(child_id) {
                    let count = child_object.child_count();
                    if count > 0 {
                        let child_parent = index.or(parent_index);
                        let child_pointer = child_object.pointer;
                        owned.push(child_object);
                        for grandchild in (1..=count).rev() {
                            stack.push((child_pointer, grandchild, depth + 1, child_parent));
                        }
                    }
                }
            } else if owner.child_object(child_id).is_some() {
                budget.stop("max_depth");
            }
        }
        drop(owned);
        drop(root);
        if cancel.load(Ordering::SeqCst) {
            return Err(DriverError::cancelled());
        }
        Ok((elements, budget.truncated, budget.truncation_reason))
    }
}

struct ChildEnumContext {
    elements: Vec<ElementInfo>,
    query: String,
    max_elements: u32,
    truncated: bool,
}

unsafe extern "system" fn enum_child_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let Some(context) = (unsafe { (lparam as *mut ChildEnumContext).as_mut() }) else {
        return 0;
    };
    if context.elements.len() as u32 >= context.max_elements {
        context.truncated = true;
        return 0;
    }
    unsafe {
        let class = class_name(hwnd);
        let role = class_role(&class);
        let label = window_text(hwnd);
        let label = if label.is_empty() {
            None
        } else {
            Some(truncate_chars(label, MAX_LABEL_CHARS))
        };
        if !matches_query(&context.query, role, label.as_deref(), None) {
            return 1;
        }
        let frame = window_rect(hwnd).map(|(x, y, width, height)| {
            (
                f64::from(x),
                f64::from(y),
                f64::from(width),
                f64::from(height),
            )
        });
        context.elements.push(ElementInfo {
            role: role.to_string(),
            depth: 1,
            automation_id: None,
            label,
            value: None,
            enabled: Some(IsWindowEnabled(hwnd) != 0),
            selected: None,
            is_password: None,
            actions: None,
            parent_index: None,
            frame,
        });
    }
    1
}

fn child_window_walk(hwnd: HWND, query: &str, max_elements: u32) -> (Vec<ElementInfo>, bool) {
    let mut context = ChildEnumContext {
        elements: Vec::new(),
        query: query.to_string(),
        max_elements,
        truncated: false,
    };
    unsafe {
        EnumChildWindows(
            hwnd,
            Some(enum_child_proc),
            (&mut context as *mut ChildEnumContext) as LPARAM,
        );
    }
    (context.elements, context.truncated)
}

// ---------------------------------------------------------------------------
// UI Automation (UIA) accessibility walk, patterns and background invoke
// ---------------------------------------------------------------------------

#[repr(C)]
struct IUnknownVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct IUIAutomationVtbl {
    base: IUnknownVtbl,
    compare_elements: usize,
    compare_runtime_ids: usize,
    get_root_element: usize,
    element_from_handle: unsafe extern "system" fn(*mut c_void, HWND, *mut *mut c_void) -> HRESULT,
    element_from_point: unsafe extern "system" fn(*mut c_void, POINT, *mut *mut c_void) -> HRESULT,
    get_focused_element: usize,
    get_root_element_build_cache: usize,
    element_from_handle_build_cache: usize,
    element_from_point_build_cache: usize,
    get_focused_element_build_cache: usize,
    create_tree_walker: usize,
    control_view_walker: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    content_view_walker: usize,
    raw_view_walker: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct IUIAutomationElementVtbl {
    base: IUnknownVtbl,
    set_focus: usize,
    get_runtime_id: usize,
    find_first: usize,
    find_all: usize,
    find_first_build_cache: usize,
    find_all_build_cache: usize,
    build_updated_cache: usize,
    get_current_property_value: usize,
    get_current_property_value_ex: usize,
    get_cached_property_value: usize,
    get_cached_property_value_ex: usize,
    get_current_pattern_as:
        unsafe extern "system" fn(*mut c_void, i32, *const GUID, *mut *mut c_void) -> HRESULT,
    get_cached_pattern_as: usize,
    get_current_pattern: unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> HRESULT,
    get_cached_pattern: usize,
    get_cached_parent: usize,
    get_cached_children: usize,
    current_process_id: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    current_control_type: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    current_localized_control_type: usize,
    current_name: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    current_accelerator_key: usize,
    current_access_key: usize,
    current_has_keyboard_focus: usize,
    current_is_keyboard_focusable: usize,
    current_is_enabled: unsafe extern "system" fn(*mut c_void, *mut BOOL) -> HRESULT,
    current_automation_id: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    current_class_name: usize,
    current_help_text: usize,
    current_culture: usize,
    current_is_control_element: usize,
    current_is_content_element: usize,
    current_is_password: unsafe extern "system" fn(*mut c_void, *mut BOOL) -> HRESULT,
    current_native_window_handle: usize,
    current_item_type: usize,
    current_is_offscreen: unsafe extern "system" fn(*mut c_void, *mut BOOL) -> HRESULT,
    current_orientation: usize,
    current_framework_id: usize,
    current_is_required_for_form: usize,
    current_item_status: usize,
    current_bounding_rectangle: unsafe extern "system" fn(*mut c_void, *mut RECT) -> HRESULT,
}

#[repr(C)]
struct IUIAutomationTreeWalkerVtbl {
    base: IUnknownVtbl,
    get_parent_element: usize,
    get_first_child_element:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT,
    get_last_child_element: usize,
    get_next_sibling_element:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct IUIAutomationInvokePatternVtbl {
    base: IUnknownVtbl,
    invoke: unsafe extern "system" fn(*mut c_void) -> HRESULT,
}

#[repr(C)]
struct IUIAutomationValuePatternVtbl {
    base: IUnknownVtbl,
    set_value: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT,
    current_value: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    current_is_read_only: unsafe extern "system" fn(*mut c_void, *mut BOOL) -> HRESULT,
}

struct ComObject<T> {
    pointer: *mut c_void,
    _marker: std::marker::PhantomData<T>,
}

impl<T> ComObject<T> {
    unsafe fn new(pointer: *mut c_void) -> Option<Self> {
        if pointer.is_null() {
            None
        } else {
            Some(Self {
                pointer,
                _marker: std::marker::PhantomData,
            })
        }
    }

    unsafe fn vtbl(&self) -> &T {
        unsafe { &**(self.pointer as *mut *const T) }
    }
}

impl<T> Drop for ComObject<T> {
    fn drop(&mut self) {
        if !self.pointer.is_null() {
            unsafe {
                let table = *(self.pointer as *mut *const IUnknownVtbl);
                ((*table).release)(self.pointer);
            }
        }
    }
}

type Uia = ComObject<IUIAutomationVtbl>;
type UiaElement = ComObject<IUIAutomationElementVtbl>;
type UiaWalker = ComObject<IUIAutomationTreeWalkerVtbl>;
type UiaInvokePattern = ComObject<IUIAutomationInvokePatternVtbl>;
type UiaValuePattern = ComObject<IUIAutomationValuePatternVtbl>;

impl Uia {
    unsafe fn create() -> Option<Self> {
        unsafe {
            CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
            let mut pointer: *mut c_void = std::ptr::null_mut();
            let hr = CoCreateInstance(
                &CUIAutomation,
                std::ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_IUIAUTOMATION,
                &mut pointer,
            );
            if hr < 0 {
                None
            } else {
                ComObject::new(pointer)
            }
        }
    }

    unsafe fn element_from_handle(&self, hwnd: HWND) -> Option<UiaElement> {
        unsafe {
            let mut pointer: *mut c_void = std::ptr::null_mut();
            let hr = (self.vtbl().element_from_handle)(self.pointer, hwnd, &mut pointer);
            if hr < 0 {
                None
            } else {
                ComObject::new(pointer)
            }
        }
    }

    unsafe fn element_from_point(&self, x: i32, y: i32) -> Option<UiaElement> {
        unsafe {
            let mut pointer: *mut c_void = std::ptr::null_mut();
            let hr = (self.vtbl().element_from_point)(self.pointer, POINT { x, y }, &mut pointer);
            if hr < 0 {
                None
            } else {
                ComObject::new(pointer)
            }
        }
    }

    unsafe fn control_view_walker(&self) -> Option<UiaWalker> {
        unsafe {
            let mut pointer: *mut c_void = std::ptr::null_mut();
            let hr = (self.vtbl().control_view_walker)(self.pointer, &mut pointer);
            if hr < 0 {
                None
            } else {
                ComObject::new(pointer)
            }
        }
    }

    unsafe fn raw_view_walker(&self) -> Option<UiaWalker> {
        unsafe {
            let mut pointer: *mut c_void = std::ptr::null_mut();
            let hr = (self.vtbl().raw_view_walker)(self.pointer, &mut pointer);
            if hr < 0 {
                None
            } else {
                ComObject::new(pointer)
            }
        }
    }
}

impl UiaElement {
    unsafe fn process_id(&self) -> Option<i32> {
        let mut value = 0i32;
        let hr = unsafe { (self.vtbl().current_process_id)(self.pointer, &mut value) };
        if hr < 0 { None } else { Some(value) }
    }

    unsafe fn control_type(&self) -> Option<i32> {
        let mut value = 0i32;
        let hr = unsafe { (self.vtbl().current_control_type)(self.pointer, &mut value) };
        if hr < 0 { None } else { Some(value) }
    }

    unsafe fn name(&self) -> Option<String> {
        let mut bstr: *mut c_void = std::ptr::null_mut();
        let hr = unsafe { (self.vtbl().current_name)(self.pointer, &mut bstr) };
        if hr < 0 || bstr.is_null() {
            return None;
        }
        let text = unsafe { bstr_to_string(bstr.cast::<u16>()) };
        Some(truncate_chars(text, MAX_LABEL_CHARS))
    }

    unsafe fn automation_id(&self) -> Option<String> {
        let mut bstr: *mut c_void = std::ptr::null_mut();
        let hr = unsafe { (self.vtbl().current_automation_id)(self.pointer, &mut bstr) };
        if hr < 0 || bstr.is_null() {
            return None;
        }
        let text = unsafe { bstr_to_string(bstr.cast::<u16>()) };
        Some(truncate_chars(text, MAX_LABEL_CHARS))
    }

    unsafe fn is_enabled(&self) -> Option<bool> {
        let mut value: BOOL = 0;
        let hr = unsafe { (self.vtbl().current_is_enabled)(self.pointer, &mut value) };
        if hr < 0 { None } else { Some(value != 0) }
    }

    unsafe fn is_password(&self) -> Option<bool> {
        let mut value: BOOL = 0;
        let hr = unsafe { (self.vtbl().current_is_password)(self.pointer, &mut value) };
        if hr < 0 { None } else { Some(value != 0) }
    }

    unsafe fn is_offscreen(&self) -> Option<bool> {
        let mut value: BOOL = 0;
        let hr = unsafe { (self.vtbl().current_is_offscreen)(self.pointer, &mut value) };
        if hr < 0 { None } else { Some(value != 0) }
    }

    unsafe fn bounding_rectangle(&self) -> Option<(f64, f64, f64, f64)> {
        let mut rect = RECT::default();
        let hr = unsafe { (self.vtbl().current_bounding_rectangle)(self.pointer, &mut rect) };
        if hr < 0 {
            return None;
        }
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        if width <= 0 || height <= 0 {
            None
        } else {
            Some((
                f64::from(rect.left),
                f64::from(rect.top),
                f64::from(width),
                f64::from(height),
            ))
        }
    }

    unsafe fn has_pattern(&self, pattern_id: i32) -> bool {
        let mut pointer: *mut c_void = std::ptr::null_mut();
        let hr =
            unsafe { (self.vtbl().get_current_pattern)(self.pointer, pattern_id, &mut pointer) };
        if hr < 0 || pointer.is_null() {
            return false;
        }
        unsafe {
            let table = *(pointer as *mut *const IUnknownVtbl);
            ((*table).release)(pointer);
        }
        true
    }

    unsafe fn pattern<T>(&self, pattern_id: i32, iid: &GUID) -> Option<ComObject<T>> {
        let mut pointer: *mut c_void = std::ptr::null_mut();
        let hr = unsafe {
            (self.vtbl().get_current_pattern_as)(self.pointer, pattern_id, iid, &mut pointer)
        };
        if hr < 0 {
            None
        } else {
            unsafe { ComObject::new(pointer) }
        }
    }

    unsafe fn value(&self) -> Option<String> {
        let pattern = unsafe {
            self.pattern::<IUIAutomationValuePatternVtbl>(
                UIA_VALUE_PATTERN,
                &IID_IUIAUTOMATION_VALUE_PATTERN,
            )
        }?;
        unsafe { pattern.current_value() }
    }
}

impl UiaWalker {
    unsafe fn first_child(&self, element: &UiaElement) -> Option<UiaElement> {
        let mut pointer: *mut c_void = std::ptr::null_mut();
        let hr = unsafe {
            (self.vtbl().get_first_child_element)(self.pointer, element.pointer, &mut pointer)
        };
        if hr < 0 {
            None
        } else {
            unsafe { ComObject::new(pointer) }
        }
    }

    unsafe fn next_sibling(&self, element: &UiaElement) -> Option<UiaElement> {
        let mut pointer: *mut c_void = std::ptr::null_mut();
        let hr = unsafe {
            (self.vtbl().get_next_sibling_element)(self.pointer, element.pointer, &mut pointer)
        };
        if hr < 0 {
            None
        } else {
            unsafe { ComObject::new(pointer) }
        }
    }
}

impl UiaInvokePattern {
    unsafe fn invoke(&self) -> bool {
        unsafe { (self.vtbl().invoke)(self.pointer) >= 0 }
    }
}

impl UiaValuePattern {
    unsafe fn current_value(&self) -> Option<String> {
        let mut bstr: *mut c_void = std::ptr::null_mut();
        let hr = unsafe { (self.vtbl().current_value)(self.pointer, &mut bstr) };
        if hr < 0 || bstr.is_null() {
            return None;
        }
        let text = unsafe { bstr_to_string(bstr.cast::<u16>()) };
        Some(truncate_chars(text, MAX_VALUE_CHARS))
    }

    unsafe fn is_read_only(&self) -> Option<bool> {
        let mut value: BOOL = 0;
        let hr = unsafe { (self.vtbl().current_is_read_only)(self.pointer, &mut value) };
        if hr < 0 { None } else { Some(value != 0) }
    }

    unsafe fn set_value(&self, text: &str) -> bool {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bstr = unsafe { SysAllocString(wide.as_ptr()) };
        if bstr.is_null() {
            return false;
        }
        let hr = unsafe { (self.vtbl().set_value)(self.pointer, bstr as *mut c_void) };
        unsafe { SysFreeString(bstr) };
        hr >= 0
    }
}

fn uia_role(control_type: i32) -> &'static str {
    match control_type {
        50000 => "button",
        50001 => "calendar",
        50002 => "checkbox",
        50003 => "combobox",
        50004 => "edit",
        50005 => "link",
        50006 => "graphic",
        50007 => "listitem",
        50008 => "list",
        50009 => "menu",
        50010 => "menubar",
        50011 => "menuitem",
        50012 => "progressbar",
        50013 => "radio",
        50014 => "scrollbar",
        50015 => "slider",
        50016 => "spinbutton",
        50017 => "statusbar",
        50018 => "tab",
        50019 => "tabitem",
        50020 => "text",
        50021 => "toolbar",
        50022 => "tooltip",
        50023 => "outline",
        50024 => "outlineitem",
        50025 => "custom",
        50026 => "group",
        50027 => "thumb",
        50028 => "datagrid",
        50029 => "dataitem",
        50030 => "document",
        50031 => "splitbutton",
        50032 => "window",
        50033 => "pane",
        50034 => "header",
        50035 => "headeritem",
        50036 => "table",
        50037 => "titlebar",
        50038 => "separator",
        50039 => "semanticzoom",
        50040 => "appbar",
        _ => "unknown",
    }
}

unsafe fn uia_actions(element: &UiaElement) -> Option<Vec<String>> {
    let mut actions = Vec::new();
    if unsafe { element.has_pattern(UIA_INVOKE_PATTERN) } {
        actions.push("invoke".to_string());
    }
    if unsafe { element.has_pattern(UIA_VALUE_PATTERN) } {
        actions.push("set_value".to_string());
    }
    if unsafe { element.has_pattern(UIA_TOGGLE_PATTERN) } {
        actions.push("toggle".to_string());
    }
    if unsafe { element.has_pattern(UIA_SELECTION_ITEM_PATTERN) } {
        actions.push("select".to_string());
    }
    if unsafe { element.has_pattern(UIA_EXPAND_COLLAPSE_PATTERN) } {
        actions.push("expand".to_string());
    }
    if actions.is_empty() {
        None
    } else {
        Some(actions)
    }
}

fn uia_walk(
    hwnd: HWND,
    query: &str,
    max_elements: u32,
    max_depth: u32,
    timeout_ms: u32,
    cancel: &AtomicBool,
) -> Result<(Vec<ElementInfo>, bool, Option<&'static str>), DriverError> {
    unsafe {
        let uia = Uia::create().ok_or_else(|| {
            rejected(
                "ACCESSIBILITY_UNAVAILABLE",
                "UI Automation is unavailable on this desktop",
            )
        })?;
        let root = uia.element_from_handle(hwnd).ok_or_else(|| {
            rejected(
                "ACCESSIBILITY_UNAVAILABLE",
                "the window did not expose a UI Automation element",
            )
        })?;
        let walker = uia
            .control_view_walker()
            .or_else(|| uia.raw_view_walker())
            .ok_or_else(|| {
                rejected(
                    "ACCESSIBILITY_UNAVAILABLE",
                    "the UI Automation tree walker is unavailable",
                )
            })?;
        let mut budget = WalkBudget::new(max_elements, max_depth, timeout_ms);
        let mut elements: Vec<ElementInfo> = Vec::new();
        let mut stack: Vec<(UiaElement, u32, Option<u64>)> = Vec::new();
        if let Some(first) = walker.first_child(&root) {
            stack.push((first, 1, None));
        }
        while let Some((element, depth, parent_index)) = stack.pop() {
            if budget.exhausted(cancel) {
                break;
            }
            if elements.len() as u32 >= budget.max_elements {
                budget.stop("max_elements");
                break;
            }
            budget.visited += 1;
            let role = uia_role(element.control_type().unwrap_or(0));
            let label = element.name().filter(|text| !text.is_empty());
            let automation_id = element.automation_id().filter(|text| !text.is_empty());
            let is_password = element.is_password().unwrap_or(false);
            let value = if is_password {
                None
            } else {
                element.value().filter(|text| !text.is_empty())
            };
            let enabled = element.is_enabled();
            let frame = element.bounding_rectangle();
            let actions = uia_actions(&element);
            let include = matches_query(query, role, label.as_deref(), automation_id.as_deref());
            let mut index = None;
            if include {
                let element_index = elements.len() as u64;
                index = Some(element_index);
                elements.push(ElementInfo {
                    role: role.to_string(),
                    depth,
                    automation_id,
                    label,
                    value,
                    enabled,
                    selected: None,
                    is_password: if is_password { Some(true) } else { None },
                    actions,
                    parent_index,
                    frame,
                });
            }
            if let Some(sibling) = walker.next_sibling(&element) {
                stack.push((sibling, depth, parent_index));
            }
            if depth < budget.max_depth {
                if let Some(child) = walker.first_child(&element) {
                    stack.push((child, depth + 1, index.or(parent_index)));
                }
            } else if walker.first_child(&element).is_some() {
                budget.stop("max_depth");
            }
        }
        if cancel.load(Ordering::SeqCst) {
            return Err(DriverError::cancelled());
        }
        Ok((elements, budget.truncated, budget.truncation_reason))
    }
}

fn uia_invoke_at_point(hwnd: HWND, screen_x: i32, screen_y: i32) -> bool {
    unsafe {
        let Some(uia) = Uia::create() else {
            return false;
        };
        let Some(element) = uia.element_from_point(screen_x, screen_y) else {
            return false;
        };
        let expected_pid = window_pid(hwnd);
        if element.process_id().and_then(|pid| u32::try_from(pid).ok()) != Some(expected_pid) {
            return false;
        }
        if element.is_offscreen().unwrap_or(false) {
            return false;
        }
        let Some(pattern) = element.pattern::<IUIAutomationInvokePatternVtbl>(
            UIA_INVOKE_PATTERN,
            &IID_IUIAUTOMATION_INVOKE_PATTERN,
        ) else {
            return false;
        };
        pattern.invoke()
    }
}

unsafe fn uia_element_for_value(
    uia: &Uia,
    hwnd: HWND,
    pid: u32,
    x: i32,
    y: i32,
) -> Option<UiaElement> {
    unsafe {
        if let Some(element) = uia.element_from_point(x, y) {
            let same_process = element
                .process_id()
                .and_then(|value| u32::try_from(value).ok())
                == Some(pid);
            if same_process
                && !element.is_offscreen().unwrap_or(false)
                && element.has_pattern(UIA_VALUE_PATTERN)
            {
                return Some(element);
            }
        }
        let root = uia.element_from_handle(hwnd)?;
        let walker = uia
            .control_view_walker()
            .or_else(|| uia.raw_view_walker())?;
        let mut stack: Vec<UiaElement> = Vec::new();
        if let Some(first) = walker.first_child(&root) {
            stack.push(first);
        }
        let mut best: Option<(i64, UiaElement)> = None;
        let mut visited = 0u32;
        while let Some(element) = stack.pop() {
            if visited >= UIA_MAX_SET_VALUE_ELEMENTS {
                break;
            }
            visited += 1;
            let sibling = walker.next_sibling(&element);
            let child = walker.first_child(&element);
            if let Some((left, top, width, height)) = element.bounding_rectangle() {
                let contains = f64::from(x) >= left
                    && f64::from(x) < left + width
                    && f64::from(y) >= top
                    && f64::from(y) < top + height;
                if contains && element.has_pattern(UIA_VALUE_PATTERN) {
                    let area = (width * height) as i64;
                    if best.as_ref().is_none_or(|(best_area, _)| area < *best_area) {
                        best = Some((area, element));
                    }
                }
            }
            if let Some(sibling) = sibling {
                stack.push(sibling);
            }
            if let Some(child) = child {
                stack.push(child);
            }
        }
        best.map(|(_, element)| element)
    }
}

fn uia_set_value(target: &SetValueTarget) -> Result<Value, DriverError> {
    let hwnd = target.window_id as usize as HWND;
    unsafe {
        if IsWindow(hwnd) == 0 {
            return Err(rejected(
                "WINDOW_NOT_FOUND",
                "no window with that id is open",
            ));
        }
    }
    let pid = window_pid(hwnd);
    if let Some(expected) = target.pid {
        if pid != expected {
            return Err(rejected(
                "WINDOW_NOT_FOUND",
                "the window does not belong to the requested process",
            ));
        }
    }
    let x = target.x.round() as i32;
    let y = target.y.round() as i32;
    unsafe {
        let uia = Uia::create().ok_or_else(|| {
            rejected(
                "ACCESSIBILITY_UNAVAILABLE",
                "UI Automation is unavailable on this desktop",
            )
        })?;
        let element = uia_element_for_value(&uia, hwnd, pid, x, y).ok_or_else(|| {
            rejected(
                "VALUE_PATTERN_UNAVAILABLE",
                "the referenced control does not expose a Value pattern",
            )
        })?;
        let pattern = element
            .pattern::<IUIAutomationValuePatternVtbl>(
                UIA_VALUE_PATTERN,
                &IID_IUIAUTOMATION_VALUE_PATTERN,
            )
            .ok_or_else(|| {
                rejected(
                    "VALUE_PATTERN_UNAVAILABLE",
                    "the referenced control does not expose a Value pattern",
                )
            })?;
        if pattern.is_read_only().unwrap_or(false) {
            return Err(rejected(
                "VALUE_READONLY",
                "the referenced control is read-only",
            ));
        }
        if !pattern.set_value(&target.text) {
            return Err(rejected(
                "VALUE_FAILED",
                "the control rejected the new value",
            ));
        }
    }
    Ok(json!({
        "effect": "confirmed",
        "route": "uia_value",
        "chars": target.text.chars().count(),
    }))
}

fn ensure_background_point_visible(
    hwnd: HWND,
    screen_x: i32,
    screen_y: i32,
) -> Result<(), DriverError> {
    let point_window = unsafe {
        WindowFromPoint(POINT {
            x: screen_x,
            y: screen_y,
        })
    };
    if point_window.is_null() {
        return Err(rejected(
            "BACKGROUND_UNAVAILABLE",
            "no window is visible at the requested point; no input was sent",
        ));
    }
    let target_root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let point_root = unsafe { GetAncestor(point_window, GA_ROOT) };
    let target_root = if target_root.is_null() {
        hwnd
    } else {
        target_root
    };
    let point_root = if point_root.is_null() {
        point_window
    } else {
        point_root
    };
    if point_root != target_root {
        return Err(rejected(
            "BACKGROUND_OCCLUDED",
            "another window covers the requested point; no input was sent",
        ));
    }
    Ok(())
}

fn background_point(hwnd: HWND, x: f64, y: f64) -> Result<(i32, i32), DriverError> {
    let (wx, wy, ww, wh) = window_rect(hwnd)
        .ok_or_else(|| rejected("WINDOW_NOT_FOUND", "the window has no drawable area"))?;
    let local_x = x.round() as i32;
    let local_y = y.round() as i32;
    if local_x < 0 || local_y < 0 || local_x >= ww || local_y >= wh {
        return Err(rejected(
            "INVALID_ARGUMENT",
            "background point is outside the window",
        ));
    }
    let screen_x = wx + local_x;
    let screen_y = wy + local_y;
    ensure_background_point_visible(hwnd, screen_x, screen_y)?;
    Ok((screen_x, screen_y))
}

// ---------------------------------------------------------------------------
// OS action implementations behind the six Platform primitives
// ---------------------------------------------------------------------------

impl WindowsPlatform {
    fn screenshot(
        &self,
        target: &Target,
        _max_image_dimension: Option<u32>,
        _cancel: &AtomicBool,
    ) -> Result<RawCapture, DriverError> {
        match target {
            Target::Desktop => {
                let (vx, vy, vw, vh) = virtual_screen();
                capture_rect(vx, vy, vw, vh, None)
            }
            Target::Window { window_id, pid } => {
                let hwnd = *window_id as usize as HWND;
                unsafe {
                    if IsWindow(hwnd) == 0 {
                        return Err(rejected(
                            "WINDOW_NOT_FOUND",
                            "no window with that id is open",
                        ));
                    }
                    if IsIconic(hwnd) != 0 {
                        return Err(rejected("CAPTURE_FAILED", "the window is minimized"));
                    }
                }
                if let Some(expected) = pid {
                    if window_pid(hwnd) != *expected {
                        return Err(rejected(
                            "WINDOW_NOT_FOUND",
                            "the window does not belong to the requested process",
                        ));
                    }
                }
                let (x, y, width, height) = window_rect(hwnd)
                    .ok_or_else(|| rejected("CAPTURE_FAILED", "the window has no drawable area"))?;
                capture_rect(x, y, width, height, Some(hwnd))
            }
        }
    }

    fn list_windows(
        &self,
        pid: Option<u32>,
        on_screen_only: bool,
    ) -> Result<Vec<WindowInfo>, DriverError> {
        list_windows_impl(pid, on_screen_only)
    }

    fn list_apps(&self) -> Result<Vec<AppInfo>, DriverError> {
        list_apps_impl()
    }

    fn get_window_state(
        &self,
        query: &WindowStateQuery,
        cancel: &AtomicBool,
    ) -> Result<WindowState, DriverError> {
        let hwnd = query.window_id as usize as HWND;
        unsafe {
            if IsWindow(hwnd) == 0 {
                return Err(rejected(
                    "WINDOW_NOT_FOUND",
                    "no window with that id is open",
                ));
            }
        }
        let pid = window_pid(hwnd);
        if let Some(expected) = query.pid {
            if pid != expected {
                return Err(rejected(
                    "WINDOW_NOT_FOUND",
                    "the window does not belong to the requested process",
                ));
            }
        }
        let (x, y, width, height) = window_rect(hwnd)
            .ok_or_else(|| rejected("WINDOW_NOT_FOUND", "the window has no drawable area"))?;
        let title = truncate_chars(window_text(hwnd), MAX_TITLE_CHARS);
        let app_name = process_name(pid);
        let mut screenshot = None;
        let mut degraded = false;
        let mut degraded_reason = None;
        if query.include_screenshot {
            match capture_rect(x, y, width, height, Some(hwnd)) {
                Ok(capture) => screenshot = Some(capture),
                Err(_) => {
                    degraded = true;
                    degraded_reason = Some("capture_unavailable".to_string());
                }
            }
        }
        let mut elements = Vec::new();
        let mut truncated = false;
        let mut truncation_reason = None;
        let mut elements_complete = true;
        if query.include_accessibility_tree {
            let filter = query.query.as_deref().unwrap_or("");
            let mut uia_failure: Option<&'static str> = None;
            let mut uia_result: Option<(Vec<ElementInfo>, bool, Option<&'static str>)> = None;
            match uia_walk(
                hwnd,
                filter,
                query.max_elements,
                query.max_depth,
                query.timeout_ms,
                cancel,
            ) {
                Ok((found, walk_truncated, reason)) => {
                    if !found.is_empty() || !filter.is_empty() {
                        uia_result = Some((found, walk_truncated, reason));
                    } else {
                        uia_failure = Some("uia_empty");
                    }
                }
                Err(_) => {
                    uia_failure = Some("uia_unavailable");
                }
            }
            if let Some((found, walk_truncated, reason)) = uia_result {
                elements = found;
                truncated = walk_truncated;
                truncation_reason = reason.map(str::to_string);
            } else {
                match msaa_walk(
                    hwnd,
                    filter,
                    query.max_elements,
                    query.max_depth,
                    query.timeout_ms,
                    cancel,
                ) {
                    Ok((found, walk_truncated, reason)) => {
                        if found.is_empty() && filter.is_empty() {
                            let (fallback, fallback_truncated) =
                                child_window_walk(hwnd, filter, query.max_elements);
                            elements = fallback;
                            truncated = fallback_truncated;
                            truncation_reason = if fallback_truncated {
                                Some("max_elements".to_string())
                            } else {
                                None
                            };
                            degraded = true;
                            degraded_reason = Some(uia_failure.unwrap_or("msaa_empty").to_string());
                        } else {
                            elements = found;
                            truncated = walk_truncated;
                            truncation_reason = reason.map(str::to_string);
                            if let Some(reason) = uia_failure {
                                degraded = true;
                                degraded_reason = Some(reason.to_string());
                            }
                        }
                    }
                    Err(_) => {
                        let (fallback, fallback_truncated) =
                            child_window_walk(hwnd, filter, query.max_elements);
                        elements = fallback;
                        truncated = fallback_truncated;
                        truncation_reason = if fallback_truncated {
                            Some("max_elements".to_string())
                        } else {
                            None
                        };
                        degraded = true;
                        degraded_reason =
                            Some(uia_failure.unwrap_or("msaa_unavailable").to_string());
                    }
                }
            }
            if truncated {
                elements_complete = false;
            }
        }
        Ok(WindowState {
            pid: Some(pid),
            window_id: query.window_id,
            app_name,
            window_title: title,
            bounds: (
                f64::from(x),
                f64::from(y),
                f64::from(width),
                f64::from(height),
            ),
            elements,
            truncated,
            truncation_reason,
            degraded,
            degraded_reason,
            elements_complete,
            screenshot,
        })
    }

    fn get_desktop_state(
        &self,
        _max_image_dimension: Option<u32>,
        _cancel: &AtomicBool,
    ) -> Result<DesktopState, DriverError> {
        let (width, height) = primary_screen();
        let capture = capture_rect(0, 0, width, height, None)?;
        Ok(DesktopState {
            screen_width: width as u32,
            screen_height: height as u32,
            scale_factor: scale_factor(),
            capture,
        })
    }

    fn get_screen_size(&self) -> Result<ScreenSize, DriverError> {
        let (width, height) = primary_screen();
        let (vx, vy, vw, vh) = virtual_screen();
        Ok(ScreenSize {
            width: f64::from(width),
            height: f64::from(height),
            scale_factor: scale_factor(),
            virtual_x: vx,
            virtual_y: vy,
            virtual_width: vw,
            virtual_height: vh,
        })
    }

    fn get_cursor_position(&self) -> Result<CursorPosition, DriverError> {
        let (x, y) = cursor_position()
            .ok_or_else(|| rejected("CURSOR_UNAVAILABLE", "could not read the cursor position"))?;
        Ok(CursorPosition {
            x: f64::from(x),
            y: f64::from(y),
        })
    }

    fn move_cursor(&self, request: &MoveCursorRequest) -> Result<Value, DriverError> {
        let _ = resolve_window_target(&request.target)?;
        let (x, y) = desktop_point_for(&request.target, request.x, request.y)?;
        ensure_point_on_desktop(x, y)?;
        move_pointer(x, y)?;
        let actual = cursor_position();
        let confirmed = actual.is_some_and(|(ax, ay)| (ax - x).abs() <= 2 && (ay - y).abs() <= 2);
        Ok(json!({
            "effect": if confirmed { "confirmed" } else { "unverifiable" },
            "route": "sendinput",
            "cursor": actual.map(|(ax, ay)| json!({"x": ax, "y": ay})),
        }))
    }

    fn set_window_frame(&self, request: &SetWindowFrameRequest) -> Result<Value, DriverError> {
        let target = Target::Window {
            window_id: request.window_id,
            pid: request.pid,
        };
        let hwnd = resolve_window_target(&target)?
            .ok_or_else(|| rejected("WINDOW_NOT_FOUND", "no window with that id is open"))?;
        let x = request.x.round() as i32;
        let y = request.y.round() as i32;
        let width = request.width.round() as i32;
        let height = request.height.round() as i32;
        let ok = unsafe {
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                x,
                y,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
        if ok == 0 {
            return Err(rejected(
                "SET_FRAME_FAILED",
                "the window frame could not be changed",
            ));
        }
        let (ax, ay, aw, ah) = window_rect(hwnd).ok_or_else(|| {
            applied_error(
                "SET_FRAME_FAILED",
                "the window frame could not be read back",
            )
        })?;
        let confirmed = (ax - x).abs() <= 1
            && (ay - y).abs() <= 1
            && (aw - width).abs() <= 1
            && (ah - height).abs() <= 1;
        Ok(json!({
            "effect": if confirmed { "confirmed" } else { "partial" },
            "route": "set_window_pos",
            "bounds": {"x": ax, "y": ay, "width": aw, "height": ah},
        }))
    }

    fn invoke_menu(&self, request: &InvokeMenuRequest) -> Result<Value, DriverError> {
        let target = Target::Window {
            window_id: request.window_id,
            pid: request.pid,
        };
        let hwnd = resolve_window_target(&target)?
            .ok_or_else(|| rejected("WINDOW_NOT_FOUND", "no window with that id is open"))?;
        let mut menu = unsafe { GetMenu(hwnd) };
        if menu.is_null() {
            return Err(rejected("MENU_NOT_FOUND", "the window has no native menu"));
        }
        let last_index = request.path.len() - 1;
        for (index, label) in request.path.iter().enumerate() {
            let count = unsafe { GetMenuItemCount(menu) };
            if count <= 0 {
                return Err(rejected("MENU_NOT_FOUND", "the menu has no items"));
            }
            let mut matches = Vec::new();
            for position in 0..count {
                let mut buffer = vec![0u16; MAX_MENU_TEXT + 1];
                let copied = unsafe {
                    GetMenuStringW(
                        menu,
                        position as u32,
                        buffer.as_mut_ptr(),
                        buffer.len() as i32,
                        MF_BYPOSITION,
                    )
                };
                if copied <= 0 {
                    continue;
                }
                let raw = from_wide(&buffer[..copied as usize]);
                let normalized = raw.replace('&', "");
                if normalized.trim() == label || raw.trim() == label {
                    matches.push(position);
                }
            }
            if matches.is_empty() {
                return Err(rejected("MENU_NOT_FOUND", "the menu path does not exist"));
            }
            if matches.len() > 1 {
                return Err(rejected("MENU_AMBIGUOUS", "the menu path is ambiguous"));
            }
            let position = matches[0];
            let state = unsafe { GetMenuState(menu, position as u32, MF_BYPOSITION) };
            if state == u32::MAX {
                return Err(rejected(
                    "MENU_NOT_FOUND",
                    "the menu item state is unavailable",
                ));
            }
            if state & (MF_GRAYED | MF_DISABLED) != 0 {
                return Err(rejected("MENU_DISABLED", "the menu item is disabled"));
            }
            if index < last_index {
                let submenu = unsafe { GetSubMenu(menu, position) };
                if submenu.is_null() {
                    return Err(rejected("MENU_NOT_FOUND", "the menu path has no submenu"));
                }
                menu = submenu;
            } else {
                let command_id = unsafe { GetMenuItemID(menu, position) };
                if command_id == u32::MAX || command_id == 0 {
                    return Err(rejected("MENU_NOT_FOUND", "the menu item is not invokable"));
                }
                let posted = unsafe { PostMessageW(hwnd, WM_COMMAND, command_id as usize, 0) };
                if posted == 0 {
                    return Err(rejected(
                        "MENU_INVOKE_FAILED",
                        "the menu command could not be posted",
                    ));
                }
                return Ok(json!({
                    "effect": "confirmed",
                    "route": "menu",
                    "command_id": command_id,
                }));
            }
        }
        Err(rejected("MENU_NOT_FOUND", "the menu path does not exist"))
    }

    fn click(&self, request: &ClickRequest) -> Result<Value, DriverError> {
        let (x, y) = match &request.position {
            ClickPosition::Point { x, y } => (*x, *y),
            ClickPosition::ElementToken(_) => {
                return Err(rejected(
                    "STALE_ELEMENT_TOKEN",
                    "element tokens are resolved before the platform call",
                ));
            }
        };
        let hwnd = resolve_window_target(&request.target)?;
        if request.delivery_mode == DeliveryMode::Background {
            let Some(hwnd) = hwnd else {
                return Err(rejected(
                    "BACKGROUND_UNAVAILABLE",
                    "desktop clicks require foreground delivery",
                ));
            };
            let (local_x, local_y) = if request.from_element {
                let (wx, wy, _, _) = window_rect(hwnd).ok_or_else(|| {
                    rejected("WINDOW_NOT_FOUND", "the window has no drawable area")
                })?;
                (x - f64::from(wx), y - f64::from(wy))
            } else {
                (x, y)
            };
            let (screen_x, screen_y) = background_point(hwnd, local_x, local_y)?;
            if request.button == Button::Left
                && request.count == 1
                && uia_invoke_at_point(hwnd, screen_x, screen_y)
            {
                return Ok(json!({
                    "effect": "confirmed",
                    "route": "uia_invoke",
                    "button": request.button.name(),
                    "count": request.count,
                }));
            }
            if request.from_element {
                return Err(rejected(
                    "BACKGROUND_UNAVAILABLE",
                    "the referenced control does not expose an Invoke pattern; retry with delivery_mode foreground",
                ));
            }
            let mut origin = POINT { x: 0, y: 0 };
            unsafe {
                if ClientToScreen(hwnd, &mut origin) == 0 {
                    return Err(rejected(
                        "CLICK_FAILED",
                        "could not map the window client origin",
                    ));
                }
            }
            let client_x = screen_x - origin.x;
            let client_y = screen_y - origin.y;
            let (down, up, keys) = match request.button {
                Button::Left => (WM_LBUTTONDOWN, WM_LBUTTONUP, MK_LBUTTON),
                Button::Right => (WM_RBUTTONDOWN, WM_RBUTTONUP, MK_RBUTTON),
                Button::Middle => (WM_MBUTTONDOWN, WM_MBUTTONUP, MK_MBUTTON),
            };
            let lparam = (((client_y & 0xFFFF) as u32) << 16) | ((client_x & 0xFFFF) as u32);
            for _ in 0..request.count {
                let down_ok = unsafe { PostMessageW(hwnd, down, keys, lparam as isize) };
                let up_ok = unsafe { PostMessageW(hwnd, up, 0, lparam as isize) };
                if down_ok == 0 || up_ok == 0 {
                    return Err(applied_error(
                        "CLICK_FAILED",
                        "the background click could not be posted",
                    ));
                }
            }
            return Ok(json!({
                "effect": "confirmed",
                "route": "post_message",
                "button": request.button.name(),
                "count": request.count,
            }));
        }
        let (desktop_x, desktop_y) = if request.from_element {
            (x.round() as i32, y.round() as i32)
        } else {
            desktop_point_for(&request.target, x, y)?
        };
        ensure_point_on_desktop(desktop_x, desktop_y)?;
        let window_click = matches!(request.target, Target::Window { .. });
        if window_click && win_plan::cursor_clip_excludes_point(cursor_clip(), desktop_x, desktop_y)
        {
            return Err(rejected(
                "CURSOR_PLACEMENT_FAILED",
                "the cursor clip excludes the requested window click point; no mouse input was sent",
            ));
        }
        move_pointer(desktop_x, desktop_y)?;
        if window_click && !wait_for_cursor_placement(desktop_x, desktop_y) {
            return Err(rejected(
                "CURSOR_PLACEMENT_FAILED",
                "could not verify cursor placement at the requested window click point; no mouse buttons were sent",
            ));
        }
        let (down_flag, up_flag) = button_flags(request.button);
        let mut batch = Vec::with_capacity((request.count as usize) * 2);
        for _ in 0..request.count {
            batch.push(mouse_input(down_flag, 0, 0, 0));
            batch.push(mouse_input(up_flag, 0, 0, 0));
        }
        send_inputs(&batch).map_err(|error| {
            if error.applied {
                error
            } else {
                DriverError::applied(error.code, error.message)
            }
        })?;
        let cursor = cursor_position();
        Ok(json!({
            "effect": "confirmed",
            "route": "sendinput",
            "button": request.button.name(),
            "count": request.count,
            "cursor": cursor.map(|(cx, cy)| json!({"x": cx, "y": cy})),
            "foreground": unsafe { GetForegroundWindow() as usize as u64 },
        }))
    }

    fn drag(&self, request: &DragRequest, cancel: &AtomicBool) -> Result<Value, DriverError> {
        let hwnd = resolve_window_target(&request.target)?;
        if request.delivery_mode == DeliveryMode::Background {
            let Some(hwnd) = hwnd else {
                return Err(rejected(
                    "BACKGROUND_UNAVAILABLE",
                    "desktop drags require foreground delivery",
                ));
            };
            if let Some(start) = request.points.first() {
                background_point(hwnd, start.x, start.y)?;
            }
            return background_drag(hwnd, request);
        }
        let mut points = Vec::with_capacity(request.points.len());
        for point in &request.points {
            let (x, y) = desktop_point_for(&request.target, point.x, point.y)?;
            ensure_point_on_desktop(x, y)?;
            points.push((x, y));
        }
        let mut modifier_vks = Vec::new();
        for modifier in &request.modifiers {
            let vk = vk_for_key(modifier)
                .ok_or_else(|| rejected("INVALID_ARGUMENT", "unknown modifier"))?;
            modifier_vks.push(vk);
        }
        let modifier_down: Vec<INPUT> =
            modifier_vks.iter().map(|&vk| key_input(vk, 0, 0)).collect();
        let modifier_up: Vec<INPUT> = modifier_vks
            .iter()
            .rev()
            .map(|&vk| key_input(vk, 0, KEYEVENTF_KEYUP))
            .collect();
        let (down_flag, up_flag) = button_flags(request.button);
        if !modifier_down.is_empty() {
            send_inputs(&modifier_down)?;
        }
        let (start_x, start_y) = points[0];
        if let Err(error) = move_pointer(start_x, start_y) {
            let _ = send_inputs(&modifier_up);
            return Err(if modifier_down.is_empty() || error.applied {
                error
            } else {
                DriverError::applied(error.code, error.message)
            });
        }
        if let Err(error) = send_inputs(&[mouse_input(down_flag, 0, 0, 0)]) {
            let _ = send_inputs(&modifier_up);
            return Err(if modifier_down.is_empty() || error.applied {
                error
            } else {
                DriverError::applied(error.code, error.message)
            });
        }
        let segments = points.len().saturating_sub(1).max(1);
        let steps_per_segment = (request.steps as usize / segments).max(1);
        let total_steps = steps_per_segment * segments;
        let step_delay = if request.duration_ms > 0 {
            Duration::from_millis((request.duration_ms / total_steps as u64).max(1))
        } else {
            Duration::from_millis(12)
        };
        let threshold = unsafe {
            (
                GetSystemMetrics(SM_CXDRAG).max(1),
                GetSystemMetrics(SM_CYDRAG).max(1),
            )
        };
        let mut planned: Vec<(i32, i32)> = Vec::new();
        for segment in 0..segments {
            let (x0, y0) = points[segment];
            let (x1, y1) = points[segment + 1];
            if segment == 0 {
                planned.extend(win_plan::drag_path(
                    (x0, y0),
                    (x1, y1),
                    steps_per_segment,
                    threshold,
                ));
            } else {
                for step in 1..=steps_per_segment {
                    let t = step as f64 / steps_per_segment as f64;
                    planned.push((
                        x0 + ((x1 - x0) as f64 * t).round() as i32,
                        y0 + ((y1 - y0) as f64 * t).round() as i32,
                    ));
                }
            }
        }
        let mut cancelled = false;
        for (x, y) in planned {
            if cancel.load(Ordering::SeqCst) {
                cancelled = true;
                break;
            }
            if let Err(error) = move_pointer(x, y) {
                let _ = send_inputs(&[mouse_input(up_flag, 0, 0, 0)]);
                let _ = send_inputs(&modifier_up);
                return Err(if error.applied {
                    error
                } else {
                    DriverError::applied(error.code, error.message)
                });
            }
            std::thread::sleep(step_delay);
        }
        let release = send_inputs(&[mouse_input(up_flag, 0, 0, 0)]);
        if !modifier_up.is_empty() {
            let _ = send_inputs(&modifier_up);
        }
        if cancelled {
            return Err(DriverError::cancelled());
        }
        release.map_err(|error| {
            if error.applied {
                error
            } else {
                DriverError::applied(error.code, error.message)
            }
        })?;
        let cursor = cursor_position();
        Ok(json!({
            "effect": "confirmed",
            "route": "sendinput",
            "button": request.button.name(),
            "cursor": cursor.map(|(cx, cy)| json!({"x": cx, "y": cy})),
        }))
    }

    fn scroll(&self, request: &ScrollRequest) -> Result<Value, DriverError> {
        let hwnd = resolve_window_target(&request.target)?;
        let multiplier = if request.page { 3 } else { 1 };
        let vertical = -i64::from(request.scroll_y) * 120 * multiplier;
        let horizontal = i64::from(request.scroll_x) * 120 * multiplier;
        if request.delivery_mode == DeliveryMode::Background {
            let Some(hwnd) = hwnd else {
                return Err(rejected(
                    "BACKGROUND_UNAVAILABLE",
                    "desktop scrolls require foreground delivery",
                ));
            };
            let (screen_x, screen_y) = background_point(hwnd, request.x, request.y)?;
            let lparam = (((screen_y & 0xFFFF) as u32) << 16) | ((screen_x & 0xFFFF) as u32);
            if vertical != 0 {
                let delta =
                    (vertical.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16) as u16;
                let wparam = (delta as usize) << 16;
                let ok = unsafe { PostMessageW(hwnd, WM_MOUSEWHEEL, wparam, lparam as isize) };
                if ok == 0 {
                    return Err(applied_error(
                        "SCROLL_FAILED",
                        "the background wheel event could not be posted",
                    ));
                }
            }
            if horizontal != 0 {
                let delta =
                    (horizontal.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16) as u16;
                let wparam = (delta as usize) << 16;
                let ok = unsafe { PostMessageW(hwnd, WM_MOUSEHWHEEL, wparam, lparam as isize) };
                if ok == 0 {
                    return Err(applied_error(
                        "SCROLL_FAILED",
                        "the background wheel event could not be posted",
                    ));
                }
            }
            return Ok(json!({
                "effect": "confirmed",
                "route": "post_message",
            }));
        }
        let (desktop_x, desktop_y) = desktop_point_for(&request.target, request.x, request.y)?;
        ensure_point_on_desktop(desktop_x, desktop_y)?;
        move_pointer(desktop_x, desktop_y)?;
        let mut batch = Vec::new();
        if vertical != 0 {
            let delta = (vertical.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16) as u16;
            batch.push(mouse_input(MOUSEEVENTF_WHEEL, 0, 0, u32::from(delta)));
        }
        if horizontal != 0 {
            let delta = (horizontal.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16) as u16;
            batch.push(mouse_input(MOUSEEVENTF_HWHEEL, 0, 0, u32::from(delta)));
        }
        send_inputs(&batch).map_err(|error| {
            if error.applied {
                error
            } else {
                DriverError::applied(error.code, error.message)
            }
        })?;
        Ok(json!({
            "effect": "confirmed",
            "route": "sendinput",
        }))
    }

    fn type_text(
        &self,
        request: &TypeTextRequest,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
        if let Target::Window { window_id, pid } = &request.target {
            let target = Target::Window {
                window_id: *window_id,
                pid: *pid,
            };
            let hwnd = resolve_window_target(&target)?
                .ok_or_else(|| rejected("WINDOW_NOT_FOUND", "no window with that id is open"))?;
            if !focus_window_impl(hwnd) {
                return Err(rejected(
                    "FOCUS_FAILED",
                    "the target window could not be focused",
                ));
            }
        }
        type_text_impl(&request.text, cancel)?;
        Ok(json!({
            "effect": "confirmed",
            "route": "sendinput",
            "chars": request.text.chars().count(),
        }))
    }

    fn press_key(&self, request: &PressKeyRequest) -> Result<Value, DriverError> {
        if let Target::Window { window_id, pid } = &request.target {
            let target = Target::Window {
                window_id: *window_id,
                pid: *pid,
            };
            let hwnd = resolve_window_target(&target)?
                .ok_or_else(|| rejected("WINDOW_NOT_FOUND", "no window with that id is open"))?;
            if !focus_window_impl(hwnd) {
                return Err(rejected(
                    "FOCUS_FAILED",
                    "the target window could not be focused",
                ));
            }
        }
        let key_vk = vk_for_key(&request.key)
            .ok_or_else(|| rejected("INVALID_ARGUMENT", "unknown key name"))?;
        let mut vks = Vec::new();
        for modifier in &request.modifiers {
            vks.push(
                vk_for_key(modifier)
                    .ok_or_else(|| rejected("INVALID_ARGUMENT", "unknown modifier"))?,
            );
        }
        vks.push(key_vk);
        press_keys(&vks)?;
        Ok(json!({
            "effect": "confirmed",
            "route": "sendinput",
            "key": request.key,
        }))
    }

    fn hotkey(&self, request: &HotkeyRequest) -> Result<Value, DriverError> {
        if let Target::Window { window_id, pid } = &request.target {
            let target = Target::Window {
                window_id: *window_id,
                pid: *pid,
            };
            let hwnd = resolve_window_target(&target)?
                .ok_or_else(|| rejected("WINDOW_NOT_FOUND", "no window with that id is open"))?;
            if !focus_window_impl(hwnd) {
                return Err(rejected(
                    "FOCUS_FAILED",
                    "the target window could not be focused",
                ));
            }
        }
        let mut vks = Vec::with_capacity(request.keys.len());
        for key in &request.keys {
            vks.push(
                vk_for_key(key).ok_or_else(|| rejected("INVALID_ARGUMENT", "unknown key name"))?,
            );
        }
        press_keys(&vks)?;
        Ok(json!({
            "effect": "confirmed",
            "route": "sendinput",
            "keys": request.keys,
        }))
    }

    fn focus_window(&self, window_id: u64) -> Result<Value, DriverError> {
        let target = Target::Window {
            window_id,
            pid: None,
        };
        let hwnd = resolve_window_target(&target)?
            .ok_or_else(|| rejected("WINDOW_NOT_FOUND", "no window with that id is open"))?;
        if !focus_window_impl(hwnd) {
            return Err(rejected("FOCUS_FAILED", "the window could not be focused"));
        }
        Ok(json!({
            "effect": "confirmed",
            "route": "focus",
            "focused": true,
            "foreground": unsafe { GetForegroundWindow() as usize as u64 },
        }))
    }

    fn clipboard_read(&self, limit_chars: usize) -> Result<String, DriverError> {
        clipboard_read_impl(limit_chars)
    }

    fn clipboard_write(&self, text: &str) -> Result<(), DriverError> {
        clipboard_write_impl(text)
    }
}

impl Platform for WindowsPlatform {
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
            InputBatch::PressKey(request) => self.press_key(request),
            InputBatch::Hotkey(request) => self.hotkey(request),
            InputBatch::InvokeMenu(request) => self.invoke_menu(request),
            InputBatch::SetValue(target) => uia_set_value(target),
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

fn background_drag(hwnd: HWND, request: &DragRequest) -> Result<Value, DriverError> {
    let (wx, wy, _, _) = window_rect(hwnd)
        .ok_or_else(|| rejected("WINDOW_NOT_FOUND", "the window has no drawable area"))?;
    let mut origin = POINT { x: 0, y: 0 };
    unsafe {
        if ClientToScreen(hwnd, &mut origin) == 0 {
            return Err(rejected(
                "DRAG_FAILED",
                "could not map the window client origin",
            ));
        }
    }
    let to_client = |x: f64, y: f64| -> (i32, i32) {
        (
            x.round() as i32 - (origin.x - wx),
            y.round() as i32 - (origin.y - wy),
        )
    };
    let (down, up, keys) = match request.button {
        Button::Left => (WM_LBUTTONDOWN, WM_LBUTTONUP, MK_LBUTTON),
        Button::Right => (WM_RBUTTONDOWN, WM_RBUTTONUP, MK_RBUTTON),
        Button::Middle => (WM_MBUTTONDOWN, WM_MBUTTONUP, MK_MBUTTON),
    };
    let lparam = |x: i32, y: i32| -> isize {
        ((((y & 0xFFFF) as u32) << 16) | ((x & 0xFFFF) as u32)) as isize
    };
    let (sx, sy) = to_client(request.points[0].x, request.points[0].y);
    unsafe {
        if PostMessageW(hwnd, down, keys, lparam(sx, sy)) == 0 {
            return Err(rejected(
                "DRAG_FAILED",
                "the background drag could not start",
            ));
        }
    }
    let segments = request.points.len().saturating_sub(1).max(1);
    let steps_per_segment = (request.steps as usize / segments).max(1);
    for segment in 0..segments {
        let start = request.points[segment];
        let end = request.points[segment + 1];
        for step in 1..=steps_per_segment {
            let t = step as f64 / steps_per_segment as f64;
            let x = start.x + (end.x - start.x) * t;
            let y = start.y + (end.y - start.y) * t;
            let (cx, cy) = to_client(x, y);
            unsafe {
                let _ = PostMessageW(hwnd, WM_MOUSEMOVE, keys, lparam(cx, cy));
            }
        }
    }
    let (ex, ey) = to_client(
        request.points.last().map(|point| point.x).unwrap_or(0.0),
        request.points.last().map(|point| point.y).unwrap_or(0.0),
    );
    unsafe {
        if PostMessageW(hwnd, up, 0, lparam(ex, ey)) == 0 {
            return Err(applied_error(
                "DRAG_FAILED",
                "the background drag could not finish",
            ));
        }
    }
    Ok(json!({
        "effect": "confirmed",
        "route": "post_message",
        "button": request.button.name(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_mapping_covers_common_names() {
        assert_eq!(vk_for_key("enter"), Some(VK_RETURN));
        assert_eq!(vk_for_key("ctrl"), Some(VK_CONTROL));
        assert_eq!(vk_for_key("A"), Some(0x41));
        assert_eq!(vk_for_key("7"), Some(0x37));
        assert!(vk_for_key("nope").is_none());
    }

    #[test]
    fn role_and_class_mapping_are_stable() {
        assert_eq!(role_name(43), "button");
        assert_eq!(role_name(42), "edit");
        assert_eq!(class_role("Button"), "button");
        assert_eq!(class_role("Edit"), "edit");
        assert_eq!(class_role("Static"), "text");
    }
}
