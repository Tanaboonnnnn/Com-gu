//! X11 backend using the pure-Rust `x11rb` protocol client.
//!
//! All requests are safe Rust; the module never uses `unsafe`. XTEST is
//! checked before synthetic input, background delivery uses `XSendEvent` for
//! window targets only, and capture converts the server's visual masks to
//! RGBA for the shared PNG pipeline.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use x11rb::connection::Connection;
use x11rb::cookie::VoidCookie;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ButtonPressEvent, ButtonReleaseEvent, ChangeWindowAttributesAux,
    ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux, EventMask,
    GetPropertyReply, ImageFormat, ImageOrder, InputFocus, KeyButMask, Keycode, Keysym, MapState,
    Motion, MotionNotifyEvent, PropMode, Property, SelectionNotifyEvent, SelectionRequestEvent,
    StackMode, Window, WindowClass,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use super::{
    MAX_APPS, MAX_CAPTURE_PIXELS, MAX_LABEL_CHARS, MAX_TITLE_CHARS, MAX_WINDOWS, applied_error,
    atspi, key_name_to_keysym, modifier_keysym, rejected, truncate_chars,
};
use crate::DriverError;
use crate::payload::{
    Button, ClickPosition, ClickRequest, DeliveryMode, DragRequest, HotkeyRequest,
    InvokeMenuRequest, MoveCursorRequest, PressKeyRequest, ScrollRequest, SetWindowFrameRequest,
    Target, TypeTextRequest,
};
use crate::platform::{
    AppInfo, CursorPosition, DesktopState, ElementInfo, RawCapture, ScreenSize, WindowInfo,
    WindowState, WindowStateQuery,
};
use crate::x11_text_plan;

const CLIPBOARD_TIMEOUT: Duration = Duration::from_millis(1_200);
const CLIPBOARD_RESPONSE_TIMEOUT: Duration = Duration::from_secs(5);
const FOCUS_CONFIRM_MS: u64 = 250;
const FRAME_CONFIRM_MS: u64 = 320;
const POST_FOCUS_SETTLE_MS: u64 = 50;
const MAX_SCROLL_CLICKS: i64 = 100;
const MAX_CHILDREN_WALK: usize = 512;
const INCR_THRESHOLD: usize = 65_536;
const INCR_CHUNK: usize = 32_768;
const TYPE_CHAR_DELAY_MS: u64 = 8;
const MAX_PENDING_INCR: usize = 32;

#[derive(Debug)]
struct XErr;

type XResult<T> = Result<T, XErr>;

fn xerr<T>(result: Result<T, impl std::fmt::Debug>) -> XResult<T> {
    result.map_err(|_| XErr)
}

fn connect_error() -> DriverError {
    rejected(
        "DISPLAY_UNAVAILABLE",
        "could not connect to the X11 display",
    )
}

fn capture_error() -> DriverError {
    rejected("CAPTURE_FAILED", "the window pixels could not be captured")
}

fn input_error() -> DriverError {
    rejected("INPUT_FAILED", "synthetic input could not be delivered")
}

fn xtest_error() -> DriverError {
    rejected(
        "XTEST_UNAVAILABLE",
        "the X server does not support the XTEST extension",
    )
}

struct X11 {
    conn: RustConnection,
    screen_num: usize,
    root: Window,
    root_width: u16,
    root_height: u16,
    byte_order: ImageOrder,
}

impl X11 {
    fn connect() -> Result<Self, DriverError> {
        let (conn, screen_num) = RustConnection::connect(None).map_err(|_| connect_error())?;
        let setup = conn.setup();
        let screen = setup.roots.get(screen_num).ok_or_else(connect_error)?;
        let root = screen.root;
        let root_width = screen.width_in_pixels;
        let root_height = screen.height_in_pixels;
        let byte_order = setup.image_byte_order;
        Ok(Self {
            conn,
            screen_num,
            root,
            root_width,
            root_height,
            byte_order,
        })
    }

    fn intern(&self, name: &[u8]) -> XResult<Atom> {
        let cookie = xerr(self.conn.intern_atom(false, name))?;
        Ok(xerr(cookie.reply())?.atom)
    }

    fn intern_existing(&self, name: &[u8]) -> XResult<Option<Atom>> {
        let cookie = xerr(self.conn.intern_atom(true, name))?;
        let atom = xerr(cookie.reply())?.atom;
        Ok((atom != 0).then_some(atom))
    }

    fn sync(&self) -> XResult<()> {
        xerr(self.conn.sync())
    }

    fn flush(&self) -> XResult<()> {
        xerr(self.conn.flush())
    }
}

struct Atoms {
    client_list_stacking: Option<Atom>,
    client_list: Option<Atom>,
    wm_pid: Atom,
    wm_name: Atom,
    wm_state: Option<Atom>,
    wm_state_hidden: Option<Atom>,
    active_window: Option<Atom>,
    moveresize_window: Option<Atom>,
}

fn load_atoms(x11: &X11) -> XResult<Atoms> {
    Ok(Atoms {
        client_list_stacking: x11.intern_existing(b"_NET_CLIENT_LIST_STACKING")?,
        client_list: x11.intern_existing(b"_NET_CLIENT_LIST")?,
        wm_pid: x11.intern(b"_NET_WM_PID")?,
        wm_name: x11.intern(b"_NET_WM_NAME")?,
        wm_state: x11.intern_existing(b"_NET_WM_STATE")?,
        wm_state_hidden: x11.intern_existing(b"_NET_WM_STATE_HIDDEN")?,
        active_window: x11.intern_existing(b"_NET_ACTIVE_WINDOW")?,
        moveresize_window: x11.intern_existing(b"_NET_MOVERESIZE_WINDOW")?,
    })
}

struct PixelFormat {
    bits_per_pixel: u8,
    scanline_pad: u8,
    red_mask: u32,
    green_mask: u32,
    blue_mask: u32,
}

fn mask_channel(pixel: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let max = mask >> shift;
    if max == 0 {
        return 0;
    }
    let raw = (pixel & mask) >> shift;
    ((u64::from(raw) * 255 + u64::from(max) / 2) / u64::from(max)).min(255) as u8
}

fn read_pixel(bytes: &[u8], byte_order: ImageOrder) -> u32 {
    match byte_order {
        ImageOrder::MSB_FIRST => bytes
            .iter()
            .fold(0u32, |acc, &byte| (acc << 8) | u32::from(byte)),
        _ => bytes
            .iter()
            .rev()
            .fold(0u32, |acc, &byte| (acc << 8) | u32::from(byte)),
    }
}

/// Convert a ZPixmap image from the server's visual masks to RGBA.
fn convert_pixels(
    data: &[u8],
    width: u32,
    height: u32,
    format: &PixelFormat,
    byte_order: ImageOrder,
) -> Option<Vec<u8>> {
    let bpp = usize::from(format.bits_per_pixel) / 8;
    if !matches!(bpp, 1..=4) || width == 0 || height == 0 {
        return None;
    }
    let scanline_bits = usize::from(format.scanline_pad);
    if scanline_bits == 0 || scanline_bits % 8 != 0 {
        return None;
    }
    let row_bits = (width as usize).checked_mul(usize::from(format.bits_per_pixel))?;
    let stride = row_bits.div_ceil(scanline_bits) * (scanline_bits / 8);
    let needed = stride.checked_mul(height as usize)?;
    if data.len() < needed {
        return None;
    }
    let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
    let mut pixel_bytes = [0u8; 4];
    for row in 0..height as usize {
        let row_start = row * stride;
        for column in 0..width as usize {
            let offset = row_start + column * bpp;
            pixel_bytes[..bpp].copy_from_slice(&data[offset..offset + bpp]);
            let pixel = read_pixel(&pixel_bytes[..bpp], byte_order);
            rgba.push(mask_channel(pixel, format.red_mask));
            rgba.push(mask_channel(pixel, format.green_mask));
            rgba.push(mask_channel(pixel, format.blue_mask));
            rgba.push(255);
        }
    }
    Some(rgba)
}

fn visual_for(x11: &X11, visual_id: u32) -> Option<(u32, u32, u32)> {
    let setup = x11.conn.setup();
    let screen = setup.roots.get(x11.screen_num)?;
    for depth in &screen.allowed_depths {
        for visual in &depth.visuals {
            if visual.visual_id == visual_id {
                return Some((visual.red_mask, visual.green_mask, visual.blue_mask));
            }
        }
    }
    None
}

fn format_for(x11: &X11, depth: u8) -> Option<(u8, u8)> {
    let setup = x11.conn.setup();
    setup
        .pixmap_formats
        .iter()
        .find(|format| format.depth == depth)
        .map(|format| (format.bits_per_pixel, format.scanline_pad))
}

fn capture_drawable(
    x11: &X11,
    drawable: Window,
    origin_x: i32,
    origin_y: i32,
) -> Result<RawCapture, DriverError> {
    let geometry = x11
        .conn
        .get_geometry(drawable)
        .map_err(|_| capture_error())?
        .reply()
        .map_err(|_| capture_error())?;
    let width = u32::from(geometry.width);
    let height = u32::from(geometry.height);
    if width == 0 || height == 0 {
        return Err(rejected("CAPTURE_FAILED", "target has no drawable area"));
    }
    if width > u32::from(u16::MAX) || height > u32::from(u16::MAX) {
        return Err(rejected(
            "CAPTURE_TOO_LARGE",
            "capture area exceeds the pixel bound",
        ));
    }
    if i64::from(width) * i64::from(height) > MAX_CAPTURE_PIXELS {
        return Err(rejected(
            "CAPTURE_TOO_LARGE",
            "capture area exceeds the pixel bound",
        ));
    }
    let image = x11
        .conn
        .get_image(
            ImageFormat::Z_PIXMAP,
            drawable,
            0,
            0,
            geometry.width,
            geometry.height,
            u32::MAX,
        )
        .map_err(|_| capture_error())?
        .reply()
        .map_err(|_| capture_error())?;
    let (red_mask, green_mask, blue_mask) =
        visual_for(x11, image.visual).ok_or_else(capture_error)?;
    let (bits_per_pixel, scanline_pad) = format_for(x11, image.depth).ok_or_else(capture_error)?;
    let format = PixelFormat {
        bits_per_pixel,
        scanline_pad,
        red_mask,
        green_mask,
        blue_mask,
    };
    let rgba = convert_pixels(&image.data, width, height, &format, x11.byte_order)
        .ok_or_else(capture_error)?;
    Ok(RawCapture {
        rgba,
        width,
        height,
        origin_x,
        origin_y,
    })
}

fn window_pid_prop(x11: &X11, atoms: &Atoms, window: Window) -> Option<u32> {
    let cookie = x11
        .conn
        .get_property(false, window, atoms.wm_pid, AtomEnum::CARDINAL, 0, 1)
        .ok()?;
    let reply = cookie.reply().ok()?;
    reply.value32().and_then(|mut values| values.next())
}

fn decode_text_property(reply: &GetPropertyReply) -> String {
    if reply.format != 8 {
        return String::new();
    }
    if reply.type_ == u32::from(AtomEnum::STRING) {
        latin1_decode(&reply.value)
    } else {
        String::from_utf8_lossy(&reply.value).into_owned()
    }
}

fn window_title(x11: &X11, atoms: &Atoms, window: Window) -> String {
    if let Ok(cookie) = x11
        .conn
        .get_property(false, window, atoms.wm_name, AtomEnum::ANY, 0, 1024)
    {
        if let Ok(reply) = cookie.reply() {
            if reply.type_ != 0 && !reply.value.is_empty() {
                let text = String::from_utf8_lossy(&reply.value)
                    .trim_end_matches('\0')
                    .to_string();
                if !text.is_empty() {
                    return truncate_chars(text, MAX_TITLE_CHARS);
                }
            }
        }
    }
    if let Ok(cookie) =
        x11.conn
            .get_property(false, window, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 1024)
    {
        if let Ok(reply) = cookie.reply() {
            if reply.type_ != 0 && !reply.value.is_empty() {
                let text = decode_text_property(&reply);
                let text = text.trim_end_matches('\0').to_string();
                if !text.is_empty() {
                    return truncate_chars(text, MAX_TITLE_CHARS);
                }
            }
        }
    }
    String::new()
}

fn window_class(x11: &X11, window: Window) -> (String, String) {
    let Ok(cookie) =
        x11.conn
            .get_property(false, window, AtomEnum::WM_CLASS, AtomEnum::ANY, 0, 256)
    else {
        return (String::new(), String::new());
    };
    let Ok(reply) = cookie.reply() else {
        return (String::new(), String::new());
    };
    if reply.format != 8 {
        return (String::new(), String::new());
    }
    let mut parts = reply
        .value
        .split(|&byte| byte == 0)
        .filter(|part| !part.is_empty());
    let instance = parts
        .next()
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .unwrap_or_default();
    let class = parts
        .next()
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .unwrap_or_default();
    (instance, class)
}

fn process_name(pid: u32) -> Option<String> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| truncate_chars(trimmed.to_string(), 256))
}

fn process_exe(pid: u32) -> Option<String> {
    let path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    Some(path.to_string_lossy().into_owned())
}

fn root_property_windows(
    x11: &X11,
    _atoms: &Atoms,
    atom: Option<Atom>,
) -> XResult<Option<Vec<Window>>> {
    let Some(atom) = atom else {
        return Ok(None);
    };
    let cookie = xerr(x11.conn.get_property(
        false,
        x11.root,
        atom,
        AtomEnum::WINDOW,
        0,
        MAX_WINDOWS as u32,
    ))?;
    let reply = xerr(cookie.reply())?;
    if reply.type_ == 0 {
        return Ok(None);
    }
    let windows = reply
        .value32()
        .map(|values| values.take(MAX_WINDOWS).collect())
        .unwrap_or_default();
    Ok(Some(windows))
}

fn root_window_list(x11: &X11, atoms: &Atoms) -> XResult<(Vec<Window>, bool)> {
    if let Some(windows) = root_property_windows(x11, atoms, atoms.client_list_stacking)? {
        return Ok((windows, true));
    }
    if let Some(windows) = root_property_windows(x11, atoms, atoms.client_list)? {
        return Ok((windows, false));
    }
    let tree = xerr(xerr(x11.conn.query_tree(x11.root))?.reply())?;
    let mut windows = Vec::new();
    for child in tree.children.into_iter().take(MAX_WINDOWS) {
        let Ok(cookie) = x11.conn.get_window_attributes(child) else {
            continue;
        };
        let Ok(attributes) = cookie.reply() else {
            continue;
        };
        if attributes.map_state == MapState::VIEWABLE && !attributes.override_redirect {
            windows.push(child);
        }
    }
    Ok((windows, false))
}

fn window_state_atoms(x11: &X11, atoms: &Atoms, window: Window) -> XResult<Vec<Atom>> {
    let Some(state_atom) = atoms.wm_state else {
        return Ok(Vec::new());
    };
    let cookie = xerr(
        x11.conn
            .get_property(false, window, state_atom, AtomEnum::ATOM, 0, 64),
    )?;
    let reply = xerr(cookie.reply())?;
    Ok(reply
        .value32()
        .map(|values| values.take(64).collect())
        .unwrap_or_default())
}

fn active_window_property(x11: &X11, atoms: &Atoms) -> Option<Window> {
    let atom = atoms.active_window?;
    let cookie = x11
        .conn
        .get_property(false, x11.root, atom, AtomEnum::WINDOW, 0, 1)
        .ok()?;
    let reply = cookie.reply().ok()?;
    let window = reply.value32()?.next()?;
    (window != 0).then_some(window)
}

fn focused_window_chain(x11: &X11) -> Vec<Window> {
    let mut chain = Vec::new();
    let Ok(cookie) = x11.conn.get_input_focus() else {
        return chain;
    };
    let Ok(reply) = cookie.reply() else {
        return chain;
    };
    let mut current = reply.focus;
    for _ in 0..16 {
        if current <= 1 || current == x11.root {
            break;
        }
        chain.push(current);
        let Ok(cookie) = x11.conn.query_tree(current) else {
            break;
        };
        let Ok(tree) = cookie.reply() else {
            break;
        };
        if tree.parent == 0 || tree.parent == x11.root {
            break;
        }
        current = tree.parent;
    }
    chain
}

fn active_window_id(x11: &X11, atoms: &Atoms) -> Option<Window> {
    if let Some(window) = active_window_property(x11, atoms) {
        return Some(window);
    }
    let chain = focused_window_chain(x11);
    if chain.is_empty() {
        return None;
    }
    let chain_set: HashSet<Window> = chain.iter().copied().collect();
    if let Ok((windows, _)) = root_window_list(x11, atoms) {
        for window in windows {
            if chain_set.contains(&window) {
                return Some(window);
            }
        }
    }
    chain.first().copied()
}

pub(crate) fn active_window_pid() -> Option<u32> {
    let x11 = X11::connect().ok()?;
    let atoms = load_atoms(&x11).ok()?;
    let window = active_window_id(&x11, &atoms)?;
    if let Some(pid) = window_pid_prop(&x11, &atoms, window) {
        return Some(pid);
    }
    let chain = focused_window_chain(&x11);
    for candidate in chain {
        if let Some(pid) = window_pid_prop(&x11, &atoms, candidate) {
            return Some(pid);
        }
    }
    None
}

fn list_windows_impl(
    pid_filter: Option<u32>,
    on_screen_only: bool,
) -> Result<Vec<WindowInfo>, DriverError> {
    let x11 = X11::connect()?;
    let atoms = load_atoms(&x11)
        .map_err(|_| rejected("X11_FAILED", "the window list could not be read"))?;
    let (windows, _stacked) = root_window_list(&x11, &atoms)
        .map_err(|_| rejected("X11_FAILED", "the window list could not be read"))?;
    let active = active_window_id(&x11, &atoms);
    let focus_chain: HashSet<Window> = focused_window_chain(&x11).into_iter().collect();
    let mut result = Vec::new();
    for (index, window) in windows.into_iter().enumerate() {
        let Ok(cookie) = x11.conn.get_window_attributes(window) else {
            continue;
        };
        let Ok(attributes) = cookie.reply() else {
            continue;
        };
        let pid = window_pid_prop(&x11, &atoms, window);
        if let Some(expected) = pid_filter {
            if pid != Some(expected) {
                continue;
            }
        }
        let title = window_title(&x11, &atoms, window);
        let (instance, class) = window_class(&x11, window);
        let app_name = pid
            .and_then(process_name)
            .or_else(|| (!class.is_empty()).then(|| class.clone()))
            .or_else(|| (!instance.is_empty()).then(|| instance.clone()))
            .unwrap_or_default();
        let geometry = x11
            .conn
            .get_geometry(window)
            .ok()
            .and_then(|cookie| cookie.reply().ok());
        let translated = x11
            .conn
            .translate_coordinates(window, x11.root, 0, 0)
            .ok()
            .and_then(|cookie| cookie.reply().ok());
        let (x, y) = translated
            .map(|reply| (f64::from(reply.dst_x), f64::from(reply.dst_y)))
            .unwrap_or((0.0, 0.0));
        let (width, height) = geometry
            .map(|reply| (f64::from(reply.width), f64::from(reply.height)))
            .unwrap_or((0.0, 0.0));
        let states = window_state_atoms(&x11, &atoms, window).unwrap_or_default();
        let hidden = atoms
            .wm_state_hidden
            .is_some_and(|hidden_atom| states.contains(&hidden_atom));
        let is_on_screen = attributes.map_state == MapState::VIEWABLE && !hidden;
        if on_screen_only && !is_on_screen {
            continue;
        }
        let foreground = active == Some(window) || focus_chain.contains(&window);
        result.push(WindowInfo {
            window_id: u64::from(window),
            pid,
            app_name,
            title,
            class,
            x,
            y,
            width,
            height,
            is_on_screen,
            minimized: hidden,
            foreground,
            z_index: index as i64,
        });
    }
    Ok(result)
}

pub(crate) fn list_windows(
    pid: Option<u32>,
    on_screen_only: bool,
) -> Result<Vec<WindowInfo>, DriverError> {
    list_windows_impl(pid, on_screen_only)
}

pub(crate) fn list_apps(active_pid: Option<u32>) -> Result<Vec<AppInfo>, DriverError> {
    let entries = std::fs::read_dir("/proc")
        .map_err(|_| rejected("APP_LIST_FAILED", "could not enumerate processes"))?;
    let mut apps = Vec::new();
    for entry in entries.flatten().take(4096) {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Ok(pid) = name.parse::<u32>() else {
            continue;
        };
        if pid == 0 {
            continue;
        }
        let Some(process) = process_name(pid) else {
            continue;
        };
        apps.push(AppInfo {
            pid,
            name: process,
            running: true,
            active: Some(pid) == active_pid,
            launch_path: process_exe(pid),
        });
        if apps.len() >= MAX_APPS * 4 {
            break;
        }
    }
    apps.sort_by(|left, right| {
        left.name
            .to_ascii_lowercase()
            .cmp(&right.name.to_ascii_lowercase())
            .then(left.pid.cmp(&right.pid))
    });
    apps.truncate(MAX_APPS);
    Ok(apps)
}

struct ResolvedWindow {
    id: Window,
    pid: Option<u32>,
    title: String,
    app_name: String,
    map_state: MapState,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

fn resolve_window(
    x11: &X11,
    atoms: &Atoms,
    window_id: u64,
    expected_pid: Option<u32>,
) -> Result<ResolvedWindow, DriverError> {
    let id = u32::try_from(window_id)
        .map_err(|_| rejected("WINDOW_NOT_FOUND", "no window with that id is open"))?;
    if id == 0 {
        return Err(rejected(
            "WINDOW_NOT_FOUND",
            "no window with that id is open",
        ));
    }
    let attributes = x11
        .conn
        .get_window_attributes(id)
        .map_err(|_| rejected("WINDOW_NOT_FOUND", "no window with that id is open"))?
        .reply()
        .map_err(|_| rejected("WINDOW_NOT_FOUND", "no window with that id is open"))?;
    let pid = window_pid_prop(x11, atoms, id);
    if let Some(expected) = expected_pid {
        if pid != Some(expected) {
            return Err(rejected(
                "WINDOW_NOT_FOUND",
                "the window does not belong to the requested process",
            ));
        }
    }
    let geometry = x11
        .conn
        .get_geometry(id)
        .map_err(|_| rejected("WINDOW_NOT_FOUND", "the window has no drawable area"))?
        .reply()
        .map_err(|_| rejected("WINDOW_NOT_FOUND", "the window has no drawable area"))?;
    if geometry.width == 0 || geometry.height == 0 {
        return Err(rejected(
            "WINDOW_NOT_FOUND",
            "the window has no drawable area",
        ));
    }
    let translated = x11
        .conn
        .translate_coordinates(id, x11.root, 0, 0)
        .map_err(|_| rejected("WINDOW_NOT_FOUND", "the window has no drawable area"))?
        .reply()
        .map_err(|_| rejected("WINDOW_NOT_FOUND", "the window has no drawable area"))?;
    let (instance, class) = window_class(x11, id);
    let app_name = pid
        .and_then(process_name)
        .or_else(|| (!class.is_empty()).then(|| class.clone()))
        .or_else(|| (!instance.is_empty()).then(|| instance.clone()))
        .unwrap_or_default();
    Ok(ResolvedWindow {
        id,
        pid,
        title: window_title(x11, atoms, id),
        app_name,
        map_state: attributes.map_state,
        x: i32::from(translated.dst_x),
        y: i32::from(translated.dst_y),
        width: u32::from(geometry.width),
        height: u32::from(geometry.height),
    })
}

fn capture_target(
    x11: &X11,
    atoms: &Atoms,
    target: &Target,
    cancel: &AtomicBool,
) -> Result<RawCapture, DriverError> {
    if cancel.load(Ordering::SeqCst) {
        return Err(DriverError::cancelled());
    }
    match target {
        Target::Desktop => capture_drawable(x11, x11.root, 0, 0),
        Target::Window { window_id, pid } => {
            let resolved = resolve_window(x11, atoms, *window_id, *pid)?;
            if resolved.map_state != MapState::VIEWABLE {
                return Err(rejected(
                    "CAPTURE_FAILED",
                    "the window is minimized or not viewable",
                ));
            }
            capture_drawable(x11, resolved.id, resolved.x, resolved.y)
        }
    }
}

pub(crate) fn screenshot(target: &Target, cancel: &AtomicBool) -> Result<RawCapture, DriverError> {
    let x11 = X11::connect()?;
    let atoms = load_atoms(&x11).map_err(|_| capture_error())?;
    capture_target(&x11, &atoms, target, cancel)
}

fn child_window_walk(
    x11: &X11,
    atoms: &Atoms,
    root_window: Window,
    query: &str,
    max_elements: u32,
    max_depth: u32,
) -> (Vec<ElementInfo>, bool) {
    let mut elements = Vec::new();
    let mut truncated = false;
    let mut stack: Vec<(Window, u32, Option<u64>)> = Vec::new();
    if let Ok(cookie) = x11.conn.query_tree(root_window) {
        if let Ok(tree) = cookie.reply() {
            for child in tree.children.into_iter().take(MAX_CHILDREN_WALK).rev() {
                stack.push((child, 1, None));
            }
        }
    }
    let needle = query.to_ascii_lowercase();
    let mut visited = 0usize;
    while let Some((window, depth, parent_index)) = stack.pop() {
        if elements.len() as u32 >= max_elements {
            truncated = true;
            break;
        }
        if visited >= MAX_CHILDREN_WALK * 2 {
            truncated = true;
            break;
        }
        visited += 1;
        let Ok(cookie) = x11.conn.get_window_attributes(window) else {
            continue;
        };
        let Ok(attributes) = cookie.reply() else {
            continue;
        };
        if attributes.map_state != MapState::VIEWABLE {
            continue;
        }
        let geometry = x11
            .conn
            .get_geometry(window)
            .ok()
            .and_then(|cookie| cookie.reply().ok());
        let translated = x11
            .conn
            .translate_coordinates(window, x11.root, 0, 0)
            .ok()
            .and_then(|cookie| cookie.reply().ok());
        let (x, y) = translated
            .map(|reply| (i32::from(reply.dst_x), i32::from(reply.dst_y)))
            .unwrap_or((0, 0));
        let (width, height) = geometry
            .map(|reply| (f64::from(reply.width), f64::from(reply.height)))
            .unwrap_or((0.0, 0.0));
        let role = "pane";
        let title = window_title(x11, atoms, window);
        let label = (!title.is_empty()).then(|| truncate_chars(title, MAX_LABEL_CHARS));
        let include = needle.is_empty()
            || role.contains(&needle)
            || label
                .as_deref()
                .is_some_and(|text| text.to_ascii_lowercase().contains(&needle));
        let mut index = None;
        if include {
            index = Some(elements.len() as u64);
            elements.push(ElementInfo {
                role: role.to_string(),
                depth,
                automation_id: None,
                label,
                value: None,
                enabled: Some(attributes.map_state == MapState::VIEWABLE),
                selected: None,
                is_password: None,
                actions: None,
                parent_index,
                frame: Some((f64::from(x), f64::from(y), width, height)),
            });
        }
        let child_parent = index.or(parent_index);
        if depth < max_depth {
            if let Ok(cookie) = x11.conn.query_tree(window) {
                if let Ok(tree) = cookie.reply() {
                    if !tree.children.is_empty() {
                        for child in tree.children.into_iter().take(256).rev() {
                            stack.push((child, depth + 1, child_parent));
                        }
                    }
                }
            }
        }
    }
    (elements, truncated)
}

pub(crate) fn get_window_state(
    query: &WindowStateQuery,
    cancel: &AtomicBool,
) -> Result<WindowState, DriverError> {
    let x11 = X11::connect()?;
    let atoms =
        load_atoms(&x11).map_err(|_| rejected("X11_FAILED", "window state is unavailable"))?;
    let resolved = resolve_window(&x11, &atoms, query.window_id, query.pid)?;
    let mut screenshot = None;
    let mut degraded = false;
    let mut degraded_reason: Option<String> = None;
    if query.include_screenshot {
        match capture_target(
            &x11,
            &atoms,
            &Target::Window {
                window_id: query.window_id,
                pid: resolved.pid,
            },
            cancel,
        ) {
            Ok(capture) => screenshot = Some(capture),
            Err(error) if error.cancelled => return Err(error),
            Err(_) => {
                degraded = true;
                degraded_reason = Some("capture_unavailable".to_string());
            }
        }
    }
    let mut elements = Vec::new();
    let mut truncated = false;
    let mut truncation_reason: Option<String> = None;
    let mut elements_complete = true;
    if query.include_accessibility_tree {
        let filter = query.query.as_deref().unwrap_or("");
        if let Some(pid) = resolved.pid {
            match atspi::walk_window(
                pid,
                filter,
                query.max_elements,
                query.max_depth,
                query.timeout_ms,
                cancel,
            ) {
                Ok(outcome) => {
                    if outcome.elements.is_empty() && filter.is_empty() {
                        let (fallback, fallback_truncated) = child_window_walk(
                            &x11,
                            &atoms,
                            resolved.id,
                            filter,
                            query.max_elements,
                            query.max_depth,
                        );
                        elements = fallback;
                        truncated = fallback_truncated;
                        truncation_reason = truncated.then(|| "max_elements".to_string());
                        degraded = true;
                        degraded_reason = Some("atspi_empty".to_string());
                    } else {
                        elements = outcome.elements;
                        truncated = outcome.truncated;
                        truncation_reason = outcome.truncation_reason.map(str::to_string);
                    }
                }
                Err(error) if error.cancelled => return Err(error),
                Err(_) => {
                    let (fallback, fallback_truncated) = child_window_walk(
                        &x11,
                        &atoms,
                        resolved.id,
                        filter,
                        query.max_elements,
                        query.max_depth,
                    );
                    elements = fallback;
                    truncated = fallback_truncated;
                    truncation_reason = truncated.then(|| "max_elements".to_string());
                    degraded = true;
                    degraded_reason = Some("atspi_unavailable".to_string());
                }
            }
        } else {
            let (fallback, fallback_truncated) = child_window_walk(
                &x11,
                &atoms,
                resolved.id,
                filter,
                query.max_elements,
                query.max_depth,
            );
            elements = fallback;
            truncated = fallback_truncated;
            truncation_reason = truncated.then(|| "max_elements".to_string());
            degraded = true;
            degraded_reason = Some("atspi_unavailable".to_string());
        }
        if truncated {
            elements_complete = false;
        }
    }
    Ok(WindowState {
        pid: resolved.pid,
        window_id: query.window_id,
        app_name: resolved.app_name,
        window_title: resolved.title,
        bounds: (
            f64::from(resolved.x),
            f64::from(resolved.y),
            f64::from(resolved.width),
            f64::from(resolved.height),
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

pub(crate) fn get_desktop_state(cancel: &AtomicBool) -> Result<DesktopState, DriverError> {
    let x11 = X11::connect()?;
    let atoms = load_atoms(&x11).map_err(|_| capture_error())?;
    let capture = capture_target(&x11, &atoms, &Target::Desktop, cancel)?;
    Ok(DesktopState {
        screen_width: u32::from(x11.root_width),
        screen_height: u32::from(x11.root_height),
        scale_factor: 1.0,
        capture,
    })
}

pub(crate) fn get_screen_size() -> Result<ScreenSize, DriverError> {
    let x11 = X11::connect()?;
    let geometry = x11
        .conn
        .get_geometry(x11.root)
        .map_err(|_| rejected("X11_FAILED", "the screen size is unavailable"))?
        .reply()
        .map_err(|_| rejected("X11_FAILED", "the screen size is unavailable"))?;
    let width = i32::from(geometry.width);
    let height = i32::from(geometry.height);
    Ok(ScreenSize {
        width: f64::from(width),
        height: f64::from(height),
        scale_factor: 1.0,
        virtual_x: 0,
        virtual_y: 0,
        virtual_width: width,
        virtual_height: height,
    })
}

pub(crate) fn get_cursor_position() -> Result<CursorPosition, DriverError> {
    let x11 = X11::connect()?;
    let reply = x11
        .conn
        .query_pointer(x11.root)
        .map_err(|_| rejected("CURSOR_UNAVAILABLE", "could not read the cursor position"))?
        .reply()
        .map_err(|_| rejected("CURSOR_UNAVAILABLE", "could not read the cursor position"))?;
    Ok(CursorPosition {
        x: f64::from(reply.root_x),
        y: f64::from(reply.root_y),
    })
}

fn ensure_point_on_desktop(x11: &X11, x: i32, y: i32) -> Result<(), DriverError> {
    if x < 0 || y < 0 || x >= i32::from(x11.root_width) || y >= i32::from(x11.root_height) {
        return Err(rejected("INVALID_ARGUMENT", "point is outside the desktop"));
    }
    Ok(())
}

fn desktop_point_for(
    x11: &X11,
    atoms: &Atoms,
    target: &Target,
    x: f64,
    y: f64,
) -> Result<(i32, i32), DriverError> {
    match target {
        Target::Desktop => Ok((x.round() as i32, y.round() as i32)),
        Target::Window { window_id, pid } => {
            let resolved = resolve_window(x11, atoms, *window_id, *pid)?;
            Ok((resolved.x + x.round() as i32, resolved.y + y.round() as i32))
        }
    }
}

fn xtest_check(x11: &X11) -> Result<(), DriverError> {
    let cookie = x11
        .conn
        .xtest_get_version(2, 2)
        .map_err(|_| xtest_error())?;
    cookie.reply().map_err(|_| xtest_error())?;
    Ok(())
}

fn xtest_event(
    x11: &X11,
    event_type: u8,
    detail: u8,
    root_x: i16,
    root_y: i16,
) -> Result<(), DriverError> {
    x11.conn
        .xtest_fake_input(event_type, detail, 0, x11.root, root_x, root_y, 0)
        .map_err(|_| input_error())?;
    Ok(())
}

fn root_coord(value: i32) -> i16 {
    value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

fn move_pointer(x11: &X11, x: i32, y: i32) -> Result<(), DriverError> {
    xtest_event(x11, 6, 0, root_coord(x), root_coord(y))
}

fn cursor_position(x11: &X11) -> Option<(i32, i32)> {
    let reply = x11.conn.query_pointer(x11.root).ok()?.reply().ok()?;
    Some((i32::from(reply.root_x), i32::from(reply.root_y)))
}

fn button_code(button: Button) -> u8 {
    match button {
        Button::Left => 1,
        Button::Middle => 2,
        Button::Right => 3,
    }
}

fn button_mask(button: Button) -> KeyButMask {
    match button {
        Button::Left => KeyButMask::BUTTON1,
        Button::Middle => KeyButMask::BUTTON2,
        Button::Right => KeyButMask::BUTTON3,
    }
}

fn button_motion_mask(button: Button) -> EventMask {
    match button {
        Button::Left => EventMask::BUTTON1_MOTION | EventMask::BUTTON_MOTION,
        Button::Middle => EventMask::BUTTON2_MOTION | EventMask::BUTTON_MOTION,
        Button::Right => EventMask::BUTTON3_MOTION | EventMask::BUTTON_MOTION,
    }
}

fn modifier_mask(name: &str) -> Option<KeyButMask> {
    match name.to_ascii_uppercase().as_str() {
        "CTRL" | "CONTROL" => Some(KeyButMask::CONTROL),
        "ALT" => Some(KeyButMask::MOD1),
        "SHIFT" => Some(KeyButMask::SHIFT),
        "WIN" | "SUPER" | "CMD" => Some(KeyButMask::MOD4),
        _ => None,
    }
}

pub(crate) fn move_cursor(request: &MoveCursorRequest) -> Result<Value, DriverError> {
    let x11 = X11::connect()?;
    let atoms = load_atoms(&x11).map_err(|_| input_error())?;
    let (x, y) = desktop_point_for(&x11, &atoms, &request.target, request.x, request.y)?;
    ensure_point_on_desktop(&x11, x, y)?;
    xtest_check(&x11)?;
    move_pointer(&x11, x, y)?;
    x11.sync().map_err(|_| input_error())?;
    let actual = cursor_position(&x11);
    let confirmed = actual.is_some_and(|(ax, ay)| (ax - x).abs() <= 2 && (ay - y).abs() <= 2);
    Ok(json!({
        "effect": if confirmed { "confirmed" } else { "unverifiable" },
        "route": "xtest",
        "cursor": actual.map(|(ax, ay)| json!({"x": ax, "y": ay})),
    }))
}

fn focus_window_impl(x11: &X11, atoms: &Atoms, window: Window) -> Result<bool, DriverError> {
    let attributes = x11
        .conn
        .get_window_attributes(window)
        .map_err(|_| rejected("WINDOW_NOT_FOUND", "no window with that id is open"))?
        .reply()
        .map_err(|_| rejected("WINDOW_NOT_FOUND", "no window with that id is open"))?;
    let chain: HashSet<Window> = focused_window_chain(x11).into_iter().collect();
    if active_window_property(x11, atoms) == Some(window) || chain.contains(&window) {
        return Ok(true);
    }
    if attributes.map_state != MapState::VIEWABLE {
        x11.conn
            .map_window(window)
            .map_err(|_| rejected("FOCUS_FAILED", "the window could not be restored"))?;
    }
    if let Some(atom) = atoms.active_window {
        let event = ClientMessageEvent::new(32, window, atom, [2u32, 0, 0, 0, 0]);
        x11.conn
            .send_event(
                false,
                x11.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                event,
            )
            .map_err(|_| rejected("FOCUS_FAILED", "the focus request failed"))?;
    }
    x11.conn
        .configure_window(
            window,
            &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
        )
        .map_err(|_| rejected("FOCUS_FAILED", "the window could not be raised"))?;
    x11.flush()
        .map_err(|_| rejected("FOCUS_FAILED", "the focus request failed"))?;
    let deadline = Instant::now() + Duration::from_millis(FOCUS_CONFIRM_MS);
    let mut tried_input_focus = false;
    loop {
        let chain: HashSet<Window> = focused_window_chain(x11).into_iter().collect();
        if active_window_property(x11, atoms) == Some(window) || chain.contains(&window) {
            return Ok(true);
        }
        if !tried_input_focus && Instant::now() + Duration::from_millis(80) >= deadline {
            tried_input_focus = true;
            let _ = x11
                .conn
                .set_input_focus(InputFocus::POINTER_ROOT, window, 0u32);
            let _ = x11.flush();
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        thread::sleep(Duration::from_millis(15));
    }
}

pub(crate) fn focus_window(window_id: u64) -> Result<Value, DriverError> {
    let x11 = X11::connect()?;
    let atoms =
        load_atoms(&x11).map_err(|_| rejected("FOCUS_FAILED", "the focus request failed"))?;
    let resolved = resolve_window(&x11, &atoms, window_id, None)?;
    if !focus_window_impl(&x11, &atoms, resolved.id)? {
        return Err(rejected("FOCUS_FAILED", "the window could not be focused"));
    }
    let foreground = active_window_id(&x11, &atoms).map_or(u64::from(resolved.id), u64::from);
    Ok(json!({
        "effect": "confirmed",
        "route": "focus",
        "focused": true,
        "foreground": foreground,
    }))
}

fn find_child_at(
    x11: &X11,
    window: Window,
    x: i32,
    y: i32,
) -> Result<(Window, i32, i32), DriverError> {
    let mut current = window;
    let mut local_x = x;
    let mut local_y = y;
    for _ in 0..16 {
        let Ok(cookie) = x11.conn.query_tree(current) else {
            break;
        };
        let Ok(tree) = cookie.reply() else {
            break;
        };
        let mut descended = None;
        for child in tree.children.into_iter().take(256) {
            let Ok(cookie) = x11.conn.get_window_attributes(child) else {
                continue;
            };
            let Ok(attributes) = cookie.reply() else {
                continue;
            };
            if attributes.map_state != MapState::VIEWABLE {
                continue;
            }
            let Ok(cookie) = x11.conn.translate_coordinates(child, current, 0, 0) else {
                continue;
            };
            let Ok(translated) = cookie.reply() else {
                continue;
            };
            let Ok(cookie) = x11.conn.get_geometry(child) else {
                continue;
            };
            let Ok(geometry) = cookie.reply() else {
                continue;
            };
            let origin_x = i32::from(translated.dst_x);
            let origin_y = i32::from(translated.dst_y);
            let inside = local_x >= origin_x
                && local_y >= origin_y
                && local_x < origin_x + i32::from(geometry.width)
                && local_y < origin_y + i32::from(geometry.height);
            if inside {
                descended = Some((
                    child,
                    i32::from(translated.dst_x),
                    i32::from(translated.dst_y),
                ));
                break;
            }
        }
        let Some((child, dx, dy)) = descended else {
            break;
        };
        local_x -= dx;
        local_y -= dy;
        current = child;
    }
    Ok((current, local_x, local_y))
}

fn send_selection_notify(
    conn: &RustConnection,
    requestor: Window,
    selection: Atom,
    target: Atom,
    property: Atom,
    time: u32,
) {
    let event = SelectionNotifyEvent {
        response_type: x11rb::protocol::xproto::SELECTION_NOTIFY_EVENT,
        sequence: 0,
        time,
        requestor,
        selection,
        target,
        property,
    };
    let _ = conn.send_event(false, requestor, EventMask::NO_EVENT, event);
}

#[derive(Clone, Copy)]
struct SyntheticPoint {
    root_x: i32,
    root_y: i32,
    event_x: i32,
    event_y: i32,
}

fn send_button_event<'a>(
    x11: &'a X11,
    window: Window,
    button: Button,
    press: bool,
    point: SyntheticPoint,
    state: KeyButMask,
) -> XResult<VoidCookie<'a, RustConnection>> {
    let detail = u32::from(button_code(button));
    if press {
        let event = ButtonPressEvent {
            response_type: x11rb::protocol::xproto::BUTTON_PRESS_EVENT,
            detail: detail as u8,
            sequence: 0,
            time: 0,
            root: x11.root,
            event: window,
            child: 0,
            root_x: root_coord(point.root_x),
            root_y: root_coord(point.root_y),
            event_x: root_coord(point.event_x),
            event_y: root_coord(point.event_y),
            state,
            same_screen: true,
        };
        xerr(
            x11.conn
                .send_event(true, window, EventMask::BUTTON_PRESS, event),
        )
    } else {
        let event = ButtonReleaseEvent {
            response_type: x11rb::protocol::xproto::BUTTON_RELEASE_EVENT,
            detail: detail as u8,
            sequence: 0,
            time: 0,
            root: x11.root,
            event: window,
            child: 0,
            root_x: root_coord(point.root_x),
            root_y: root_coord(point.root_y),
            event_x: root_coord(point.event_x),
            event_y: root_coord(point.event_y),
            state,
            same_screen: true,
        };
        xerr(
            x11.conn
                .send_event(true, window, EventMask::BUTTON_RELEASE, event),
        )
    }
}

fn send_motion_event(
    x11: &X11,
    window: Window,
    button: Button,
    point: SyntheticPoint,
    state: KeyButMask,
) -> XResult<()> {
    let event = MotionNotifyEvent {
        response_type: x11rb::protocol::xproto::MOTION_NOTIFY_EVENT,
        detail: Motion::NORMAL,
        sequence: 0,
        time: 0,
        root: x11.root,
        event: window,
        child: 0,
        root_x: root_coord(point.root_x),
        root_y: root_coord(point.root_y),
        event_x: root_coord(point.event_x),
        event_y: root_coord(point.event_y),
        state,
        same_screen: true,
    };
    xerr(
        x11.conn
            .send_event(true, window, button_motion_mask(button), event),
    )?;
    Ok(())
}

fn click_background(
    x11: &X11,
    atoms: &Atoms,
    request: &ClickRequest,
    x: f64,
    y: f64,
) -> Result<Value, DriverError> {
    let Target::Window { window_id, pid } = &request.target else {
        return Err(rejected(
            "BACKGROUND_UNAVAILABLE",
            "desktop clicks require foreground delivery",
        ));
    };
    let resolved = resolve_window(x11, atoms, *window_id, *pid)?;
    let (x, y) = if request.from_element {
        (x - f64::from(resolved.x), y - f64::from(resolved.y))
    } else {
        (x, y)
    };
    let local_x = x.round() as i32;
    let local_y = y.round() as i32;
    if local_x < 0
        || local_y < 0
        || local_x >= resolved.width as i32
        || local_y >= resolved.height as i32
    {
        return Err(rejected("INVALID_ARGUMENT", "point is outside the window"));
    }
    let (target, event_x, event_y) = find_child_at(x11, resolved.id, local_x, local_y)?;
    let point = SyntheticPoint {
        root_x: resolved.x + local_x,
        root_y: resolved.y + local_y,
        event_x,
        event_y,
    };
    let mut sent_any = false;
    for index in 0..request.count {
        let result = (|| -> Result<(), String> {
            let press = send_button_event(
                x11,
                target,
                request.button,
                true,
                point,
                KeyButMask::default(),
            )
            .map_err(|_| "the background click could not be posted".to_string())?;
            let release = send_button_event(
                x11,
                target,
                request.button,
                false,
                point,
                button_mask(request.button),
            )
            .map_err(|_| "the background click could not be posted".to_string())?;
            x11.flush()
                .map_err(|_| "the background click could not be posted".to_string())?;
            press
                .check()
                .map_err(|error| format!("the X server rejected the background click: {error}"))?;
            release
                .check()
                .map_err(|error| format!("the X server rejected the background click: {error}"))?;
            Ok(())
        })();
        if let Err(message) = result {
            return Err(if sent_any {
                DriverError::applied("CLICK_FAILED", message)
            } else {
                DriverError::rejected("CLICK_FAILED", message)
            });
        }
        sent_any = true;
        if index + 1 < request.count {
            thread::sleep(Duration::from_millis(35));
        }
    }
    Ok(json!({
        "effect": "confirmed",
        "route": "send_event",
        "button": request.button.name(),
        "count": request.count,
        "sent": {
            "destination": target,
            "event_mask": u32::from(EventMask::BUTTON_PRESS),
            "release_event_mask": u32::from(EventMask::BUTTON_RELEASE),
            "event_window": target,
            "root": x11.root,
            "same_screen": true,
            "event_x": i32::from(root_coord(event_x)),
            "event_y": i32::from(root_coord(event_y)),
            "root_x": i32::from(root_coord(point.root_x)),
            "root_y": i32::from(root_coord(point.root_y)),
            "state": 0,
            "release_state": u16::from(button_mask(request.button)),
            "detail": button_code(request.button),
            "time": 0,
        },
    }))
}

pub(crate) fn click(request: &ClickRequest) -> Result<Value, DriverError> {
    let (x, y) = match &request.position {
        ClickPosition::Point { x, y } => (*x, *y),
        ClickPosition::ElementToken(_) => {
            return Err(rejected(
                "STALE_ELEMENT_TOKEN",
                "element tokens are resolved before the platform call",
            ));
        }
    };
    let x11 = X11::connect()?;
    let atoms = load_atoms(&x11).map_err(|_| input_error())?;
    if request.delivery_mode == DeliveryMode::Background {
        return click_background(&x11, &atoms, request, x, y);
    }
    let (desktop_x, desktop_y) = if request.from_element {
        (x.round() as i32, y.round() as i32)
    } else {
        desktop_point_for(&x11, &atoms, &request.target, x, y)?
    };
    ensure_point_on_desktop(&x11, desktop_x, desktop_y)?;
    xtest_check(&x11)?;
    move_pointer(&x11, desktop_x, desktop_y)?;
    x11.sync().map_err(|_| input_error())?;
    let code = button_code(request.button);
    let mut sent_any = false;
    for index in 0..request.count {
        let press = xtest_event(&x11, 4, code, 0, 0);
        if press.is_err() {
            return Err(if sent_any {
                applied_error("CLICK_FAILED", "synthetic click input was interrupted")
            } else {
                rejected("CLICK_FAILED", "the click could not be delivered")
            });
        }
        sent_any = true;
        thread::sleep(Duration::from_millis(12));
        if let Err(error) = xtest_event(&x11, 5, code, 0, 0) {
            return Err(if sent_any {
                applied_error("CLICK_FAILED", "synthetic click input was interrupted")
            } else {
                error
            });
        }
        if index + 1 < request.count {
            thread::sleep(Duration::from_millis(35));
        }
    }
    x11.sync()
        .map_err(|_| applied_error("CLICK_FAILED", "the click could not be confirmed"))?;
    let cursor = cursor_position(&x11);
    Ok(json!({
        "effect": "confirmed",
        "route": "xtest",
        "button": request.button.name(),
        "count": request.count,
        "cursor": cursor.map(|(cx, cy)| json!({"x": cx, "y": cy})),
        "foreground": active_window_id(&x11, &atoms).map_or(Value::Null, |id| json!(id)),
    }))
}

fn drag_background(
    x11: &X11,
    atoms: &Atoms,
    request: &DragRequest,
    cancel: &AtomicBool,
) -> Result<Value, DriverError> {
    let Target::Window { window_id, pid } = &request.target else {
        return Err(rejected(
            "BACKGROUND_UNAVAILABLE",
            "desktop drags require foreground delivery",
        ));
    };
    let resolved = resolve_window(x11, atoms, *window_id, *pid)?;
    let mut points = Vec::with_capacity(request.points.len());
    for point in &request.points {
        let local_x = point.x.round() as i32;
        let local_y = point.y.round() as i32;
        if local_x < 0
            || local_y < 0
            || local_x >= resolved.width as i32
            || local_y >= resolved.height as i32
        {
            return Err(rejected("INVALID_ARGUMENT", "point is outside the window"));
        }
        points.push((resolved.x + local_x, resolved.y + local_y));
    }
    let start = points.first().copied().unwrap_or((resolved.x, resolved.y));
    let (target, start_event_x, start_event_y) =
        find_child_at(x11, resolved.id, start.0 - resolved.x, start.1 - resolved.y)?;
    let target_origin = x11
        .conn
        .translate_coordinates(target, x11.root, 0, 0)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|reply| (i32::from(reply.dst_x), i32::from(reply.dst_y)))
        .unwrap_or((resolved.x, resolved.y));
    let mut state = button_mask(request.button);
    for modifier in &request.modifiers {
        if let Some(mask) = modifier_mask(modifier) {
            state |= mask;
        }
    }
    let press = send_button_event(
        x11,
        target,
        request.button,
        true,
        SyntheticPoint {
            root_x: start.0,
            root_y: start.1,
            event_x: start_event_x,
            event_y: start_event_y,
        },
        KeyButMask::default(),
    );
    if press.is_err() {
        return Err(rejected(
            "DRAG_FAILED",
            "the background drag could not be posted",
        ));
    }
    let segments = points.len().saturating_sub(1).max(1);
    let steps_per_segment = (request.steps as usize / segments).max(1);
    let total_steps = steps_per_segment * segments;
    let step_delay = if request.duration_ms > 0 {
        Duration::from_millis((request.duration_ms / total_steps as u64).max(1))
    } else {
        Duration::from_millis(12)
    };
    let mut cancelled = false;
    'outer: for segment in 0..segments {
        let (x0, y0) = points[segment];
        let (x1, y1) = points[segment + 1];
        for step in 1..=steps_per_segment {
            if cancel.load(Ordering::SeqCst) {
                cancelled = true;
                break 'outer;
            }
            let t = step as f64 / steps_per_segment as f64;
            let x = x0 + ((x1 - x0) as f64 * t).round() as i32;
            let y = y0 + ((y1 - y0) as f64 * t).round() as i32;
            let _ = send_motion_event(
                x11,
                target,
                request.button,
                SyntheticPoint {
                    root_x: x,
                    root_y: y,
                    event_x: x - target_origin.0,
                    event_y: y - target_origin.1,
                },
                state,
            );
            let _ = x11.flush();
            thread::sleep(step_delay);
        }
    }
    let _ = send_button_event(
        x11,
        target,
        request.button,
        false,
        SyntheticPoint {
            root_x: points.last().map_or(start.0, |point| point.0),
            root_y: points.last().map_or(start.1, |point| point.1),
            event_x: points
                .last()
                .map_or(start_event_x, |point| point.0 - target_origin.0),
            event_y: points
                .last()
                .map_or(start_event_y, |point| point.1 - target_origin.1),
        },
        state,
    );
    let _ = x11.flush();
    if cancelled {
        return Err(DriverError::cancelled());
    }
    Ok(json!({
        "effect": "confirmed",
        "route": "send_event",
        "button": request.button.name(),
    }))
}

pub(crate) fn drag(request: &DragRequest, cancel: &AtomicBool) -> Result<Value, DriverError> {
    let x11 = X11::connect()?;
    let atoms = load_atoms(&x11).map_err(|_| input_error())?;
    if request.delivery_mode == DeliveryMode::Background {
        return drag_background(&x11, &atoms, request, cancel);
    }
    let mut points = Vec::with_capacity(request.points.len());
    for point in &request.points {
        let (x, y) = desktop_point_for(&x11, &atoms, &request.target, point.x, point.y)?;
        ensure_point_on_desktop(&x11, x, y)?;
        points.push((x, y));
    }
    xtest_check(&x11)?;
    let keymap = KeyMap::load(&x11.conn).map_err(|_| input_error())?;
    let mut modifier_keycodes = Vec::new();
    for modifier in &request.modifiers {
        let keysym = modifier_keysym(modifier)
            .ok_or_else(|| rejected("INVALID_ARGUMENT", "unknown modifier"))?;
        let (keycode, _) = keymap
            .lookup(keysym)
            .ok_or_else(|| rejected("KEY_UNAVAILABLE", "the keyboard layout lacks a modifier"))?;
        modifier_keycodes.push(keycode);
    }
    let mut applied = false;
    for &keycode in &modifier_keycodes {
        if xtest_event(&x11, 2, keycode, 0, 0).is_err() {
            for &held in modifier_keycodes
                .iter()
                .take_while(|&&held| held != keycode)
            {
                let _ = xtest_event(&x11, 3, held, 0, 0);
            }
            return Err(if applied {
                applied_error("DRAG_FAILED", "synthetic drag input was interrupted")
            } else {
                input_error()
            });
        }
        applied = true;
    }
    let code = button_code(request.button);
    let (start_x, start_y) = points[0];
    let fail = |x11: &X11, applied: bool| -> DriverError {
        let _ = xtest_event(x11, 5, code, 0, 0);
        for &keycode in modifier_keycodes.iter().rev() {
            let _ = xtest_event(x11, 3, keycode, 0, 0);
        }
        let _ = x11.flush();
        if applied {
            applied_error("DRAG_FAILED", "synthetic drag input was interrupted")
        } else {
            input_error()
        }
    };
    if move_pointer(&x11, start_x, start_y).is_err() {
        return Err(fail(&x11, applied));
    }
    x11.sync().map_err(|_| fail(&x11, applied))?;
    if xtest_event(&x11, 4, code, 0, 0).is_err() {
        return Err(fail(&x11, applied));
    }
    let segments = points.len().saturating_sub(1).max(1);
    let steps_per_segment = (request.steps as usize / segments).max(1);
    let total_steps = steps_per_segment * segments;
    let step_delay = if request.duration_ms > 0 {
        Duration::from_millis((request.duration_ms / total_steps as u64).max(1))
    } else {
        Duration::from_millis(12)
    };
    let mut cancelled = false;
    'outer: for segment in 0..segments {
        let (x0, y0) = points[segment];
        let (x1, y1) = points[segment + 1];
        for step in 1..=steps_per_segment {
            if cancel.load(Ordering::SeqCst) {
                cancelled = true;
                break 'outer;
            }
            let t = step as f64 / steps_per_segment as f64;
            let x = x0 + ((x1 - x0) as f64 * t).round() as i32;
            let y = y0 + ((y1 - y0) as f64 * t).round() as i32;
            if move_pointer(&x11, x, y).is_err() {
                return Err(fail(&x11, true));
            }
            let _ = x11.flush();
            thread::sleep(step_delay);
        }
    }
    let release = xtest_event(&x11, 5, code, 0, 0);
    for &keycode in modifier_keycodes.iter().rev() {
        let _ = xtest_event(&x11, 3, keycode, 0, 0);
    }
    let _ = x11.sync();
    if cancelled {
        return Err(DriverError::cancelled());
    }
    release.map_err(|_| applied_error("DRAG_FAILED", "synthetic drag input was interrupted"))?;
    let cursor = cursor_position(&x11);
    Ok(json!({
        "effect": "confirmed",
        "route": "xtest",
        "button": request.button.name(),
        "cursor": cursor.map(|(cx, cy)| json!({"x": cx, "y": cy})),
    }))
}

fn scroll_buttons(
    scroll_x: i32,
    scroll_y: i32,
    page: bool,
) -> Result<(i64, i64, bool), DriverError> {
    let multiplier = if page { 3i64 } else { 1i64 };
    let vertical = i64::from(scroll_y) * multiplier;
    let horizontal = i64::from(scroll_x) * multiplier;
    let mut clamped = false;
    let vertical = if vertical.abs() > MAX_SCROLL_CLICKS {
        clamped = true;
        vertical.signum() * MAX_SCROLL_CLICKS
    } else {
        vertical
    };
    let horizontal = if horizontal.abs() > MAX_SCROLL_CLICKS {
        clamped = true;
        horizontal.signum() * MAX_SCROLL_CLICKS
    } else {
        horizontal
    };
    Ok((horizontal, vertical, clamped))
}

fn wheel_button(vertical: i64) -> u8 {
    if vertical > 0 { 5 } else { 4 }
}

fn horizontal_wheel_button(horizontal: i64) -> u8 {
    if horizontal > 0 { 7 } else { 6 }
}

pub(crate) fn scroll(request: &ScrollRequest) -> Result<Value, DriverError> {
    let x11 = X11::connect()?;
    let atoms = load_atoms(&x11).map_err(|_| input_error())?;
    let (horizontal, vertical, clamped) =
        scroll_buttons(request.scroll_x, request.scroll_y, request.page)?;
    if request.delivery_mode == DeliveryMode::Background {
        let Target::Window { window_id, pid } = &request.target else {
            return Err(rejected(
                "BACKGROUND_UNAVAILABLE",
                "desktop scrolls require foreground delivery",
            ));
        };
        let resolved = resolve_window(&x11, &atoms, *window_id, *pid)?;
        let local_x = request.x.round() as i32;
        let local_y = request.y.round() as i32;
        if local_x < 0
            || local_y < 0
            || local_x >= resolved.width as i32
            || local_y >= resolved.height as i32
        {
            return Err(rejected("INVALID_ARGUMENT", "point is outside the window"));
        }
        let (target, event_x, event_y) = find_child_at(&x11, resolved.id, local_x, local_y)?;
        let mut buttons: Vec<u8> = Vec::new();
        if vertical != 0 {
            buttons.extend(std::iter::repeat_n(
                wheel_button(vertical),
                vertical.unsigned_abs() as usize,
            ));
        }
        if horizontal != 0 {
            buttons.extend(std::iter::repeat_n(
                horizontal_wheel_button(horizontal),
                horizontal.unsigned_abs() as usize,
            ));
        }
        for button in buttons {
            let press = ButtonPressEvent {
                response_type: x11rb::protocol::xproto::BUTTON_PRESS_EVENT,
                detail: button,
                sequence: 0,
                time: 0,
                root: x11.root,
                event: target,
                child: 0,
                root_x: root_coord(resolved.x + local_x),
                root_y: root_coord(resolved.y + local_y),
                event_x: root_coord(event_x),
                event_y: root_coord(event_y),
                state: KeyButMask::default(),
                same_screen: true,
            };
            let release = ButtonReleaseEvent {
                response_type: x11rb::protocol::xproto::BUTTON_RELEASE_EVENT,
                detail: button,
                sequence: 0,
                time: 0,
                root: x11.root,
                event: target,
                child: 0,
                root_x: root_coord(resolved.x + local_x),
                root_y: root_coord(resolved.y + local_y),
                event_x: root_coord(event_x),
                event_y: root_coord(event_y),
                state: KeyButMask::default(),
                same_screen: true,
            };
            let pressed = x11
                .conn
                .send_event(true, target, EventMask::BUTTON_PRESS, press)
                .is_ok();
            let released = x11
                .conn
                .send_event(true, target, EventMask::BUTTON_RELEASE, release)
                .is_ok();
            if !pressed || !released {
                return Err(applied_error(
                    "SCROLL_FAILED",
                    "the background wheel event could not be posted",
                ));
            }
        }
        x11.flush().map_err(|_| {
            applied_error(
                "SCROLL_FAILED",
                "the background wheel event could not be posted",
            )
        })?;
        let mut result = json!({"effect": "confirmed", "route": "send_event"});
        if clamped {
            result["clamped"] = json!(true);
        }
        return Ok(result);
    }
    let (desktop_x, desktop_y) =
        desktop_point_for(&x11, &atoms, &request.target, request.x, request.y)?;
    ensure_point_on_desktop(&x11, desktop_x, desktop_y)?;
    xtest_check(&x11)?;
    move_pointer(&x11, desktop_x, desktop_y)?;
    x11.sync().map_err(|_| input_error())?;
    let mut applied = false;
    if vertical != 0 {
        let button = wheel_button(vertical);
        for _ in 0..vertical.unsigned_abs() {
            if xtest_event(&x11, 4, button, 0, 0).is_err() {
                return Err(if applied {
                    applied_error("SCROLL_FAILED", "synthetic wheel input was interrupted")
                } else {
                    input_error()
                });
            }
            applied = true;
            let _ = xtest_event(&x11, 5, button, 0, 0);
            thread::sleep(Duration::from_millis(2));
        }
    }
    if horizontal != 0 {
        let button = horizontal_wheel_button(horizontal);
        for _ in 0..horizontal.unsigned_abs() {
            if xtest_event(&x11, 4, button, 0, 0).is_err() {
                return Err(if applied {
                    applied_error("SCROLL_FAILED", "synthetic wheel input was interrupted")
                } else {
                    input_error()
                });
            }
            applied = true;
            let _ = xtest_event(&x11, 5, button, 0, 0);
            thread::sleep(Duration::from_millis(2));
        }
    }
    x11.sync()
        .map_err(|_| applied_error("SCROLL_FAILED", "synthetic wheel input was interrupted"))?;
    let mut result = json!({"effect": "confirmed", "route": "xtest"});
    if clamped {
        result["clamped"] = json!(true);
    }
    Ok(result)
}

struct KeyMap {
    first_keycode: u8,
    keysyms_per_keycode: usize,
    keysyms: Vec<Keysym>,
}

impl KeyMap {
    fn load(conn: &RustConnection) -> XResult<Self> {
        let setup = conn.setup();
        let first_keycode = setup.min_keycode;
        let count = setup
            .max_keycode
            .saturating_sub(setup.min_keycode)
            .saturating_add(1);
        if count == 0 {
            return Err(XErr);
        }
        let cookie = xerr(conn.get_keyboard_mapping(first_keycode, count))?;
        let reply = xerr(cookie.reply())?;
        let keysyms_per_keycode = usize::from(reply.keysyms_per_keycode);
        if keysyms_per_keycode == 0 {
            return Err(XErr);
        }
        Ok(Self {
            first_keycode,
            keysyms_per_keycode,
            keysyms: reply.keysyms,
        })
    }

    fn lookup(&self, keysym: Keysym) -> Option<(Keycode, bool)> {
        let mut shifted = None;
        let rows = self.keysyms.len() / self.keysyms_per_keycode;
        for row in 0..rows {
            let base = row * self.keysyms_per_keycode;
            let keycode = u16::from(self.first_keycode).checked_add(row as u16)?;
            if keycode > u16::from(u8::MAX) {
                break;
            }
            let keycode = keycode as u8;
            if self.keysyms[base] == keysym {
                return Some((keycode, false));
            }
            if self.keysyms_per_keycode > 1 && shifted.is_none() && self.keysyms[base + 1] == keysym
            {
                shifted = Some((keycode, true));
            }
        }
        shifted
    }
}

fn key_press(x11: &X11, keycode: u8, press: bool) -> Result<(), DriverError> {
    xtest_event(x11, if press { 2 } else { 3 }, keycode, 0, 0)
}

fn tap_keycode(x11: &X11, keycode: u8) -> Result<(), DriverError> {
    key_press(x11, keycode, true)?;
    thread::sleep(Duration::from_millis(8));
    key_press(x11, keycode, false)?;
    x11.flush().map_err(|_| input_error())
}

fn require_keycode(keymap: &KeyMap, keysym: Keysym) -> Result<u8, DriverError> {
    keymap
        .lookup(keysym)
        .map(|(keycode, _)| keycode)
        .ok_or_else(|| {
            rejected(
                "KEY_UNAVAILABLE",
                "the keyboard layout does not provide this key",
            )
        })
}

fn focus_window_for_keyboard(x11: &X11, atoms: &Atoms, window: Window) -> Result<(), DriverError> {
    let already_active = active_window_property(x11, atoms) == Some(window)
        || focused_window_chain(x11).contains(&window);
    if !focus_window_impl(x11, atoms, window)? {
        return Err(rejected(
            "FOCUS_FAILED",
            "the target window could not be focused",
        ));
    }
    if !already_active {
        thread::sleep(Duration::from_millis(POST_FOCUS_SETTLE_MS));
    }
    Ok(())
}

pub(crate) fn type_text(
    request: &TypeTextRequest,
    cancel: &AtomicBool,
) -> Result<Value, DriverError> {
    let x11 = X11::connect()?;
    let atoms = load_atoms(&x11).map_err(|_| input_error())?;
    if matches!(request.target, Target::Window { .. }) {
        let Target::Window { window_id, pid } = &request.target else {
            unreachable!("checked above");
        };
        let resolved = resolve_window(&x11, &atoms, *window_id, *pid)?;
        focus_window_for_keyboard(&x11, &atoms, resolved.id)?;
    }
    xtest_check(&x11)?;
    let keymap = KeyMap::load(&x11.conn).map_err(|_| input_error())?;
    let per = u8::try_from(keymap.keysyms_per_keycode).unwrap_or(0);
    let plan = x11_text_plan::plan_text(&request.text, keymap.first_keycode, per, &keymap.keysyms);
    let spare = if plan.iter().any(|key| key.in_map.is_none()) {
        let spares =
            x11_text_plan::available_spare_keycodes(keymap.first_keycode, per, &keymap.keysyms);
        Some(x11_text_plan::select_spare_keycode(&spares).ok_or_else(|| {
            rejected(
                "TYPE_FAILED",
                "no spare keycode is available for Unicode typing",
            )
        })?)
    } else {
        None
    };
    let shift_keycode = if plan.iter().any(|key| matches!(key.in_map, Some((_, true)))) {
        Some(require_keycode(&keymap, 0xffe1)?)
    } else {
        None
    };
    let spare_width = keymap.keysyms_per_keycode;
    let mapping_per = u8::try_from(spare_width).unwrap_or(1);
    let blank = vec![0u32; spare_width];
    let restore = |x11: &X11| {
        if let Some(spare) = spare {
            let _ = x11
                .conn
                .change_keyboard_mapping(1, spare, mapping_per, &blank);
        }
        let _ = x11.conn.sync();
    };
    let delay_ms = if plan.iter().any(|key| key.extended) {
        x11_text_plan::KEY_DELAY_MS
    } else {
        TYPE_CHAR_DELAY_MS
    };
    let mut sent_any = false;
    let mut bound_keysym: Option<u32> = None;
    let mut last_borrowed_at: Option<Instant> = None;
    let mut result = Ok(());
    for key in &plan {
        if cancel.load(Ordering::SeqCst) {
            restore(&x11);
            return Err(DriverError::cancelled());
        }
        if key.boundary_before && sent_any {
            thread::sleep(Duration::from_millis(
                x11_text_plan::NON_ASCII_BOUNDARY_SETTLE_MS,
            ));
        }
        let delivered: Result<(), DriverError> = match key.in_map {
            Some((keycode, shift)) => {
                if shift {
                    let shift_keycode = shift_keycode.ok_or_else(input_error)?;
                    let ok = key_press(&x11, shift_keycode, true).is_ok()
                        && tap_keycode(&x11, keycode).is_ok()
                        && key_press(&x11, shift_keycode, false).is_ok()
                        && x11.flush().is_ok();
                    if ok { Ok(()) } else { Err(input_error()) }
                } else {
                    tap_keycode(&x11, keycode)
                }
            }
            None => {
                let spare = spare.ok_or_else(input_error)?;
                if bound_keysym != Some(key.keysym) {
                    let syms = vec![key.keysym; spare_width];
                    let ok = x11
                        .conn
                        .change_keyboard_mapping(1, spare, mapping_per, &syms)
                        .is_ok()
                        && x11.conn.sync().is_ok();
                    if !ok {
                        Err(input_error())
                    } else {
                        bound_keysym = Some(key.keysym);
                        thread::sleep(Duration::from_millis(x11_text_plan::SPARE_BIND_SETTLE_MS));
                        tap_keycode(&x11, spare)
                    }
                } else {
                    tap_keycode(&x11, spare)
                }
            }
        };
        if let Err(error) = delivered {
            restore(&x11);
            result = Err(if sent_any {
                applied_error("TYPE_FAILED", "synthetic typing was interrupted")
            } else {
                error
            });
            break;
        }
        if key.in_map.is_none() {
            last_borrowed_at = Some(Instant::now());
        }
        sent_any = true;
        thread::sleep(Duration::from_millis(delay_ms));
    }
    if result.is_ok() {
        if let Some(last) = last_borrowed_at {
            let idle = Duration::from_millis(x11_text_plan::SPARE_KEYCODE_IDLE_MS);
            let elapsed = last.elapsed();
            if elapsed < idle {
                thread::sleep(idle - elapsed);
            }
        }
    }
    restore(&x11);
    result?;
    Ok(json!({
        "effect": "confirmed",
        "route": "xtest",
        "chars": request.text.chars().count(),
    }))
}

fn focus_target_if_window(x11: &X11, atoms: &Atoms, target: &Target) -> Result<(), DriverError> {
    if let Target::Window { window_id, pid } = target {
        let resolved = resolve_window(x11, atoms, *window_id, *pid)?;
        focus_window_for_keyboard(x11, atoms, resolved.id)?;
    }
    Ok(())
}

fn press_keycodes(x11: &X11, keycodes: &[u8]) -> Result<(), DriverError> {
    for (pressed, &keycode) in keycodes.iter().enumerate() {
        if key_press(x11, keycode, true).is_err() {
            for &held in keycodes[..pressed].iter().rev() {
                let _ = key_press(x11, held, false);
            }
            let _ = x11.flush();
            let _ = x11.sync();
            return Err(if pressed > 0 {
                applied_error("INPUT_FAILED", "synthetic key input was interrupted")
            } else {
                input_error()
            });
        }
    }
    let _ = x11.flush();
    thread::sleep(Duration::from_millis(35));
    let mut release_failed = false;
    for &keycode in keycodes.iter().rev() {
        if key_press(x11, keycode, false).is_err() {
            release_failed = true;
        }
    }
    let _ = x11.flush();
    if release_failed || x11.sync().is_err() {
        return Err(applied_error(
            "INPUT_FAILED",
            "synthetic key release was interrupted",
        ));
    }
    Ok(())
}

pub(crate) fn press_key(request: &PressKeyRequest) -> Result<Value, DriverError> {
    let x11 = X11::connect()?;
    let atoms = load_atoms(&x11).map_err(|_| input_error())?;
    focus_target_if_window(&x11, &atoms, &request.target)?;
    xtest_check(&x11)?;
    let keymap = KeyMap::load(&x11.conn).map_err(|_| input_error())?;
    let keysym = key_name_to_keysym(&request.key)
        .ok_or_else(|| rejected("INVALID_ARGUMENT", "unknown key name"))?;
    let (keycode, needs_shift) = keymap.lookup(keysym).ok_or_else(|| {
        rejected(
            "KEY_UNAVAILABLE",
            "the keyboard layout does not provide this key",
        )
    })?;
    let mut keycodes = Vec::new();
    let mut has_shift = false;
    for modifier in &request.modifiers {
        let modifier_sym = modifier_keysym(modifier)
            .ok_or_else(|| rejected("INVALID_ARGUMENT", "unknown modifier"))?;
        if modifier_sym == 0xffe1 {
            has_shift = true;
        }
        let (code, _) = keymap.lookup(modifier_sym).ok_or_else(|| {
            rejected(
                "KEY_UNAVAILABLE",
                "the keyboard layout lacks a modifier key",
            )
        })?;
        keycodes.push(code);
    }
    if needs_shift && !has_shift {
        let shift = require_keycode(&keymap, 0xffe1)?;
        keycodes.push(shift);
    }
    keycodes.push(keycode);
    press_keycodes(&x11, &keycodes)?;
    Ok(json!({
        "effect": "confirmed",
        "route": "xtest",
        "key": request.key,
    }))
}

pub(crate) fn hotkey(request: &HotkeyRequest) -> Result<Value, DriverError> {
    let x11 = X11::connect()?;
    let atoms = load_atoms(&x11).map_err(|_| input_error())?;
    focus_target_if_window(&x11, &atoms, &request.target)?;
    xtest_check(&x11)?;
    let keymap = KeyMap::load(&x11.conn).map_err(|_| input_error())?;
    let mut keycodes = Vec::with_capacity(request.keys.len() + 1);
    let mut needs_shift = false;
    let mut has_shift = false;
    for key in &request.keys {
        let keysym = key_name_to_keysym(key)
            .ok_or_else(|| rejected("INVALID_ARGUMENT", "unknown key name"))?;
        if keysym == 0xffe1 {
            has_shift = true;
        }
        let (keycode, shifted) = keymap.lookup(keysym).ok_or_else(|| {
            rejected(
                "KEY_UNAVAILABLE",
                "the keyboard layout does not provide this key",
            )
        })?;
        needs_shift |= shifted;
        keycodes.push(keycode);
    }
    if needs_shift && !has_shift {
        let shift = require_keycode(&keymap, 0xffe1)?;
        keycodes.insert(0, shift);
    }
    press_keycodes(&x11, &keycodes)?;
    Ok(json!({
        "effect": "confirmed",
        "route": "xtest",
        "keys": request.keys,
    }))
}

fn window_bounds(x11: &X11, window: Window) -> Option<(i32, i32, i32, i32)> {
    let geometry = x11.conn.get_geometry(window).ok()?.reply().ok()?;
    let translated = x11
        .conn
        .translate_coordinates(window, x11.root, 0, 0)
        .ok()?
        .reply()
        .ok()?;
    Some((
        i32::from(translated.dst_x),
        i32::from(translated.dst_y),
        i32::from(geometry.width),
        i32::from(geometry.height),
    ))
}

pub(crate) fn set_window_frame(request: &SetWindowFrameRequest) -> Result<Value, DriverError> {
    let x11 = X11::connect()?;
    let atoms = load_atoms(&x11)
        .map_err(|_| rejected("SET_FRAME_FAILED", "the window frame could not be changed"))?;
    let resolved = resolve_window(&x11, &atoms, request.window_id, request.pid)?;
    let x = request.x.round() as i32;
    let y = request.y.round() as i32;
    let width = request.width.round() as i32;
    let height = request.height.round() as i32;
    if width <= 0 || height <= 0 {
        return Err(rejected(
            "INVALID_ARGUMENT",
            "window frame must have a positive size",
        ));
    }
    let mut sent_moveresize = false;
    if let Some(atom) = atoms.moveresize_window {
        const STATIC_GRAVITY: u32 = 10;
        const X_PRESENT: u32 = 1 << 8;
        const Y_PRESENT: u32 = 1 << 9;
        const WIDTH_PRESENT: u32 = 1 << 10;
        const HEIGHT_PRESENT: u32 = 1 << 11;
        const SOURCE_APPLICATION: u32 = 1 << 12;
        let flags = STATIC_GRAVITY
            | X_PRESENT
            | Y_PRESENT
            | WIDTH_PRESENT
            | HEIGHT_PRESENT
            | SOURCE_APPLICATION;
        let event = ClientMessageEvent::new(
            32,
            resolved.id,
            atom,
            [flags, x as u32, y as u32, width as u32, height as u32],
        );
        x11.conn
            .send_event(
                false,
                x11.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                event,
            )
            .map_err(|_| rejected("SET_FRAME_FAILED", "the frame request could not be sent"))?;
        x11.flush()
            .map_err(|_| rejected("SET_FRAME_FAILED", "the frame request could not be sent"))?;
        sent_moveresize = true;
    }
    let matches = |bounds: (i32, i32, i32, i32)| -> bool {
        (bounds.0 - x).abs() <= 1
            && (bounds.1 - y).abs() <= 1
            && (bounds.2 - width).abs() <= 1
            && (bounds.3 - height).abs() <= 1
    };
    let deadline = Instant::now() + Duration::from_millis(FRAME_CONFIRM_MS);
    let mut observed = window_bounds(&x11, resolved.id);
    let mut configured = false;
    while Instant::now() < deadline {
        if observed.is_some_and(matches) {
            break;
        }
        if !configured && Instant::now() + Duration::from_millis(120) >= deadline {
            configured = true;
            let _ = x11.conn.configure_window(
                resolved.id,
                &ConfigureWindowAux::new()
                    .x(Some(x))
                    .y(Some(y))
                    .width(Some(width.max(1) as u32))
                    .height(Some(height.max(1) as u32)),
            );
            let _ = x11.flush();
            sent_moveresize = true;
        }
        thread::sleep(Duration::from_millis(30));
        observed = window_bounds(&x11, resolved.id);
    }
    let Some((ax, ay, aw, ah)) = observed else {
        return Err(if sent_moveresize {
            applied_error(
                "SET_FRAME_FAILED",
                "the window frame could not be read back",
            )
        } else {
            rejected("SET_FRAME_FAILED", "the window frame could not be changed")
        });
    };
    let confirmed = (ax - x).abs() <= 1
        && (ay - y).abs() <= 1
        && (aw - width).abs() <= 1
        && (ah - height).abs() <= 1;
    Ok(json!({
        "effect": if confirmed { "confirmed" } else { "partial" },
        "route": "moveresize_window",
        "bounds": {"x": ax, "y": ay, "width": aw, "height": ah},
    }))
}

pub(crate) fn invoke_menu(request: &InvokeMenuRequest) -> Result<Value, DriverError> {
    let x11 = X11::connect()?;
    let atoms = load_atoms(&x11)
        .map_err(|_| rejected("MENU_NOT_FOUND", "the window menu is unavailable"))?;
    let resolved = resolve_window(&x11, &atoms, request.window_id, request.pid)?;
    let pid = resolved.pid.ok_or_else(|| {
        rejected(
            "MENU_NOT_FOUND",
            "the window has no attributable process for accessibility",
        )
    })?;
    let action = atspi::invoke_menu(pid, &request.path)?;
    Ok(json!({
        "effect": "confirmed",
        "route": "menu",
        "command_id": 0,
        "action": action,
    }))
}

// ---------------------------------------------------------------------------
// X11 clipboard owner thread
// ---------------------------------------------------------------------------

pub(crate) enum ClipboardRequest {
    Write {
        text: String,
        reply: Sender<Result<(), DriverError>>,
    },
    Read {
        limit: usize,
        reply: Sender<Result<String, DriverError>>,
    },
}

pub(crate) struct ClipboardHandle {
    tx: Sender<ClipboardRequest>,
    alive: Arc<AtomicBool>,
}

impl ClipboardHandle {
    pub(crate) fn spawn() -> Result<Self, DriverError> {
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), DriverError>>();
        let (tx, rx) = mpsc::channel::<ClipboardRequest>();
        let alive = Arc::new(AtomicBool::new(true));
        let thread_alive = Arc::clone(&alive);
        thread::Builder::new()
            .name("comgu-cua-clipboard".to_string())
            .spawn(move || clipboard_thread(rx, ready_tx, thread_alive))
            .map_err(|_| clipboard_failed())?;
        match ready_rx.recv_timeout(CLIPBOARD_RESPONSE_TIMEOUT) {
            Ok(Ok(())) => Ok(Self { tx, alive }),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(clipboard_failed()),
        }
    }

    pub(crate) fn is_connected(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub(crate) fn write(&self, text: &str) -> Result<(), DriverError> {
        let (reply, response) = mpsc::channel();
        self.tx
            .send(ClipboardRequest::Write {
                text: text.to_string(),
                reply,
            })
            .map_err(|_| clipboard_failed())?;
        response
            .recv_timeout(CLIPBOARD_RESPONSE_TIMEOUT)
            .map_err(|_| clipboard_failed())?
    }

    pub(crate) fn read(&self, limit: usize) -> Result<String, DriverError> {
        let (reply, response) = mpsc::channel();
        self.tx
            .send(ClipboardRequest::Read { limit, reply })
            .map_err(|_| clipboard_failed())?;
        response
            .recv_timeout(CLIPBOARD_RESPONSE_TIMEOUT)
            .map_err(|_| clipboard_failed())?
    }
}

fn clipboard_failed() -> DriverError {
    rejected("CLIPBOARD_FAILED", "the clipboard operation failed")
}

fn latin1_encode(text: &str) -> Vec<u8> {
    text.chars()
        .map(|ch| {
            let code = ch as u32;
            if code <= 0xFF { code as u8 } else { b'?' }
        })
        .collect()
}

fn latin1_decode(bytes: &[u8]) -> String {
    bytes.iter().map(|&byte| char::from(byte)).collect()
}

struct ClipboardAtoms {
    clipboard: Atom,
    utf8_string: Atom,
    text_plain_utf8: Atom,
    text_plain: Atom,
    string: Atom,
    targets: Atom,
    incr: Atom,
    property: Atom,
}

struct IncrOutgoing {
    data: Vec<u8>,
    offset: usize,
    type_atom: Atom,
    requestor: Window,
    property: Atom,
}

fn clipboard_thread(
    rx: Receiver<ClipboardRequest>,
    ready: Sender<Result<(), DriverError>>,
    alive: Arc<AtomicBool>,
) {
    struct AliveGuard(Arc<AtomicBool>);
    impl Drop for AliveGuard {
        fn drop(&mut self) {
            self.0.store(false, Ordering::SeqCst);
        }
    }
    let _guard = AliveGuard(alive);
    let (conn, screen_num) = match RustConnection::connect(None) {
        Ok(connection) => connection,
        Err(_) => {
            let _ = ready.send(Err(rejected(
                "DISPLAY_UNAVAILABLE",
                "could not connect to the X11 display",
            )));
            return;
        }
    };
    let Ok(window) = conn.generate_id() else {
        let _ = ready.send(Err(clipboard_failed()));
        return;
    };
    let Ok(root) = conn
        .setup()
        .roots
        .get(screen_num)
        .map(|screen| screen.root)
        .ok_or(())
    else {
        let _ = ready.send(Err(clipboard_failed()));
        return;
    };
    let create = conn
        .create_window(
            0,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )
        .and_then(|_| conn.flush());
    if create.is_err() {
        let _ = ready.send(Err(clipboard_failed()));
        return;
    }
    let intern = |name: &[u8]| -> XResult<Atom> {
        let cookie = xerr(conn.intern_atom(false, name))?;
        Ok(xerr(cookie.reply())?.atom)
    };
    let atoms = (|| -> XResult<ClipboardAtoms> {
        Ok(ClipboardAtoms {
            clipboard: intern(b"CLIPBOARD")?,
            utf8_string: intern(b"UTF8_STRING")?,
            text_plain_utf8: intern(b"text/plain;charset=utf-8")?,
            text_plain: intern(b"text/plain")?,
            string: u32::from(AtomEnum::STRING),
            targets: intern(b"TARGETS")?,
            incr: intern(b"INCR")?,
            property: intern(b"COMGU_CUA_SELECTION")?,
        })
    })();
    let Ok(atoms) = atoms else {
        let _ = ready.send(Err(clipboard_failed()));
        return;
    };
    if ready.send(Ok(())).is_err() {
        return;
    }
    let mut owned: Option<String> = None;
    let mut pending: HashMap<(Window, Atom), IncrOutgoing> = HashMap::new();
    loop {
        loop {
            match rx.try_recv() {
                Ok(ClipboardRequest::Write { text, reply }) => {
                    owned = Some(text);
                    pending.clear();
                    let result = (|| -> Result<(), DriverError> {
                        conn.set_selection_owner(window, atoms.clipboard, 0u32)
                            .map_err(|_| clipboard_failed())?;
                        conn.flush().map_err(|_| clipboard_failed())?;
                        conn.sync().map_err(|_| clipboard_failed())?;
                        let owner = conn
                            .get_selection_owner(atoms.clipboard)
                            .map_err(|_| clipboard_failed())?
                            .reply()
                            .map_err(|_| clipboard_failed())?
                            .owner;
                        if owner != window {
                            return Err(clipboard_failed());
                        }
                        Ok(())
                    })();
                    let _ = reply.send(result);
                }
                Ok(ClipboardRequest::Read { limit, reply }) => {
                    let result = read_selection(&conn, window, &atoms, &owned, limit);
                    let _ = reply.send(result);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        loop {
            match conn.poll_for_event() {
                Ok(Some(event)) => {
                    handle_clipboard_event(&conn, window, &atoms, &mut owned, &mut pending, event);
                }
                Ok(None) => break,
                Err(_) => return,
            }
        }
        let _ = conn.flush();
        thread::sleep(Duration::from_millis(4));
    }
}

fn handle_clipboard_event(
    conn: &RustConnection,
    window: Window,
    atoms: &ClipboardAtoms,
    owned: &mut Option<String>,
    pending: &mut HashMap<(Window, Atom), IncrOutgoing>,
    event: Event,
) {
    match event {
        Event::SelectionRequest(request) => {
            serve_selection_request(conn, window, atoms, owned, pending, request);
        }
        Event::SelectionClear(clear) => {
            if clear.selection == atoms.clipboard && clear.owner == window {
                *owned = None;
                pending.clear();
            }
        }
        Event::PropertyNotify(notify) => {
            if notify.state != Property::DELETE {
                return;
            }
            let key = (notify.window, notify.atom);
            let Some(mut transfer) = pending.remove(&key) else {
                return;
            };
            if transfer.offset < transfer.data.len() {
                let end = (transfer.offset + INCR_CHUNK).min(transfer.data.len());
                let chunk = &transfer.data[transfer.offset..end];
                let _ = conn.change_property8(
                    PropMode::REPLACE,
                    transfer.requestor,
                    transfer.property,
                    transfer.type_atom,
                    chunk,
                );
                transfer.offset = end;
                pending.insert(key, transfer);
            } else {
                let _ = conn.change_property8(
                    PropMode::REPLACE,
                    transfer.requestor,
                    transfer.property,
                    transfer.type_atom,
                    &[],
                );
            }
            let _ = conn.flush();
        }
        _ => {}
    }
}

fn serve_selection_request(
    conn: &RustConnection,
    window: Window,
    atoms: &ClipboardAtoms,
    owned: &Option<String>,
    pending: &mut HashMap<(Window, Atom), IncrOutgoing>,
    request: SelectionRequestEvent,
) {
    if request.selection != atoms.clipboard || request.owner != window {
        send_selection_notify(
            conn,
            request.requestor,
            request.selection,
            request.target,
            0,
            request.time,
        );
        return;
    }
    let mut property = request.property;
    if property == 0 {
        property = request.target;
    }
    if request.target == atoms.targets {
        let targets = [
            atoms.targets,
            atoms.utf8_string,
            atoms.text_plain_utf8,
            atoms.text_plain,
            atoms.string,
        ];
        let cookie = conn.change_property32(
            PropMode::REPLACE,
            request.requestor,
            property,
            AtomEnum::ATOM,
            &targets,
        );
        if cookie.is_ok() {
            send_selection_notify(
                conn,
                request.requestor,
                request.selection,
                request.target,
                property,
                request.time,
            );
        } else {
            send_selection_notify(
                conn,
                request.requestor,
                request.selection,
                request.target,
                0,
                request.time,
            );
        }
        let _ = conn.flush();
        return;
    }
    let target_atom = if request.target == atoms.utf8_string
        || request.target == atoms.text_plain_utf8
        || request.target == atoms.text_plain
    {
        Some((
            request.target,
            owned.as_deref().unwrap_or("").as_bytes().to_vec(),
        ))
    } else if request.target == atoms.string {
        Some((atoms.string, latin1_encode(owned.as_deref().unwrap_or(""))))
    } else {
        None
    };
    let Some((type_atom, data)) = target_atom else {
        send_selection_notify(
            conn,
            request.requestor,
            request.selection,
            request.target,
            0,
            request.time,
        );
        let _ = conn.flush();
        return;
    };
    if data.len() > INCR_THRESHOLD {
        let _ = conn.change_window_attributes(
            request.requestor,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        );
        let cookie = conn.change_property32(
            PropMode::REPLACE,
            request.requestor,
            property,
            atoms.incr,
            &[data.len() as u32],
        );
        if cookie.is_ok() {
            if pending.len() >= MAX_PENDING_INCR {
                pending.clear();
            }
            pending.insert(
                (request.requestor, property),
                IncrOutgoing {
                    data,
                    offset: 0,
                    type_atom,
                    requestor: request.requestor,
                    property,
                },
            );
            send_selection_notify(
                conn,
                request.requestor,
                request.selection,
                request.target,
                property,
                request.time,
            );
        } else {
            send_selection_notify(
                conn,
                request.requestor,
                request.selection,
                request.target,
                0,
                request.time,
            );
        }
    } else {
        let result = conn.change_property8(
            PropMode::REPLACE,
            request.requestor,
            property,
            type_atom,
            &data,
        );
        let reply_property = if result.is_ok() { property } else { 0 };
        send_selection_notify(
            conn,
            request.requestor,
            request.selection,
            request.target,
            reply_property,
            request.time,
        );
    }
    let _ = conn.flush();
}

fn wait_for_selection_notify(
    conn: &RustConnection,
    window: Window,
    owner: Window,
    atoms: &ClipboardAtoms,
    timeout: Duration,
) -> Result<bool, DriverError> {
    let deadline = Instant::now() + timeout;
    let mut seen: Vec<String> = Vec::new();
    loop {
        match conn.poll_for_event() {
            Ok(Some(Event::SelectionNotify(notify))) => {
                if notify.requestor == window && notify.selection == atoms.clipboard {
                    return Ok(notify.property != 0);
                }
                if seen.len() < 8 {
                    seen.push(format!(
                        "SelectionNotify(requestor={:#x}, selection={}, target={}, property={})",
                        notify.requestor, notify.selection, notify.target, notify.property
                    ));
                }
            }
            Ok(Some(event)) => {
                if seen.len() < 8 {
                    seen.push(format!("{event:?}"));
                }
            }
            Ok(None) => {}
            Err(_) => return Err(clipboard_failed()),
        }
        if Instant::now() >= deadline {
            return Err(DriverError::rejected(
                "CLIPBOARD_FAILED",
                format!(
                    "the clipboard owner did not respond (window={:#x}, owner={:#x}, clipboard={}, property={}, utf8={}, seen=[{}])",
                    window,
                    owner,
                    atoms.clipboard,
                    atoms.property,
                    atoms.utf8_string,
                    seen.join("; ")
                ),
            ));
        }
        thread::sleep(Duration::from_millis(2));
    }
}

fn wait_for_property_new_value(
    conn: &RustConnection,
    window: Window,
    property: Atom,
    timeout: Duration,
) -> Result<bool, DriverError> {
    let deadline = Instant::now() + timeout;
    loop {
        match conn.poll_for_event() {
            Ok(Some(Event::PropertyNotify(notify))) => {
                if notify.window == window
                    && notify.atom == property
                    && notify.state == Property::NEW_VALUE
                {
                    return Ok(true);
                }
            }
            Ok(Some(_)) => {}
            Ok(None) => {}
            Err(_) => return Err(clipboard_failed()),
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        thread::sleep(Duration::from_millis(2));
    }
}

fn read_property_bytes(
    conn: &RustConnection,
    window: Window,
    atoms: &ClipboardAtoms,
    limit_bytes: usize,
) -> Result<Vec<u8>, DriverError> {
    let long_length = (limit_bytes / 4 + 16).min(u32::MAX as usize) as u32;
    let cookie = conn
        .get_property(true, window, atoms.property, AtomEnum::ANY, 0, long_length)
        .map_err(|_| clipboard_failed())?;
    let reply = cookie.reply().map_err(|_| clipboard_failed())?;
    if reply.type_ == 0 {
        return Ok(Vec::new());
    }
    if reply.type_ != atoms.incr {
        let mut bytes = reply.value;
        bytes.truncate(limit_bytes);
        return Ok(bytes);
    }
    let mut bytes = Vec::new();
    let deadline = Instant::now() + CLIPBOARD_TIMEOUT;
    while bytes.len() < limit_bytes {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        if !wait_for_property_new_value(conn, window, atoms.property, remaining)? {
            break;
        }
        let cookie = conn
            .get_property(true, window, atoms.property, AtomEnum::ANY, 0, long_length)
            .map_err(|_| clipboard_failed())?;
        let reply = cookie.reply().map_err(|_| clipboard_failed())?;
        if reply.value.is_empty() {
            break;
        }
        let take = reply.value.len().min(limit_bytes - bytes.len());
        bytes.extend_from_slice(&reply.value[..take]);
    }
    Ok(bytes)
}

fn read_selection(
    conn: &RustConnection,
    window: Window,
    atoms: &ClipboardAtoms,
    owned: &Option<String>,
    limit: usize,
) -> Result<String, DriverError> {
    let owner = conn
        .get_selection_owner(atoms.clipboard)
        .map_err(|_| clipboard_failed())?
        .reply()
        .map_err(|_| clipboard_failed())?
        .owner;
    if owner == 0 {
        return Ok(String::new());
    }
    if owner == window {
        return Ok(truncate_chars(owned.clone().unwrap_or_default(), limit));
    }
    let targets = [atoms.utf8_string, atoms.string];
    let limit_bytes = limit.saturating_mul(4).saturating_add(16);
    for target in targets {
        let _ = conn.delete_property(window, atoms.property);
        conn.convert_selection(window, atoms.clipboard, target, atoms.property, 0u32)
            .map_err(|_| clipboard_failed())?;
        conn.flush().map_err(|_| clipboard_failed())?;
        let replied = wait_for_selection_notify(conn, window, owner, atoms, CLIPBOARD_TIMEOUT)?;
        if !replied {
            continue;
        }
        let mut bytes = read_property_bytes(conn, window, atoms, limit_bytes)?;
        while bytes.last() == Some(&0) {
            bytes.pop();
        }
        let text = if target == atoms.string {
            latin1_decode(&bytes)
        } else {
            String::from_utf8_lossy(&bytes).into_owned()
        };
        return Ok(truncate_chars(text, limit));
    }
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bgrx_format() -> PixelFormat {
        PixelFormat {
            bits_per_pixel: 32,
            scanline_pad: 32,
            red_mask: 0x00ff_0000,
            green_mask: 0x0000_ff00,
            blue_mask: 0x0000_00ff,
        }
    }

    #[test]
    fn converts_bgrx_32bpp_to_rgba() {
        let data = [0x33, 0x66, 0xcc, 0x00, 0x10, 0x20, 0x30, 0xff];
        let rgba = convert_pixels(&data, 2, 1, &bgrx_format(), ImageOrder::LSB_FIRST).unwrap();
        assert_eq!(rgba, vec![0xcc, 0x66, 0x33, 255, 0x30, 0x20, 0x10, 255]);
    }

    #[test]
    fn converts_24bpp_with_scanline_padding() {
        let format = PixelFormat {
            bits_per_pixel: 24,
            scanline_pad: 32,
            red_mask: 0xff0000,
            green_mask: 0x00ff00,
            blue_mask: 0x0000ff,
        };
        let data = [10, 20, 30, 40, 50, 60, 0, 0];
        let rgba = convert_pixels(&data, 2, 1, &format, ImageOrder::LSB_FIRST).unwrap();
        assert_eq!(rgba, vec![30, 20, 10, 255, 60, 50, 40, 255]);
    }

    #[test]
    fn converts_rgb565_16bpp() {
        let format = PixelFormat {
            bits_per_pixel: 16,
            scanline_pad: 16,
            red_mask: 0xf800,
            green_mask: 0x07e0,
            blue_mask: 0x001f,
        };
        let pixel: u16 = (31 << 11) | (63 << 5) | 31;
        let data = pixel.to_le_bytes();
        let rgba = convert_pixels(&data, 1, 1, &format, ImageOrder::LSB_FIRST).unwrap();
        assert_eq!(rgba, vec![255, 255, 255, 255]);
    }

    #[test]
    fn pixel_conversion_rejects_short_buffers() {
        assert!(convert_pixels(&[0u8; 3], 1, 1, &bgrx_format(), ImageOrder::LSB_FIRST).is_none());
    }

    #[test]
    fn latin1_round_trips_basic_text() {
        let encoded = latin1_encode("caf\u{00e9}?");
        assert_eq!(encoded, vec![b'c', b'a', b'f', 0xe9, b'?']);
        assert_eq!(latin1_decode(&encoded), "caf\u{00e9}?");
        assert_eq!(latin1_encode("\u{20ac}"), vec![b'?']);
    }

    #[test]
    fn keymap_lookup_prefers_unshifted_and_detects_shift() {
        let keymap = KeyMap {
            first_keycode: 38,
            keysyms_per_keycode: 2,
            keysyms: vec![
                b'a' as u32,
                b'A' as u32,
                b'1' as u32,
                b'!' as u32,
                0xff0d,
                0xff0d,
            ],
        };
        assert_eq!(keymap.lookup(b'a' as u32), Some((38, false)));
        assert_eq!(keymap.lookup(b'A' as u32), Some((38, true)));
        assert_eq!(keymap.lookup(b'1' as u32), Some((39, false)));
        assert_eq!(keymap.lookup(b'!' as u32), Some((39, true)));
        assert_eq!(keymap.lookup(0xff0d), Some((40, false)));
        assert_eq!(keymap.lookup(b'z' as u32), None);
    }

    #[test]
    fn spare_keycode_scan_skips_mapped_keycodes() {
        let keysyms = vec![b'a' as u32, b'A' as u32, 0, 0, 0xff0d, 0xff0d, 0, 0];
        let spares = x11_text_plan::available_spare_keycodes(8, 2, &keysyms);
        assert_eq!(spares, vec![9, 11]);
        assert_eq!(x11_text_plan::select_spare_keycode(&spares), Some(11));
        let full = vec![b'a' as u32, b'A' as u32, b'b' as u32, b'B' as u32];
        assert!(x11_text_plan::available_spare_keycodes(8, 2, &full).is_empty());
    }

    #[test]
    fn scroll_amounts_map_to_wheel_buttons() {
        let (h, v, clamped) = scroll_buttons(0, 3, false).unwrap();
        assert_eq!((h, v, clamped), (0, 3, false));
        assert_eq!(wheel_button(v), 5);
        let (_h, v, _) = scroll_buttons(0, -2, false).unwrap();
        assert_eq!(wheel_button(v), 4);
        let (h, v, clamped) = scroll_buttons(500, 0, true).unwrap();
        assert_eq!((h.abs(), v), (MAX_SCROLL_CLICKS, 0));
        assert!(clamped);
        assert_eq!(horizontal_wheel_button(h), 7);
        assert_eq!(horizontal_wheel_button(-h), 6);
    }
}
