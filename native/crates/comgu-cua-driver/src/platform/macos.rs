#![allow(unsafe_code)]

//! macOS backend for the owned CUA driver.
//!
//! Capability surface:
//! - Accessibility (`AXUIElement`): window listing from `AXWindows` bridged to
//!   `CGWindowID` through the `_AXUIElementGetWindow` system function, a
//!   bounded tree walk with `max_elements` / `max_depth` / wall-clock
//!   budgets, `AXPress` menu invocation, position/size and focus/raise
//!   window control.
//! - ScreenCaptureKit (`SCShareableContent` + `SCScreenshotManager`): exact
//!   window capture through a desktop-independent window filter (never a
//!   desktop fallback) and primary-display capture, normalized to RGBA
//!   through a CoreGraphics bitmap context. Captures are requested at point
//!   resolution so the driver's screenshot-to-desktop mapping matches the
//!   CoreGraphics/AX global point coordinate space.
//! - CoreGraphics (`CGEvent`): pointer, scroll, drag, Unicode keyboard and
//!   chord input posted through the HID event tap;
//!   `CGWarpMouseCursorPosition` / `CGEventGetLocation` for the pointer;
//!   `CGDisplay*` for display geometry and `CGWindowListCopyWindowInfo` for
//!   window bounds and z-order. Both use global display points (origin at
//!   the top-left of the main display, y downward), the same space as
//!   `AXPosition` / `AXSize` and `CGEvent` locations.
//! - AppKit: `NSPasteboard` for clipboard text, `NSWorkspace` /
//!   `NSRunningApplication` for application listing and activation.
//! - TCC gates fail closed with `ACCESSIBILITY_PERMISSION_DENIED` or
//!   `SCREEN_RECORDING_PERMISSION_DENIED`. The driver only calls preflight
//!   probes (`AXIsProcessTrusted`, `CGPreflightScreenCaptureAccess`); it
//!   never calls a prompt-requesting API and never automates an OS prompt.
//!
//! Background delivery is not available: CoreGraphics has no public
//! per-window message injection, so `delivery_mode:"background"` returns
//! `BACKGROUND_UNAVAILABLE` (`applied:false`).

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::AllocAnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyClass;
use objc2_app_kit::{
    NSApplicationActivationOptions, NSPasteboard, NSPasteboardTypeString, NSRunningApplication,
    NSWorkspace,
};
use objc2_application_services::{AXError, AXIsProcessTrusted, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect,
    CGSize, Type,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGDisplayBounds, CGDisplayPixelsHigh,
    CGDisplayPixelsWide, CGError, CGEvent, CGEventField, CGEventFlags, CGEventSource,
    CGEventSourceStateID, CGEventTapLocation, CGEventType, CGGetOnlineDisplayList, CGImage,
    CGImageAlphaInfo, CGImageByteOrderInfo, CGMainDisplayID, CGMouseButton, CGScrollEventUnit,
    CGWarpMouseCursorPosition, CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowBounds,
    kCGWindowIsOnscreen, kCGWindowLayer, kCGWindowNumber, kCGWindowOwnerName, kCGWindowOwnerPID,
};
use objc2_foundation::{NSArray, NSError, NSString};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
    SCWindow,
};
use serde_json::{Value, json};

use super::{
    AppInfo, CaptureRequest, CaptureResponse, ClipboardRequest, ClipboardResponse, CursorPosition,
    DesktopState, ElementInfo, FrameRequest, InputBatch, Platform, RawCapture, ScreenSize,
    WindowInfo, WindowState, WindowStateQuery, WindowsRequest, WindowsResponse,
};
use crate::DriverError;
use crate::payload::{
    Button, ClickPosition, ClickRequest, DeliveryMode, DragRequest, HotkeyRequest,
    InvokeMenuRequest, MoveCursorRequest, PressKeyRequest, ScrollRequest, SetWindowFrameRequest,
    Target, TypeTextRequest,
};

const MAX_CAPTURE_PIXELS: i64 = 64_000_000;
const MAX_WINDOWS: usize = 512;
const MAX_APPS: usize = 512;
const MAX_ELEMENTS_VISITED_FACTOR: u32 = 4;
const MAX_ELEMENTS_VISITED_CAP: u32 = 4_000;
const MAX_LABEL_CHARS: usize = 512;
const MAX_VALUE_CHARS: usize = 512;
const MAX_TITLE_CHARS: usize = 512;
const MAX_ID_CHARS: usize = 256;
const MAX_ACTION_CHARS: usize = 64;
const MAX_ACTIONS: usize = 32;
const MAX_CGWINDOW_ROWS: usize = 4096;
const MAX_SCK_WINDOWS: usize = 2048;
const MAX_SCK_DISPLAYS: usize = 16;
const MAX_DISPLAYS: usize = 32;
const AX_MESSAGING_TIMEOUT_SECONDS: f32 = 2.0;
const SCK_TIMEOUT: Duration = Duration::from_secs(10);
const SCK_POLL: Duration = Duration::from_millis(20);
const FOCUS_CONFIRM_TIMEOUT: Duration = Duration::from_millis(250);
const FOCUS_POLL: Duration = Duration::from_millis(10);
const KEYCODE_RETURN: u16 = 36;

const KEY_CONTROL: u16 = 59;
const KEY_OPTION: u16 = 58;
const KEY_SHIFT: u16 = 56;
const KEY_COMMAND: u16 = 55;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn _AXUIElementGetWindow(element: *const AXUIElement, window_id: *mut u32) -> AXError;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
}

#[derive(Default)]
pub struct MacosPlatform;

impl MacosPlatform {
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

fn rejected(code: &'static str, message: &str) -> DriverError {
    DriverError::rejected(code, message)
}

fn applied_error(code: &'static str, message: &str) -> DriverError {
    DriverError::applied(code, message)
}

fn truncate_chars(text: String, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text;
    }
    text.chars().take(limit).collect()
}

// ---------------------------------------------------------------------------
// TCC permission preflight (never prompts)
// ---------------------------------------------------------------------------

fn accessibility_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

fn ensure_accessibility() -> Result<(), DriverError> {
    if accessibility_trusted() {
        Ok(())
    } else {
        Err(rejected(
            "ACCESSIBILITY_PERMISSION_DENIED",
            "Accessibility permission is not granted for this process",
        ))
    }
}

fn screen_recording_granted() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

fn ensure_screen_recording() -> Result<(), DriverError> {
    if screen_recording_granted() {
        Ok(())
    } else {
        Err(rejected(
            "SCREEN_RECORDING_PERMISSION_DENIED",
            "Screen Recording permission is not granted for this process",
        ))
    }
}

// ---------------------------------------------------------------------------
// CoreFoundation helpers
// ---------------------------------------------------------------------------

fn cf_retain<T: Type>(raw: *const c_void) -> Option<CFRetained<T>> {
    let ptr = NonNull::new(raw as *mut T)?;
    Some(unsafe { CFRetained::retain(ptr) })
}

fn cf_downcast_string(value: &CFType) -> Option<String> {
    value.downcast_ref::<CFString>().map(ToString::to_string)
}

fn cf_downcast_bool(value: &CFType) -> Option<bool> {
    value.downcast_ref::<CFBoolean>().map(CFBoolean::as_bool)
}

fn cf_downcast_number(value: &CFType) -> Option<i64> {
    value.downcast_ref::<CFNumber>().and_then(CFNumber::as_i64)
}

fn cf_array_count(array: &CFArray) -> usize {
    array.count().max(0) as usize
}

fn cf_dict_get(dict: &CFDictionary, key: &CFString) -> Option<CFRetained<CFType>> {
    let mut raw: *const c_void = std::ptr::null();
    let found = unsafe {
        dict.value_if_present(
            key as *const CFString as *const c_void,
            &mut raw as *mut *const c_void,
        )
    };
    if !found || raw.is_null() {
        return None;
    }
    let ptr = NonNull::new(raw as *mut CFType)?;
    Some(unsafe { CFRetained::retain(ptr) })
}

fn cg_rect(x: f64, y: f64, width: f64, height: f64) -> CGRect {
    CGRect {
        origin: CGPoint { x, y },
        size: CGSize { width, height },
    }
}

fn empty_rect() -> CGRect {
    cg_rect(0.0, 0.0, 0.0, 0.0)
}

// ---------------------------------------------------------------------------
// AX attribute helpers
// ---------------------------------------------------------------------------

fn ax_copy_attribute(element: &AXUIElement, attribute: &'static str) -> Option<CFRetained<CFType>> {
    let name = CFString::from_static_str(attribute);
    let mut raw: *const CFType = std::ptr::null();
    let error = unsafe { element.copy_attribute_value(&name, NonNull::from(&mut raw)) };
    if error != AXError::Success {
        return None;
    }
    let ptr = NonNull::new(raw as *mut CFType)?;
    Some(unsafe { CFRetained::from_raw(ptr) })
}

fn ax_string(element: &AXUIElement, attribute: &'static str) -> Option<String> {
    ax_copy_attribute(element, attribute).and_then(|value| cf_downcast_string(&value))
}

fn ax_bool(element: &AXUIElement, attribute: &'static str) -> Option<bool> {
    ax_copy_attribute(element, attribute).and_then(|value| cf_downcast_bool(&value))
}

fn ax_point(element: &AXUIElement) -> Option<CGPoint> {
    let value = ax_copy_attribute(element, "AXPosition")?;
    let ax_value = value.downcast_ref::<AXValue>()?;
    if unsafe { ax_value.r#type() } != AXValueType::CGPoint {
        return None;
    }
    let mut point = CGPoint { x: 0.0, y: 0.0 };
    let decoded = unsafe {
        ax_value.value(
            AXValueType::CGPoint,
            NonNull::from(&mut point).cast::<c_void>(),
        )
    };
    if decoded { Some(point) } else { None }
}

fn ax_size(element: &AXUIElement) -> Option<CGSize> {
    let value = ax_copy_attribute(element, "AXSize")?;
    let ax_value = value.downcast_ref::<AXValue>()?;
    if unsafe { ax_value.r#type() } != AXValueType::CGSize {
        return None;
    }
    let mut size = CGSize {
        width: 0.0,
        height: 0.0,
    };
    let decoded = unsafe {
        ax_value.value(
            AXValueType::CGSize,
            NonNull::from(&mut size).cast::<c_void>(),
        )
    };
    if decoded { Some(size) } else { None }
}

fn ax_frame(element: &AXUIElement) -> Option<(f64, f64, f64, f64)> {
    let point = ax_point(element)?;
    let size = ax_size(element)?;
    crate::geometry::finite_ax_frame(point.x, point.y, size.width, size.height)
}

fn ax_value_text(element: &AXUIElement) -> Option<String> {
    let value = ax_copy_attribute(element, "AXValue")?;
    if let Some(text) = cf_downcast_string(&value) {
        return if text.is_empty() { None } else { Some(text) };
    }
    if let Some(number) = cf_downcast_number(&value) {
        return Some(number.to_string());
    }
    if let Some(flag) = cf_downcast_bool(&value) {
        return Some(flag.to_string());
    }
    None
}

fn ax_children(element: &AXUIElement) -> Vec<CFRetained<AXUIElement>> {
    let mut children = Vec::new();
    let Some(value) = ax_copy_attribute(element, "AXChildren") else {
        return children;
    };
    let Some(array) = value.downcast_ref::<CFArray>() else {
        return children;
    };
    let count = cf_array_count(array).min(MAX_ELEMENTS_VISITED_CAP as usize);
    for index in 0..count {
        let raw = unsafe { array.value_at_index(index as isize) };
        if let Some(child) = cf_retain::<AXUIElement>(raw) {
            children.push(child);
        }
    }
    children
}

fn ax_actions(element: &AXUIElement) -> Option<Vec<String>> {
    let value = ax_copy_attribute(element, "AXActions")?;
    let array = value.downcast_ref::<CFArray>()?;
    let count = cf_array_count(array).min(MAX_ACTIONS);
    let mut actions = Vec::new();
    for index in 0..count {
        let raw = unsafe { array.value_at_index(index as isize) };
        if let Some(name) = cf_retain::<CFString>(raw) {
            let text = name.to_string();
            if !text.is_empty() {
                actions.push(truncate_chars(text, MAX_ACTION_CHARS));
            }
        }
    }
    if actions.is_empty() {
        None
    } else {
        Some(actions)
    }
}

fn ax_window_id(element: &AXUIElement) -> Option<u32> {
    let mut window_id: u32 = 0;
    let error = unsafe { _AXUIElementGetWindow(element as *const AXUIElement, &mut window_id) };
    if error == AXError::Success && window_id != 0 {
        Some(window_id)
    } else {
        None
    }
}

fn ax_application(pid: u32) -> CFRetained<AXUIElement> {
    let application = unsafe { AXUIElement::new_application(pid as i32) };
    let _ = unsafe { application.set_messaging_timeout(AX_MESSAGING_TIMEOUT_SECONDS) };
    application
}

fn ax_set_messaging_timeout(element: &AXUIElement, timeout_ms: u32) {
    let seconds = (timeout_ms as f32 / 1000.0).clamp(0.25, 5.0);
    let _ = unsafe { element.set_messaging_timeout(seconds) };
}

fn ax_role_name(role: &str) -> &'static str {
    match role {
        "AXApplication" => "application",
        "AXWindow" => "window",
        "AXSheet" | "AXDialog" => "dialog",
        "AXButton" => "button",
        "AXCheckBox" => "checkbox",
        "AXRadioButton" => "radio",
        "AXTextField" | "AXTextArea" => "edit",
        "AXSecureTextField" => "password",
        "AXStaticText" => "text",
        "AXHeading" => "heading",
        "AXImage" => "graphic",
        "AXMenuBar" => "menubar",
        "AXMenuBarItem" => "menuitem",
        "AXMenu" => "menu",
        "AXMenuItem" => "menuitem",
        "AXPopUpButton" | "AXComboBox" | "AXMenuButton" => "combobox",
        "AXSlider" => "slider",
        "AXIncrementor" => "spinbutton",
        "AXProgressIndicator" => "progressbar",
        "AXScrollBar" => "scrollbar",
        "AXScrollArea" | "AXSplitGroup" | "AXLayoutArea" => "pane",
        "AXOutline" => "outline",
        "AXRow" => "row",
        "AXColumn" => "column",
        "AXCell" => "cell",
        "AXTable" => "table",
        "AXLink" => "link",
        "AXList" => "list",
        "AXTabGroup" => "tabgroup",
        "AXRadioGroup" | "AXGroup" => "group",
        "AXToolbar" => "toolbar",
        "AXWebArea" => "document",
        "AXDisclosureTriangle" | "AXColorWell" => "button",
        _ => "unknown",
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

fn ax_walk(
    root: &CFRetained<AXUIElement>,
    query: &str,
    max_elements: u32,
    max_depth: u32,
    timeout_ms: u32,
    cancel: &AtomicBool,
) -> Result<(Vec<ElementInfo>, bool, Option<&'static str>), DriverError> {
    ax_set_messaging_timeout(root, timeout_ms);
    let mut budget = WalkBudget::new(max_elements, max_depth, timeout_ms);
    let mut elements: Vec<ElementInfo> = Vec::new();
    let mut stack: Vec<(CFRetained<AXUIElement>, u32, Option<u64>)> = vec![(root.clone(), 0, None)];
    while let Some((element, depth, parent_index)) = stack.pop() {
        if budget.exhausted(cancel) {
            break;
        }
        if elements.len() as u32 >= budget.max_elements {
            budget.stop("max_elements");
            break;
        }
        budget.visited += 1;
        let raw_role = ax_string(&element, "AXRole").unwrap_or_default();
        let role = ax_role_name(&raw_role);
        let is_password = raw_role == "AXSecureTextField";
        let label = ax_string(&element, "AXTitle")
            .filter(|text| !text.is_empty())
            .or_else(|| ax_string(&element, "AXDescription").filter(|text| !text.is_empty()))
            .map(|text| truncate_chars(text, MAX_LABEL_CHARS));
        let automation_id = ax_string(&element, "AXIdentifier")
            .filter(|text| !text.is_empty())
            .map(|text| truncate_chars(text, MAX_ID_CHARS));
        let value = if is_password {
            None
        } else {
            ax_value_text(&element).map(|text| truncate_chars(text, MAX_VALUE_CHARS))
        };
        let enabled = ax_bool(&element, "AXEnabled");
        let selected = ax_bool(&element, "AXSelected");
        let frame = ax_frame(&element);
        let actions = if role == "unknown" {
            None
        } else {
            ax_actions(&element)
        };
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
                selected,
                is_password: if is_password { Some(true) } else { None },
                actions,
                parent_index,
                frame,
            });
        }
        if depth < budget.max_depth {
            let child_parent = index.or(parent_index);
            let children = ax_children(&element);
            for child in children.into_iter().rev() {
                stack.push((child, depth + 1, child_parent));
            }
        } else if !ax_children(&element).is_empty() {
            budget.stop("max_depth");
        }
    }
    if cancel.load(Ordering::SeqCst) {
        return Err(DriverError::cancelled());
    }
    Ok((elements, budget.truncated, budget.truncation_reason))
}

// ---------------------------------------------------------------------------
// Application and window discovery
// ---------------------------------------------------------------------------

struct RunningApp {
    pid: u32,
    name: String,
    active: bool,
    launch_path: Option<String>,
}

fn running_apps() -> Vec<RunningApp> {
    let workspace = NSWorkspace::sharedWorkspace();
    let apps = workspace.runningApplications();
    let count = apps.count().min(MAX_APPS);
    let mut result = Vec::with_capacity(count);
    for index in 0..count {
        let app = apps.objectAtIndex(index);
        if app.isTerminated() {
            continue;
        }
        let pid = app.processIdentifier();
        if pid <= 0 {
            continue;
        }
        let name = app
            .localizedName()
            .map(|name| name.to_string())
            .or_else(|| app.bundleIdentifier().map(|name| name.to_string()))
            .unwrap_or_default();
        let launch_path = app
            .bundleURL()
            .and_then(|url| url.path())
            .map(|path| path.to_string());
        result.push(RunningApp {
            pid: pid as u32,
            name,
            active: app.isActive(),
            launch_path,
        });
    }
    result
}

fn frontmost_pid() -> Option<u32> {
    let workspace = NSWorkspace::sharedWorkspace();
    let app = workspace.frontmostApplication()?;
    let pid = app.processIdentifier();
    if pid > 0 { Some(pid as u32) } else { None }
}

fn activate_app(pid: u32) -> bool {
    let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid as i32)
    else {
        return false;
    };
    app.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows)
}

fn app_name_for_pid(pid: u32) -> String {
    if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid as i32) {
        if let Some(name) = app.localizedName() {
            return name.to_string();
        }
        if let Some(bundle) = app.bundleIdentifier() {
            return bundle.to_string();
        }
    }
    String::new()
}

#[derive(Clone, Debug)]
struct CgWindow {
    id: u32,
    pid: u32,
    layer: i64,
    bounds: CGRect,
    on_screen: bool,
    owner_name: String,
}

fn cg_window_list() -> Vec<CgWindow> {
    let Some(array) = CGWindowListCopyWindowInfo(CGWindowListOption::OptionAll, 0) else {
        return Vec::new();
    };
    let keys = unsafe {
        (
            kCGWindowNumber,
            kCGWindowOwnerPID,
            kCGWindowLayer,
            kCGWindowBounds,
            kCGWindowIsOnscreen,
            kCGWindowOwnerName,
        )
    };
    let count = cf_array_count(&array).min(MAX_CGWINDOW_ROWS);
    let mut windows = Vec::with_capacity(count);
    for index in 0..count {
        let raw = unsafe { array.value_at_index(index as isize) };
        let Some(ptr) = NonNull::new(raw as *mut CFDictionary) else {
            continue;
        };
        let dict: &CFDictionary = unsafe { ptr.as_ref() };
        let Some(number) = cf_dict_get(dict, keys.0).and_then(|value| cf_downcast_number(&value))
        else {
            continue;
        };
        if number <= 0 || number > i64::from(u32::MAX) {
            continue;
        }
        let pid = cf_dict_get(dict, keys.1)
            .and_then(|value| cf_downcast_number(&value))
            .unwrap_or(0)
            .clamp(0, i64::from(u32::MAX)) as u32;
        let layer = cf_dict_get(dict, keys.2)
            .and_then(|value| cf_downcast_number(&value))
            .unwrap_or(0);
        let bounds = cf_dict_get(dict, keys.3)
            .and_then(|value| {
                let bounds = value.downcast_ref::<CFDictionary>()?;
                let mut rect = empty_rect();
                let ok = unsafe {
                    objc2_core_graphics::CGRectMakeWithDictionaryRepresentation(
                        Some(bounds),
                        &mut rect as *mut CGRect,
                    )
                };
                if ok { Some(rect) } else { None }
            })
            .unwrap_or_else(empty_rect);
        let on_screen = cf_dict_get(dict, keys.4)
            .and_then(|value| cf_downcast_bool(&value))
            .unwrap_or(false);
        let owner_name = cf_dict_get(dict, keys.5)
            .and_then(|value| cf_downcast_string(&value))
            .unwrap_or_default();
        windows.push(CgWindow {
            id: number as u32,
            pid,
            layer,
            bounds,
            on_screen,
            owner_name,
        });
    }
    windows
}

fn cg_window_by_id(window_id: u32) -> Option<CgWindow> {
    cg_window_list()
        .into_iter()
        .find(|window| window.id == window_id)
}

fn frontmost_cg_window_id() -> Option<u64> {
    cg_window_list()
        .into_iter()
        .find(|window| window.layer == 0 && window.on_screen)
        .map(|window| u64::from(window.id))
}

struct AxWindow {
    element: CFRetained<AXUIElement>,
    pid: u32,
    window_id: u64,
    title: String,
    frame: (f64, f64, f64, f64),
    minimized: bool,
    subrole: Option<String>,
}

fn ax_app_windows(pid: u32) -> Vec<AxWindow> {
    let application = ax_application(pid);
    let mut windows = Vec::new();
    let Some(value) = ax_copy_attribute(&application, "AXWindows") else {
        return windows;
    };
    let Some(array) = value.downcast_ref::<CFArray>() else {
        return windows;
    };
    let count = cf_array_count(array).min(MAX_WINDOWS);
    for index in 0..count {
        let raw = unsafe { array.value_at_index(index as isize) };
        let Some(element) = cf_retain::<AXUIElement>(raw) else {
            continue;
        };
        let Some(window_id) = ax_window_id(&element) else {
            continue;
        };
        let title = ax_string(&element, "AXTitle").unwrap_or_default();
        let frame = ax_frame(&element).unwrap_or((0.0, 0.0, 0.0, 0.0));
        let minimized = ax_bool(&element, "AXMinimized").unwrap_or(false);
        let subrole = ax_string(&element, "AXSubrole");
        windows.push(AxWindow {
            element,
            pid,
            window_id: u64::from(window_id),
            title: truncate_chars(title, MAX_TITLE_CHARS),
            frame,
            minimized,
            subrole,
        });
    }
    windows
}

fn candidate_window_pids(cg_windows: &[CgWindow]) -> Vec<u32> {
    let mut pids: Vec<u32> = Vec::new();
    for window in cg_windows {
        if window.pid != 0 && !pids.contains(&window.pid) {
            pids.push(window.pid);
        }
    }
    for app in running_apps() {
        if !pids.contains(&app.pid) {
            pids.push(app.pid);
        }
    }
    pids.truncate(MAX_APPS);
    pids
}

fn ax_focused_window_id(pid: u32) -> Option<u64> {
    let application = ax_application(pid);
    let value = ax_copy_attribute(&application, "AXFocusedWindow")?;
    let element = value.downcast_ref::<AXUIElement>()?;
    ax_window_id(element).map(u64::from)
}

fn effective_frame(window: &AxWindow, cg: Option<&CgWindow>) -> (f64, f64, f64, f64) {
    if window.frame.2 > 0.0 && window.frame.3 > 0.0 {
        return window.frame;
    }
    if let Some(cg) = cg
        && cg.bounds.size.width > 0.0
        && cg.bounds.size.height > 0.0
    {
        return (
            cg.bounds.origin.x,
            cg.bounds.origin.y,
            cg.bounds.size.width,
            cg.bounds.size.height,
        );
    }
    window.frame
}

fn rect_intersects(rect: (f64, f64, f64, f64), desktop: (i32, i32, i32, i32)) -> bool {
    let (x, y, width, height) = rect;
    let (vx, vy, vw, vh) = desktop;
    let min_x = f64::from(vx);
    let min_y = f64::from(vy);
    let max_x = min_x + f64::from(vw);
    let max_y = min_y + f64::from(vh);
    x < max_x && y < max_y && x + width > min_x && y + height > min_y
}

fn find_ax_window(window_id: u64, pid_filter: Option<u32>) -> Result<AxWindow, DriverError> {
    ensure_accessibility()?;
    let cg = u32::try_from(window_id).ok().and_then(cg_window_by_id);
    if let Some(filter) = pid_filter
        && let Some(cg) = &cg
        && cg.pid != filter
    {
        return Err(rejected(
            "WINDOW_NOT_FOUND",
            "the window does not belong to the requested process",
        ));
    }
    let candidate_pids = if let Some(filter) = pid_filter {
        vec![filter]
    } else if let Some(cg) = &cg {
        vec![cg.pid]
    } else {
        let cg_windows = cg_window_list();
        candidate_window_pids(&cg_windows)
    };
    for pid in candidate_pids {
        for mut window in ax_app_windows(pid) {
            if window.window_id == window_id {
                if (window.frame.2 <= 0.0 || window.frame.3 <= 0.0)
                    && let Some(cg) = &cg
                    && cg.bounds.size.width > 0.0
                    && cg.bounds.size.height > 0.0
                {
                    window.frame = (
                        cg.bounds.origin.x,
                        cg.bounds.origin.y,
                        cg.bounds.size.width,
                        cg.bounds.size.height,
                    );
                }
                return Ok(window);
            }
        }
    }
    Err(rejected(
        "WINDOW_NOT_FOUND",
        "no window with that id is open",
    ))
}

fn list_windows_impl(
    pid_filter: Option<u32>,
    on_screen_only: bool,
) -> Result<Vec<WindowInfo>, DriverError> {
    ensure_accessibility()?;
    let cg_windows = cg_window_list();
    let ax_windows = if let Some(pid) = pid_filter {
        ax_app_windows(pid)
    } else {
        let mut collected: Vec<AxWindow> = Vec::new();
        for pid in candidate_window_pids(&cg_windows) {
            for window in ax_app_windows(pid) {
                if !collected
                    .iter()
                    .any(|existing| existing.window_id == window.window_id)
                {
                    collected.push(window);
                }
            }
        }
        collected
    };
    let foreground_pid = frontmost_pid();
    let focused_id = foreground_pid.and_then(ax_focused_window_id);
    let foreground_id = focused_id.or_else(frontmost_cg_window_id);
    let (vx, vy, vw, vh) = virtual_desktop_bounds();
    let mut names: HashMap<u32, String> = HashMap::new();
    let mut result: Vec<WindowInfo> = Vec::new();
    let mut matched = vec![false; ax_windows.len()];
    let mut z_counter: i64 = 0;
    for cg in &cg_windows {
        if result.len() >= MAX_WINDOWS {
            break;
        }
        let Some(position) = ax_windows
            .iter()
            .position(|window| window.window_id == u64::from(cg.id))
        else {
            continue;
        };
        if matched[position] {
            continue;
        }
        matched[position] = true;
        let window = &ax_windows[position];
        let (x, y, width, height) = effective_frame(window, Some(cg));
        let intersects = rect_intersects((x, y, width, height), (vx, vy, vw, vh));
        let is_on_screen = !window.minimized && (cg.on_screen || intersects);
        if on_screen_only && !is_on_screen {
            continue;
        }
        let app_name = names
            .entry(window.pid)
            .or_insert_with(|| {
                let name = app_name_for_pid(window.pid);
                if name.is_empty() {
                    cg.owner_name.clone()
                } else {
                    name
                }
            })
            .clone();
        let z_index = z_counter;
        z_counter -= 1;
        result.push(WindowInfo {
            window_id: window.window_id,
            pid: Some(window.pid),
            app_name,
            title: window.title.clone(),
            class: window.subrole.clone().unwrap_or_default(),
            x,
            y,
            width,
            height,
            is_on_screen,
            minimized: window.minimized,
            foreground: foreground_id == Some(window.window_id),
            z_index,
        });
    }
    for (position, window) in ax_windows.iter().enumerate() {
        if matched[position] || result.len() >= MAX_WINDOWS {
            continue;
        }
        let (x, y, width, height) = window.frame;
        if width <= 0.0 || height <= 0.0 {
            continue;
        }
        let is_on_screen =
            !window.minimized && rect_intersects((x, y, width, height), (vx, vy, vw, vh));
        if on_screen_only && !is_on_screen {
            continue;
        }
        let app_name = names
            .entry(window.pid)
            .or_insert_with(|| app_name_for_pid(window.pid))
            .clone();
        let z_index = z_counter;
        z_counter -= 1;
        result.push(WindowInfo {
            window_id: window.window_id,
            pid: Some(window.pid),
            app_name,
            title: window.title.clone(),
            class: window.subrole.clone().unwrap_or_default(),
            x,
            y,
            width,
            height,
            is_on_screen,
            minimized: window.minimized,
            foreground: foreground_id == Some(window.window_id),
            z_index,
        });
    }
    Ok(result)
}

fn list_apps_impl() -> Result<Vec<AppInfo>, DriverError> {
    let frontmost = frontmost_pid();
    let mut apps: Vec<AppInfo> = running_apps()
        .into_iter()
        .map(|app| AppInfo {
            pid: app.pid,
            name: app.name,
            running: true,
            active: app.active || frontmost == Some(app.pid),
            launch_path: app.launch_path,
        })
        .collect();
    apps.sort_by(|left, right| {
        left.name
            .to_ascii_lowercase()
            .cmp(&right.name.to_ascii_lowercase())
            .then(left.pid.cmp(&right.pid))
    });
    apps.truncate(MAX_APPS);
    Ok(apps)
}

// ---------------------------------------------------------------------------
// Display geometry (global display points, top-left origin)
// ---------------------------------------------------------------------------

fn online_displays() -> Vec<u32> {
    let mut count: u32 = 0;
    let error = unsafe { CGGetOnlineDisplayList(0, std::ptr::null_mut(), &mut count) };
    if error != CGError::Success || count == 0 {
        return vec![CGMainDisplayID()];
    }
    let capacity = (count as usize).min(MAX_DISPLAYS);
    let mut displays = vec![0u32; capacity];
    let mut actual: u32 = 0;
    let error =
        unsafe { CGGetOnlineDisplayList(capacity as u32, displays.as_mut_ptr(), &mut actual) };
    if error != CGError::Success {
        return vec![CGMainDisplayID()];
    }
    displays.truncate((actual as usize).min(capacity));
    if displays.is_empty() {
        displays.push(CGMainDisplayID());
    }
    displays
}

fn virtual_desktop_bounds() -> (i32, i32, i32, i32) {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for display in online_displays() {
        let bounds = CGDisplayBounds(display);
        if bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
            continue;
        }
        min_x = min_x.min(bounds.origin.x);
        min_y = min_y.min(bounds.origin.y);
        max_x = max_x.max(bounds.origin.x + bounds.size.width);
        max_y = max_y.max(bounds.origin.y + bounds.size.height);
    }
    if !min_x.is_finite() || !min_y.is_finite() || max_x <= min_x || max_y <= min_y {
        return (0, 0, 1, 1);
    }
    (
        min_x.round() as i32,
        min_y.round() as i32,
        (max_x - min_x).round().max(1.0) as i32,
        (max_y - min_y).round().max(1.0) as i32,
    )
}

fn primary_display_metrics() -> Result<(u32, CGRect, f64), DriverError> {
    let display = CGMainDisplayID();
    let bounds = CGDisplayBounds(display);
    if bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
        return Err(rejected("DISPLAY_UNAVAILABLE", "no display is available"));
    }
    let pixels_wide = CGDisplayPixelsWide(display).max(1) as f64;
    let pixels_high = CGDisplayPixelsHigh(display).max(1) as f64;
    let scale_x = pixels_wide / bounds.size.width;
    let scale_y = pixels_high / bounds.size.height;
    let scale = if scale_x >= 1.0 && scale_x.is_finite() {
        scale_x
    } else if scale_y >= 1.0 && scale_y.is_finite() {
        scale_y
    } else {
        1.0
    };
    Ok((display, bounds, scale.clamp(1.0, 8.0)))
}

fn ensure_point_on_desktop(x: f64, y: f64) -> Result<(), DriverError> {
    if !x.is_finite() || !y.is_finite() {
        return Err(rejected(
            "INVALID_ARGUMENT",
            "point is outside the virtual desktop",
        ));
    }
    let (vx, vy, vw, vh) = virtual_desktop_bounds();
    let min_x = f64::from(vx);
    let min_y = f64::from(vy);
    let max_x = min_x + f64::from(vw);
    let max_y = min_y + f64::from(vh);
    if x < min_x || y < min_y || x >= max_x || y >= max_y {
        return Err(rejected(
            "INVALID_ARGUMENT",
            "point is outside the virtual desktop",
        ));
    }
    Ok(())
}

fn resolve_cg_window(window_id: u64, pid: Option<u32>) -> Result<CgWindow, DriverError> {
    let id = u32::try_from(window_id)
        .map_err(|_| rejected("WINDOW_NOT_FOUND", "no window with that id is open"))?;
    let window = cg_window_by_id(id)
        .ok_or_else(|| rejected("WINDOW_NOT_FOUND", "no window with that id is open"))?;
    if let Some(expected) = pid
        && window.pid != expected
    {
        return Err(rejected(
            "WINDOW_NOT_FOUND",
            "the window does not belong to the requested process",
        ));
    }
    Ok(window)
}

fn desktop_point_for(target: &Target, x: f64, y: f64) -> Result<(f64, f64), DriverError> {
    match target {
        Target::Desktop => Ok((x, y)),
        Target::Window { window_id, pid } => {
            let window = resolve_cg_window(*window_id, *pid)?;
            Ok((window.bounds.origin.x + x, window.bounds.origin.y + y))
        }
    }
}

fn focused_window_matches(window_id: u64, pid: u32) -> bool {
    let front = frontmost_pid();
    if front != Some(pid) {
        return false;
    }
    ax_focused_window_id(pid)
        .map(|focused| focused == window_id)
        .unwrap_or_else(|| frontmost_cg_window_id() == Some(window_id))
}

// ---------------------------------------------------------------------------
// CoreGraphics input
// ---------------------------------------------------------------------------

fn input_source() -> Result<CFRetained<CGEventSource>, DriverError> {
    CGEventSource::new(CGEventSourceStateID::HIDSystemState).ok_or_else(|| {
        rejected(
            "INPUT_FAILED",
            "could not create a CoreGraphics event source",
        )
    })
}

fn cursor_position() -> Option<(f64, f64)> {
    let event = CGEvent::new(None)?;
    let point = CGEvent::location(Some(&event));
    Some((point.x, point.y))
}

fn warp_pointer(x: f64, y: f64) -> Result<(), DriverError> {
    let error = CGWarpMouseCursorPosition(CGPoint { x, y });
    if error == CGError::Success {
        Ok(())
    } else {
        Err(rejected("INPUT_FAILED", "could not move the cursor"))
    }
}

fn post_mouse_event(
    source: &CGEventSource,
    event_type: CGEventType,
    x: f64,
    y: f64,
    button: CGMouseButton,
    click_state: i64,
    flags: CGEventFlags,
) -> Result<(), DriverError> {
    let event = CGEvent::new_mouse_event(Some(source), event_type, CGPoint { x, y }, button)
        .ok_or_else(|| rejected("INPUT_FAILED", "could not create a mouse event"))?;
    CGEvent::set_flags(Some(&event), flags);
    if click_state > 0 {
        CGEvent::set_integer_value_field(
            Some(&event),
            CGEventField::MouseEventClickState,
            click_state,
        );
    }
    CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    Ok(())
}

fn move_pointer(source: &CGEventSource, x: f64, y: f64) -> Result<(), DriverError> {
    warp_pointer(x, y)?;
    post_mouse_event(
        source,
        CGEventType::MouseMoved,
        x,
        y,
        CGMouseButton::Left,
        0,
        CGEventFlags::empty(),
    )
}

fn button_events(button: Button) -> (CGEventType, CGEventType, CGEventType, CGMouseButton) {
    match button {
        Button::Left => (
            CGEventType::LeftMouseDown,
            CGEventType::LeftMouseUp,
            CGEventType::LeftMouseDragged,
            CGMouseButton::Left,
        ),
        Button::Right => (
            CGEventType::RightMouseDown,
            CGEventType::RightMouseUp,
            CGEventType::RightMouseDragged,
            CGMouseButton::Right,
        ),
        Button::Middle => (
            CGEventType::OtherMouseDown,
            CGEventType::OtherMouseUp,
            CGEventType::OtherMouseDragged,
            CGMouseButton::Center,
        ),
    }
}

fn modifier_flag(name: &str) -> Option<CGEventFlags> {
    match name.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Some(CGEventFlags::MaskControl),
        "alt" => Some(CGEventFlags::MaskAlternate),
        "shift" => Some(CGEventFlags::MaskShift),
        "win" | "super" | "cmd" | "command" => Some(CGEventFlags::MaskCommand),
        _ => None,
    }
}

fn modifier_flags(modifiers: &[String]) -> Result<CGEventFlags, DriverError> {
    let mut flags = CGEventFlags::empty();
    for modifier in modifiers {
        let flag = modifier_flag(modifier)
            .ok_or_else(|| rejected("INVALID_ARGUMENT", "unknown modifier"))?;
        flags |= flag;
    }
    Ok(flags)
}

fn char_keycode(ch: char) -> Option<(u16, bool)> {
    let lower = ch.to_ascii_lowercase();
    if ch.is_ascii_lowercase() {
        return letter_keycode(lower).map(|keycode| (keycode, false));
    }
    if ch.is_ascii_uppercase() {
        return letter_keycode(lower).map(|keycode| (keycode, true));
    }
    let digit = match ch {
        '1' => 18,
        '2' => 19,
        '3' => 20,
        '4' => 21,
        '5' => 23,
        '6' => 22,
        '7' => 26,
        '8' => 28,
        '9' => 25,
        '0' => 29,
        _ => {
            let unshifted = match ch {
                '-' => 27,
                '=' => 24,
                '[' => 33,
                ']' => 30,
                '\\' => 42,
                ';' => 41,
                '\'' => 39,
                ',' => 43,
                '.' => 47,
                '/' => 44,
                '`' => 50,
                ' ' => 49,
                _ => {
                    let shifted = match ch {
                        '!' => 18,
                        '@' => 19,
                        '#' => 20,
                        '$' => 21,
                        '%' => 23,
                        '^' => 22,
                        '&' => 26,
                        '*' => 28,
                        '(' => 25,
                        ')' => 29,
                        '_' => 27,
                        '+' => 24,
                        '{' => 33,
                        '}' => 30,
                        '|' => 42,
                        ':' => 41,
                        '"' => 39,
                        '<' => 43,
                        '>' => 47,
                        '?' => 44,
                        '~' => 50,
                        _ => return None,
                    };
                    return Some((shifted, true));
                }
            };
            return Some((unshifted, false));
        }
    };
    Some((digit, false))
}

fn letter_keycode(lower: char) -> Option<u16> {
    let keycode = match lower {
        'a' => 0,
        's' => 1,
        'd' => 2,
        'f' => 3,
        'h' => 4,
        'g' => 5,
        'z' => 6,
        'x' => 7,
        'c' => 8,
        'v' => 9,
        'b' => 11,
        'q' => 12,
        'w' => 13,
        'e' => 14,
        'r' => 15,
        'y' => 16,
        't' => 17,
        'o' => 31,
        'u' => 32,
        'i' => 34,
        'p' => 35,
        'l' => 37,
        'j' => 38,
        'k' => 40,
        'n' => 45,
        'm' => 46,
        _ => return None,
    };
    Some(keycode)
}

fn keycode_for_name(name: &str) -> Option<(u16, bool)> {
    let lower = name.to_ascii_lowercase();
    let keycode = match lower.as_str() {
        "ctrl" | "control" => return Some((KEY_CONTROL, false)),
        "alt" | "option" => return Some((KEY_OPTION, false)),
        "shift" => return Some((KEY_SHIFT, false)),
        "win" | "super" | "cmd" | "command" => return Some((KEY_COMMAND, false)),
        "enter" | "return" => 36,
        "tab" => 48,
        "esc" | "escape" => 53,
        "space" => 49,
        "backspace" => 51,
        "delete" | "del" => 117,
        "insert" => 114,
        "home" => 115,
        "end" => 119,
        "pageup" => 116,
        "pagedown" => 121,
        "up" => 126,
        "down" => 125,
        "left" => 123,
        "right" => 124,
        "printscreen" => 105,
        "capslock" => 57,
        "f1" => 122,
        "f2" => 120,
        "f3" => 99,
        "f4" => 118,
        "f5" => 96,
        "f6" => 97,
        "f7" => 98,
        "f8" => 100,
        "f9" => 101,
        "f10" => 109,
        "f11" => 103,
        "f12" => 111,
        _ => {
            let mut chars = name.chars();
            return match (chars.next(), chars.next()) {
                (Some(ch), None) if ch.is_ascii_graphic() => char_keycode(ch),
                _ => None,
            };
        }
    };
    Some((keycode, false))
}

fn post_key_event(
    source: &CGEventSource,
    keycode: u16,
    key_down: bool,
    flags: CGEventFlags,
) -> Result<(), DriverError> {
    let event = CGEvent::new_keyboard_event(Some(source), keycode, key_down)
        .ok_or_else(|| rejected("INPUT_FAILED", "could not create a keyboard event"))?;
    if !flags.is_empty() {
        CGEvent::set_flags(Some(&event), flags);
    }
    CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    Ok(())
}

fn post_unicode_char(
    source: &CGEventSource,
    units: &[u16],
    key_down: bool,
) -> Result<(), DriverError> {
    let event = CGEvent::new_keyboard_event(Some(source), 0, key_down)
        .ok_or_else(|| rejected("INPUT_FAILED", "could not create a keyboard event"))?;
    unsafe {
        CGEvent::keyboard_set_unicode_string(Some(&event), units.len() as u64, units.as_ptr());
    }
    CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    Ok(())
}

fn type_text_impl(text: &str, cancel: &AtomicBool) -> Result<(), DriverError> {
    let source = input_source()?;
    for ch in text.chars() {
        if cancel.load(Ordering::SeqCst) {
            return Err(DriverError::cancelled());
        }
        if ch == '\r' {
            continue;
        }
        if ch == '\n' {
            post_key_event(&source, KEYCODE_RETURN, true, CGEventFlags::empty())?;
            post_key_event(&source, KEYCODE_RETURN, false, CGEventFlags::empty())?;
            continue;
        }
        let mut units = [0u16; 2];
        let encoded = ch.encode_utf16(&mut units);
        post_unicode_char(&source, encoded, true)?;
        post_unicode_char(&source, encoded, false)?;
    }
    Ok(())
}

fn click_impl(request: &ClickRequest) -> Result<Value, DriverError> {
    let (x, y) = match &request.position {
        ClickPosition::Point { x, y } => (*x, *y),
        ClickPosition::ElementToken(_) => {
            return Err(rejected(
                "STALE_ELEMENT_TOKEN",
                "element tokens are resolved before the platform call",
            ));
        }
    };
    if request.delivery_mode == DeliveryMode::Background {
        return Err(rejected(
            "BACKGROUND_UNAVAILABLE",
            "background delivery is not available on macOS",
        ));
    }
    ensure_accessibility()?;
    let (desktop_x, desktop_y) = if request.from_element {
        (x.round() as i32, y.round() as i32)
    } else {
        desktop_point_for(&request.target, x, y)?
    };
    ensure_point_on_desktop(desktop_x, desktop_y)?;
    let source = input_source()?;
    move_pointer(&source, desktop_x, desktop_y)?;
    let (down, up, _, button) = button_events(request.button);
    for count in 1..=request.count {
        post_mouse_event(
            &source,
            down,
            desktop_x,
            desktop_y,
            button,
            i64::from(count),
            CGEventFlags::empty(),
        )?;
        post_mouse_event(
            &source,
            up,
            desktop_x,
            desktop_y,
            button,
            i64::from(count),
            CGEventFlags::empty(),
        )?;
    }
    let cursor = cursor_position();
    Ok(json!({
        "effect": "confirmed",
        "route": "cgevent",
        "button": request.button.name(),
        "count": request.count,
        "cursor": cursor.map(|(cx, cy)| json!({"x": cx, "y": cy})),
        "foreground": frontmost_cg_window_id(),
    }))
}

fn scroll_impl(request: &ScrollRequest) -> Result<Value, DriverError> {
    if request.delivery_mode == DeliveryMode::Background {
        return Err(rejected(
            "BACKGROUND_UNAVAILABLE",
            "background delivery is not available on macOS",
        ));
    }
    ensure_accessibility()?;
    let (desktop_x, desktop_y) = desktop_point_for(&request.target, request.x, request.y)?;
    ensure_point_on_desktop(desktop_x, desktop_y)?;
    let source = input_source()?;
    move_pointer(&source, desktop_x, desktop_y)?;
    let base = if request.page { 500 } else { 10 };
    let total_y = -i64::from(request.scroll_y) * base;
    let total_x = i64::from(request.scroll_x) * base;
    let ticks = (total_y.abs().max(total_x.abs()) + 99) / 100;
    let ticks = ticks.clamp(1, 30);
    if total_y != 0 || total_x != 0 {
        let step_y = (total_y / ticks).clamp(-100, 100) as i32;
        let step_x = (total_x / ticks).clamp(-100, 100) as i32;
        for tick in 0..ticks {
            let remaining = ticks - tick;
            let wheel_y = if remaining == 1 {
                (total_y - i64::from(step_y) * tick).clamp(-100, 100) as i32
            } else {
                step_y
            };
            let wheel_x = if remaining == 1 {
                (total_x - i64::from(step_x) * tick).clamp(-100, 100) as i32
            } else {
                step_x
            };
            let event = CGEvent::new_scroll_wheel_event2(
                None,
                CGScrollEventUnit::Pixel,
                2,
                wheel_y,
                wheel_x,
                0,
            )
            .ok_or_else(|| rejected("INPUT_FAILED", "could not create a scroll event"))?;
            CGEvent::set_location(
                Some(&event),
                CGPoint {
                    x: desktop_x,
                    y: desktop_y,
                },
            );
            CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
            if remaining > 1 {
                std::thread::sleep(Duration::from_millis(15));
            }
        }
    }
    Ok(json!({
        "effect": "confirmed",
        "route": "cgevent",
    }))
}

fn drag_impl(request: &DragRequest, cancel: &AtomicBool) -> Result<Value, DriverError> {
    if request.delivery_mode == DeliveryMode::Background {
        return Err(rejected(
            "BACKGROUND_UNAVAILABLE",
            "background delivery is not available on macOS",
        ));
    }
    let flags = modifier_flags(&request.modifiers)?;
    ensure_accessibility()?;
    let mut points = Vec::with_capacity(request.points.len());
    for point in &request.points {
        let (x, y) = desktop_point_for(&request.target, point.x, point.y)?;
        ensure_point_on_desktop(x, y)?;
        points.push((x, y));
    }
    let source = input_source()?;
    let (down_type, up_type, drag_type, button) = button_events(request.button);
    let (start_x, start_y) = points[0];
    move_pointer(&source, start_x, start_y)?;
    post_mouse_event(&source, down_type, start_x, start_y, button, 1, flags)?;
    let segments = points.len().saturating_sub(1).max(1);
    let steps_per_segment = (request.steps as usize / segments).max(1);
    let total_steps = steps_per_segment * segments;
    let step_delay = if request.duration_ms > 0 {
        Duration::from_millis((request.duration_ms / total_steps as u64).max(1))
    } else {
        Duration::from_millis(12)
    };
    let mut cancelled = false;
    let mut last = (start_x, start_y);
    'outer: for segment in 0..segments {
        let (x0, y0) = points[segment];
        let (x1, y1) = points[segment + 1];
        for step in 1..=steps_per_segment {
            if cancel.load(Ordering::SeqCst) {
                cancelled = true;
                break 'outer;
            }
            let t = step as f64 / steps_per_segment as f64;
            let x = x0 + (x1 - x0) * t;
            let y = y0 + (y1 - y0) * t;
            if let Err(error) = warp_pointer(x, y)
                .and_then(|()| post_mouse_event(&source, drag_type, x, y, button, 1, flags))
            {
                let _ = post_mouse_event(&source, up_type, last.0, last.1, button, 1, flags);
                return Err(applied_error(error.code, &error.message));
            }
            last = (x, y);
            std::thread::sleep(step_delay);
        }
    }
    let release = post_mouse_event(&source, up_type, last.0, last.1, button, 1, flags);
    if cancelled {
        return Err(DriverError::cancelled());
    }
    release?;
    let cursor = cursor_position();
    Ok(json!({
        "effect": "confirmed",
        "route": "cgevent",
        "button": request.button.name(),
        "cursor": cursor.map(|(cx, cy)| json!({"x": cx, "y": cy})),
    }))
}

fn press_keys_impl(keys: &[String]) -> Result<(), DriverError> {
    let mut flags = CGEventFlags::empty();
    let mut pressed: Vec<(u16, bool)> = Vec::new();
    for key in keys {
        if let Some(flag) = modifier_flag(key) {
            flags |= flag;
        } else {
            let (keycode, shift) = keycode_for_name(key)
                .ok_or_else(|| rejected("INVALID_ARGUMENT", "unknown key name"))?;
            pressed.push((keycode, shift));
        }
    }
    if pressed.is_empty() {
        return Err(rejected(
            "INVALID_ARGUMENT",
            "hotkey requires a non-modifier key",
        ));
    }
    if pressed.iter().any(|&(_, shift)| shift) {
        flags |= CGEventFlags::MaskShift;
    }
    ensure_accessibility()?;
    let source = input_source()?;
    for &(keycode, _) in &pressed {
        post_key_event(&source, keycode, true, flags)?;
    }
    std::thread::sleep(Duration::from_millis(35));
    for &(keycode, _) in pressed.iter().rev() {
        post_key_event(&source, keycode, false, flags)?;
    }
    Ok(())
}

fn focus_window_impl(window_id: u64, pid: Option<u32>) -> Result<Value, DriverError> {
    let window = find_ax_window(window_id, pid)?;
    let _ = activate_app(window.pid);
    if window.minimized {
        let name = CFString::from_static_str("AXMinimized");
        let _ = unsafe {
            window
                .element
                .set_attribute_value(&name, CFBoolean::new(false))
        };
    }
    let raise = CFString::from_static_str("AXRaise");
    let _ = unsafe { window.element.perform_action(&raise) };
    let main = CFString::from_static_str("AXMain");
    let _ = unsafe {
        window
            .element
            .set_attribute_value(&main, CFBoolean::new(true))
    };
    let focused = CFString::from_static_str("AXFocused");
    let _ = unsafe {
        window
            .element
            .set_attribute_value(&focused, CFBoolean::new(true))
    };
    let application = ax_application(window.pid);
    let focused_window = CFString::from_static_str("AXFocusedWindow");
    let _ = unsafe { application.set_attribute_value(&focused_window, &window.element) };
    let started = Instant::now();
    loop {
        if focused_window_matches(window_id, window.pid) {
            return Ok(json!({
                "effect": "confirmed",
                "route": "focus",
                "focused": true,
                "foreground": window_id,
            }));
        }
        if started.elapsed() >= FOCUS_CONFIRM_TIMEOUT {
            return Err(rejected("FOCUS_FAILED", "the window could not be focused"));
        }
        std::thread::sleep(FOCUS_POLL);
    }
}

fn focus_target_window(target: &Target) -> Result<(), DriverError> {
    if let Target::Window { window_id, pid } = target {
        let _ = focus_window_impl(*window_id, *pid)?;
    }
    Ok(())
}

fn menu_children(element: &AXUIElement) -> Vec<CFRetained<AXUIElement>> {
    let children = ax_children(element);
    if children.len() == 1 && ax_string(&children[0], "AXRole").as_deref() == Some("AXMenu") {
        return ax_children(&children[0]);
    }
    children
}

fn invoke_menu_impl(request: &InvokeMenuRequest) -> Result<Value, DriverError> {
    ensure_accessibility()?;
    let cg = u32::try_from(request.window_id)
        .ok()
        .and_then(cg_window_by_id);
    let pid = match request.pid {
        Some(pid) => {
            if let Some(cg) = &cg
                && cg.pid != pid
            {
                return Err(rejected(
                    "WINDOW_NOT_FOUND",
                    "the window does not belong to the requested process",
                ));
            }
            pid
        }
        None => cg
            .as_ref()
            .map(|window| window.pid)
            .ok_or_else(|| rejected("WINDOW_NOT_FOUND", "no window with that id is open"))?,
    };
    let _ = find_ax_window(request.window_id, Some(pid))?;
    let application = ax_application(pid);
    let Some(menu_bar_value) = ax_copy_attribute(&application, "AXMenuBar") else {
        return Err(rejected(
            "MENU_NOT_FOUND",
            "the application has no native menu bar",
        ));
    };
    let Some(menu_bar_element) = menu_bar_value.downcast_ref::<AXUIElement>() else {
        return Err(rejected(
            "MENU_NOT_FOUND",
            "the application has no native menu bar",
        ));
    };
    let mut current = menu_bar_element.retain();
    let last_index = request.path.len().saturating_sub(1);
    for (index, label) in request.path.iter().enumerate() {
        let items = menu_children(&current);
        let matches: Vec<CFRetained<AXUIElement>> = items
            .into_iter()
            .filter(|item| {
                ax_string(item, "AXTitle")
                    .map(|title| title.trim() == label)
                    .unwrap_or(false)
            })
            .collect();
        if matches.is_empty() {
            return Err(rejected("MENU_NOT_FOUND", "the menu path does not exist"));
        }
        if matches.len() > 1 {
            return Err(rejected("MENU_AMBIGUOUS", "the menu path is ambiguous"));
        }
        let item = &matches[0];
        if ax_bool(item, "AXEnabled") == Some(false) {
            return Err(rejected("MENU_DISABLED", "the menu item is disabled"));
        }
        if index < last_index {
            let submenu = ax_children(item)
                .into_iter()
                .find(|child| ax_string(child, "AXRole").as_deref() == Some("AXMenu"));
            let Some(submenu) = submenu else {
                return Err(rejected("MENU_NOT_FOUND", "the menu path has no submenu"));
            };
            current = submenu;
        } else {
            let press = CFString::from_static_str("AXPress");
            let error = unsafe { item.perform_action(&press) };
            if error == AXError::Success {
                return Ok(json!({
                    "effect": "confirmed",
                    "route": "menu",
                    "menu_item": label,
                    "action": "AXPress",
                }));
            }
            if error == AXError::CannotComplete {
                return Err(applied_error(
                    "MENU_INVOKE_FAILED",
                    "the menu item press did not report a result",
                ));
            }
            return Err(rejected(
                "MENU_INVOKE_FAILED",
                "the menu item could not be pressed",
            ));
        }
    }
    Err(rejected("MENU_NOT_FOUND", "the menu path does not exist"))
}

fn set_window_frame_impl(request: &SetWindowFrameRequest) -> Result<Value, DriverError> {
    ensure_accessibility()?;
    let window = find_ax_window(request.window_id, request.pid)?;
    if !request.x.is_finite()
        || !request.y.is_finite()
        || !request.width.is_finite()
        || !request.height.is_finite()
        || request.width <= 0.0
        || request.height <= 0.0
    {
        return Err(rejected("INVALID_ARGUMENT", "window frame is invalid"));
    }
    let position_name = CFString::from_static_str("AXPosition");
    let size_name = CFString::from_static_str("AXSize");
    let mut point = CGPoint {
        x: request.x,
        y: request.y,
    };
    let position_value = unsafe {
        AXValue::new(
            AXValueType::CGPoint,
            NonNull::from(&mut point).cast::<c_void>(),
        )
    };
    let mut size = CGSize {
        width: request.width,
        height: request.height,
    };
    let size_value = unsafe {
        AXValue::new(
            AXValueType::CGSize,
            NonNull::from(&mut size).cast::<c_void>(),
        )
    };
    let (Some(position_value), Some(size_value)) = (position_value, size_value) else {
        return Err(rejected(
            "SET_FRAME_FAILED",
            "could not encode the window frame",
        ));
    };
    let position_error = unsafe {
        window
            .element
            .set_attribute_value(&position_name, &position_value)
    };
    if position_error != AXError::Success {
        return Err(rejected(
            "SET_FRAME_FAILED",
            "the window position could not be changed",
        ));
    }
    let size_error = unsafe { window.element.set_attribute_value(&size_name, &size_value) };
    let Some((ax, ay, aw, ah)) = ax_frame(&window.element) else {
        return Err(applied_error(
            "SET_FRAME_FAILED",
            "the window frame could not be read back",
        ));
    };
    if size_error != AXError::Success {
        return Ok(json!({
            "effect": "partial",
            "route": "ax_position_size",
            "bounds": {"x": ax, "y": ay, "width": aw, "height": ah},
        }));
    }
    let confirmed = (ax - request.x).abs() <= 1.0
        && (ay - request.y).abs() <= 1.0
        && (aw - request.width).abs() <= 1.0
        && (ah - request.height).abs() <= 1.0;
    Ok(json!({
        "effect": if confirmed { "confirmed" } else { "partial" },
        "route": "ax_position_size",
        "bounds": {"x": ax, "y": ay, "width": aw, "height": ah},
    }))
}

// ---------------------------------------------------------------------------
// ScreenCaptureKit capture
// ---------------------------------------------------------------------------

struct SendRetained<T: ?Sized>(Retained<T>);

unsafe impl<T: ?Sized> Send for SendRetained<T> {}

struct CapturedPixels {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn ns_error_code(error: *mut NSError) -> i64 {
    if error.is_null() {
        -1
    } else {
        unsafe { &*error }.code() as i64
    }
}

fn wait_channel<T>(
    rx: &mpsc::Receiver<T>,
    cancel: &AtomicBool,
    timeout_message: &'static str,
) -> Result<T, DriverError> {
    let started = Instant::now();
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(DriverError::cancelled());
        }
        match rx.recv_timeout(SCK_POLL) {
            Ok(value) => return Ok(value),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if started.elapsed() >= SCK_TIMEOUT {
                    return Err(rejected("CAPTURE_FAILED", timeout_message));
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(rejected(
                    "CAPTURE_FAILED",
                    "ScreenCaptureKit did not deliver a result",
                ));
            }
        }
    }
}

fn screen_capture_kit_available() -> bool {
    AnyClass::get(c"SCShareableContent").is_some()
        && AnyClass::get(c"SCScreenshotManager").is_some()
}

fn ensure_screen_capture_kit() -> Result<(), DriverError> {
    if screen_capture_kit_available() {
        Ok(())
    } else {
        Err(rejected(
            "CAPTURE_FAILED",
            "ScreenCaptureKit screenshot capture requires macOS 14 or later",
        ))
    }
}

fn fetch_shareable_content(
    cancel: &AtomicBool,
) -> Result<SendRetained<SCShareableContent>, DriverError> {
    let (tx, rx) = mpsc::channel::<Result<SendRetained<SCShareableContent>, i64>>();
    let block = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            let result = if content.is_null() {
                Err(ns_error_code(error))
            } else {
                match unsafe { Retained::retain(content) } {
                    Some(retained) => Ok(SendRetained(retained)),
                    None => Err(ns_error_code(error)),
                }
            };
            let _ = tx.send(result);
        },
    );
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true,
            false,
            &block,
        );
    }
    let result = wait_channel(&rx, cancel, "the ScreenCaptureKit content query timed out")?;
    result.map_err(|_code| {
        rejected(
            "CAPTURE_FAILED",
            "ScreenCaptureKit is not available for capture",
        )
    })
}

fn cgimage_to_pixels(image: &CGImage) -> Result<CapturedPixels, ()> {
    let width = CGImage::width(Some(image));
    let height = CGImage::height(Some(image));
    if width == 0 || height == 0 {
        return Err(());
    }
    let pixels = (width as i64).checked_mul(height as i64).ok_or(())?;
    if pixels > MAX_CAPTURE_PIXELS {
        return Err(());
    }
    let bytes_per_row = width.checked_mul(4).ok_or(())?;
    let mut rgba = vec![0u8; bytes_per_row.checked_mul(height).ok_or(())?];
    let color_space = CGColorSpace::new_device_rgb().ok_or(())?;
    let bitmap_info = CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order32Big.0;
    let context = unsafe {
        CGBitmapContextCreate(
            rgba.as_mut_ptr().cast::<c_void>(),
            width,
            height,
            8,
            bytes_per_row,
            Some(&color_space),
            bitmap_info,
        )
    }
    .ok_or(())?;
    CGContext::draw_image(
        Some(&context),
        cg_rect(0.0, 0.0, width as f64, height as f64),
        Some(image),
    );
    Ok(CapturedPixels {
        width: width as u32,
        height: height as u32,
        rgba,
    })
}

fn capture_image(
    filter: &SCContentFilter,
    width: u32,
    height: u32,
    cancel: &AtomicBool,
) -> Result<CapturedPixels, DriverError> {
    let (tx, rx) = mpsc::channel::<Result<CapturedPixels, i64>>();
    let block = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
        let result = if image.is_null() {
            Err(ns_error_code(error))
        } else {
            let image_ref = unsafe { &*image };
            cgimage_to_pixels(image_ref).map_err(|()| -1)
        };
        let _ = tx.send(result);
    });
    let config = unsafe { SCStreamConfiguration::new() };
    unsafe {
        config.setWidth(width as usize);
        config.setHeight(height as usize);
        config.setShowsCursor(false);
        config.setCapturesAudio(false);
        config.setIgnoreShadowsSingleWindow(true);
    }
    unsafe {
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            filter,
            &config,
            Some(&block),
        );
    }
    let result = wait_channel(&rx, cancel, "the ScreenCaptureKit capture timed out")?;
    result.map_err(|_code| rejected("CAPTURE_FAILED", "the platform capture call failed"))
}

fn capture_window(
    window_id: u64,
    pid: u32,
    width: u32,
    height: u32,
    cancel: &AtomicBool,
) -> Result<CapturedPixels, DriverError> {
    ensure_screen_recording()?;
    ensure_screen_capture_kit()?;
    if width == 0 || height == 0 {
        return Err(rejected(
            "CAPTURE_FAILED",
            "the window has no drawable area",
        ));
    }
    let content = fetch_shareable_content(cancel)?;
    let windows = unsafe { content.0.windows() };
    let target = u32::try_from(window_id).ok();
    let count = windows.count().min(MAX_SCK_WINDOWS);
    let mut found: Option<Retained<SCWindow>> = None;
    for index in 0..count {
        let window = windows.objectAtIndex(index);
        if target == Some(unsafe { window.windowID() }) {
            let owner_pid = unsafe {
                window
                    .owningApplication()
                    .map(|application| application.processID())
            };
            if owner_pid != Some(pid as i32) {
                return Err(rejected(
                    "WINDOW_NOT_FOUND",
                    "the window does not belong to the requested process",
                ));
            }
            found = Some(window);
            break;
        }
    }
    let Some(window) = found else {
        return Err(rejected(
            "WINDOW_NOT_FOUND",
            "no window with that id is open",
        ));
    };
    let filter = unsafe {
        SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window)
    };
    capture_image(&filter, width, height, cancel)
}

fn capture_display(
    display_id: u32,
    width: u32,
    height: u32,
    cancel: &AtomicBool,
) -> Result<CapturedPixels, DriverError> {
    ensure_screen_recording()?;
    ensure_screen_capture_kit()?;
    let content = fetch_shareable_content(cancel)?;
    let displays = unsafe { content.0.displays() };
    let count = displays.count().min(MAX_SCK_DISPLAYS);
    let mut found: Option<Retained<SCDisplay>> = None;
    for index in 0..count {
        let display = displays.objectAtIndex(index);
        if unsafe { display.displayID() } == display_id {
            found = Some(display);
            break;
        }
    }
    let display = match found.or_else(|| displays.firstObject()) {
        Some(display) => display,
        None => {
            return Err(rejected(
                "CAPTURE_FAILED",
                "no display is available to capture",
            ));
        }
    };
    let excluded = NSArray::<SCWindow>::new();
    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            &display,
            &excluded,
        )
    };
    capture_image(&filter, width, height, cancel)
}

fn screenshot_desktop(cancel: &AtomicBool) -> Result<RawCapture, DriverError> {
    ensure_screen_recording()?;
    let (display_id, bounds, _scale) = primary_display_metrics()?;
    let width = bounds.size.width.round().max(1.0) as u32;
    let height = bounds.size.height.round().max(1.0) as u32;
    let pixels = capture_display(display_id, width, height, cancel)?;
    Ok(RawCapture {
        rgba: pixels.rgba,
        width: pixels.width,
        height: pixels.height,
        origin_x: bounds.origin.x.round() as i32,
        origin_y: bounds.origin.y.round() as i32,
    })
}

fn window_is_minimized(window_id: u64, pid: u32) -> bool {
    if !accessibility_trusted() {
        return false;
    }
    find_ax_window(window_id, Some(pid))
        .map(|window| window.minimized)
        .unwrap_or(false)
}

fn screenshot_window(
    window_id: u64,
    pid: Option<u32>,
    cancel: &AtomicBool,
) -> Result<RawCapture, DriverError> {
    ensure_screen_recording()?;
    let window = resolve_cg_window(window_id, pid)?;
    let owner_pid = pid.unwrap_or(window.pid);
    if window_is_minimized(window_id, owner_pid) {
        return Err(rejected("CAPTURE_FAILED", "the window is minimized"));
    }
    if window.bounds.size.width <= 0.0 || window.bounds.size.height <= 0.0 {
        return Err(rejected(
            "CAPTURE_FAILED",
            "the window has no drawable area",
        ));
    }
    let width = window.bounds.size.width.round().max(1.0) as u32;
    let height = window.bounds.size.height.round().max(1.0) as u32;
    let pixels = capture_window(window_id, owner_pid, width, height, cancel)?;
    Ok(RawCapture {
        rgba: pixels.rgba,
        width: pixels.width,
        height: pixels.height,
        origin_x: window.bounds.origin.x.round() as i32,
        origin_y: window.bounds.origin.y.round() as i32,
    })
}

// ---------------------------------------------------------------------------
// Clipboard
// ---------------------------------------------------------------------------

fn clipboard_read_impl(limit_chars: usize) -> Result<String, DriverError> {
    let pasteboard = NSPasteboard::generalPasteboard();
    let Some(text) = pasteboard.stringForType(unsafe { NSPasteboardTypeString }) else {
        return Ok(String::new());
    };
    let text = text.to_string();
    Ok(text.chars().take(limit_chars).collect())
}

fn clipboard_write_impl(text: &str) -> Result<(), DriverError> {
    let pasteboard = NSPasteboard::generalPasteboard();
    if pasteboard.clearContents() == 0 {
        return Err(rejected(
            "CLIPBOARD_FAILED",
            "could not clear the clipboard",
        ));
    }
    let string = NSString::from_str(text);
    if pasteboard.setString_forType(&string, unsafe { NSPasteboardTypeString }) {
        Ok(())
    } else {
        Err(applied_error(
            "CLIPBOARD_FAILED",
            "could not publish clipboard text",
        ))
    }
}

// ---------------------------------------------------------------------------
// OS action implementations behind the six Platform primitives
// ---------------------------------------------------------------------------

impl MacosPlatform {
    fn screenshot(
        &self,
        target: &Target,
        _max_image_dimension: Option<u32>,
        cancel: &AtomicBool,
    ) -> Result<RawCapture, DriverError> {
        match target {
            Target::Desktop => screenshot_desktop(cancel),
            Target::Window { window_id, pid } => screenshot_window(*window_id, *pid, cancel),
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
        ensure_accessibility()?;
        let window = find_ax_window(query.window_id, query.pid)?;
        let pid = window.pid;
        let (x, y, width, height) = effective_frame(
            &window,
            u32::try_from(query.window_id)
                .ok()
                .and_then(cg_window_by_id)
                .as_ref(),
        );
        if width <= 0.0 || height <= 0.0 {
            return Err(rejected(
                "WINDOW_NOT_FOUND",
                "the window has no drawable area",
            ));
        }
        let mut screenshot = None;
        let mut degraded = false;
        let mut degraded_reason = None;
        if query.include_screenshot {
            ensure_screen_recording()?;
            let capture = if window.minimized {
                Err(rejected("CAPTURE_FAILED", "the window is minimized"))
            } else {
                capture_window(
                    query.window_id,
                    pid,
                    width.round().max(1.0) as u32,
                    height.round().max(1.0) as u32,
                    cancel,
                )
            };
            match capture {
                Ok(pixels) => {
                    screenshot = Some(RawCapture {
                        rgba: pixels.rgba,
                        width: pixels.width,
                        height: pixels.height,
                        origin_x: x.round() as i32,
                        origin_y: y.round() as i32,
                    });
                }
                Err(error) if error.cancelled => return Err(error),
                Err(error) if error.code == "SCREEN_RECORDING_PERMISSION_DENIED" => {
                    return Err(error);
                }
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
            let (found, walk_truncated, reason) = ax_walk(
                &window.element,
                filter,
                query.max_elements,
                query.max_depth,
                query.timeout_ms,
                cancel,
            )?;
            elements = found;
            truncated = walk_truncated;
            truncation_reason = reason.map(str::to_string);
            if truncated {
                elements_complete = false;
            }
        }
        Ok(WindowState {
            pid: Some(pid),
            window_id: query.window_id,
            app_name: app_name_for_pid(pid),
            window_title: window.title,
            bounds: (x, y, width, height),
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
        cancel: &AtomicBool,
    ) -> Result<DesktopState, DriverError> {
        ensure_screen_recording()?;
        let (display_id, bounds, scale) = primary_display_metrics()?;
        let width = bounds.size.width.round().max(1.0) as u32;
        let height = bounds.size.height.round().max(1.0) as u32;
        let pixels = capture_display(display_id, width, height, cancel)?;
        Ok(DesktopState {
            screen_width: width,
            screen_height: height,
            scale_factor: scale,
            capture: RawCapture {
                rgba: pixels.rgba,
                width: pixels.width,
                height: pixels.height,
                origin_x: bounds.origin.x.round() as i32,
                origin_y: bounds.origin.y.round() as i32,
            },
        })
    }

    fn get_screen_size(&self) -> Result<ScreenSize, DriverError> {
        let (_display_id, bounds, scale) = primary_display_metrics()?;
        let (vx, vy, vw, vh) = virtual_desktop_bounds();
        Ok(ScreenSize {
            width: bounds.size.width.round().max(1.0),
            height: bounds.size.height.round().max(1.0),
            scale_factor: scale,
            virtual_x: vx,
            virtual_y: vy,
            virtual_width: vw,
            virtual_height: vh,
        })
    }

    fn get_cursor_position(&self) -> Result<CursorPosition, DriverError> {
        let (x, y) = cursor_position()
            .ok_or_else(|| rejected("CURSOR_UNAVAILABLE", "could not read the cursor position"))?;
        Ok(CursorPosition { x, y })
    }

    fn move_cursor(&self, request: &MoveCursorRequest) -> Result<Value, DriverError> {
        ensure_accessibility()?;
        let (desktop_x, desktop_y) = desktop_point_for(&request.target, request.x, request.y)?;
        ensure_point_on_desktop(desktop_x, desktop_y)?;
        let source = input_source()?;
        move_pointer(&source, desktop_x, desktop_y)?;
        let actual = cursor_position();
        let confirmed = actual
            .is_some_and(|(ax, ay)| (ax - desktop_x).abs() <= 2.0 && (ay - desktop_y).abs() <= 2.0);
        Ok(json!({
            "effect": if confirmed { "confirmed" } else { "unverifiable" },
            "route": "cgevent",
            "cursor": actual.map(|(ax, ay)| json!({"x": ax, "y": ay})),
        }))
    }

    fn set_window_frame(&self, request: &SetWindowFrameRequest) -> Result<Value, DriverError> {
        set_window_frame_impl(request)
    }

    fn invoke_menu(&self, request: &InvokeMenuRequest) -> Result<Value, DriverError> {
        invoke_menu_impl(request)
    }

    fn click(&self, request: &ClickRequest) -> Result<Value, DriverError> {
        click_impl(request)
    }

    fn drag(&self, request: &DragRequest, cancel: &AtomicBool) -> Result<Value, DriverError> {
        drag_impl(request, cancel)
    }

    fn scroll(&self, request: &ScrollRequest) -> Result<Value, DriverError> {
        scroll_impl(request)
    }

    fn type_text(
        &self,
        request: &TypeTextRequest,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
        focus_target_window(&request.target)?;
        ensure_accessibility()?;
        type_text_impl(&request.text, cancel)?;
        Ok(json!({
            "effect": "confirmed",
            "route": "cgevent",
            "chars": request.text.chars().count(),
        }))
    }

    fn press_key(&self, request: &PressKeyRequest) -> Result<Value, DriverError> {
        let Some((keycode, shift)) = keycode_for_name(&request.key) else {
            return Err(rejected("INVALID_ARGUMENT", "unknown key name"));
        };
        if modifier_flag(&request.key).is_some() {
            return Err(rejected(
                "INVALID_ARGUMENT",
                "key must not be a modifier; use a hotkey",
            ));
        }
        let mut flags = modifier_flags(&request.modifiers)?;
        if shift {
            flags |= CGEventFlags::MaskShift;
        }
        focus_target_window(&request.target)?;
        ensure_accessibility()?;
        let source = input_source()?;
        post_key_event(&source, keycode, true, flags)?;
        std::thread::sleep(Duration::from_millis(35));
        post_key_event(&source, keycode, false, flags)?;
        Ok(json!({
            "effect": "confirmed",
            "route": "cgevent",
            "key": request.key,
        }))
    }

    fn hotkey(&self, request: &HotkeyRequest) -> Result<Value, DriverError> {
        press_keys_impl(&request.keys)?;
        Ok(json!({
            "effect": "confirmed",
            "route": "cgevent",
            "keys": request.keys,
        }))
    }

    fn focus_window(&self, window_id: u64) -> Result<Value, DriverError> {
        focus_window_impl(window_id, None)
    }

    fn clipboard_read(&self, limit_chars: usize) -> Result<String, DriverError> {
        clipboard_read_impl(limit_chars)
    }

    fn clipboard_write(&self, text: &str) -> Result<(), DriverError> {
        clipboard_write_impl(text)
    }
}

impl Platform for MacosPlatform {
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

    fn expect_err<T>(result: Result<T, DriverError>) -> DriverError {
        match result {
            Ok(_) => panic!("expected an error result"),
            Err(error) => error,
        }
    }

    #[test]
    fn keycode_mapping_matches_ansi_layout() {
        assert_eq!(keycode_for_name("enter"), Some((36, false)));
        assert_eq!(keycode_for_name("a"), Some((0, false)));
        assert_eq!(keycode_for_name("A"), Some((0, true)));
        assert_eq!(keycode_for_name("7"), Some((26, false)));
        assert_eq!(keycode_for_name("!"), Some((18, true)));
        assert_eq!(keycode_for_name("cmd"), Some((KEY_COMMAND, false)));
        assert_eq!(keycode_for_name("ctrl"), Some((KEY_CONTROL, false)));
        assert!(keycode_for_name("nope").is_none());
        assert!(keycode_for_name("é").is_none());
        assert_eq!(modifier_flag("shift"), Some(CGEventFlags::MaskShift));
        assert_eq!(modifier_flag("win"), Some(CGEventFlags::MaskCommand));
        assert!(modifier_flag("nope").is_none());
    }

    #[test]
    fn role_mapping_is_stable() {
        assert_eq!(ax_role_name("AXButton"), "button");
        assert_eq!(ax_role_name("AXTextField"), "edit");
        assert_eq!(ax_role_name("AXWindow"), "window");
        assert_eq!(ax_role_name("AXSecureTextField"), "password");
        assert_eq!(ax_role_name("AXUnknownRole"), "unknown");
    }

    #[test]
    fn background_delivery_is_refused_on_macos() {
        let platform = MacosPlatform::new();
        let click = ClickRequest {
            target: Target::Desktop,
            position: ClickPosition::Point { x: 1.0, y: 1.0 },
            delivery_mode: DeliveryMode::Background,
            button: Button::Left,
            count: 1,
            session: None,
            coordinate_space: None,
            from_element: false,
        };
        let error = expect_err(platform.click(&click));
        assert_eq!(error.code, "BACKGROUND_UNAVAILABLE");
        assert!(!error.applied);
        let drag = DragRequest {
            points: vec![
                crate::payload::Point { x: 1.0, y: 1.0 },
                crate::payload::Point { x: 2.0, y: 2.0 },
            ],
            target: Target::Desktop,
            delivery_mode: DeliveryMode::Background,
            duration_ms: 0,
            steps: 2,
            button: Button::Left,
            modifiers: Vec::new(),
            session: None,
            coordinate_space: None,
        };
        let error = expect_err(platform.drag(&drag, &AtomicBool::new(false)));
        assert_eq!(error.code, "BACKGROUND_UNAVAILABLE");
        let scroll = ScrollRequest {
            x: 1.0,
            y: 1.0,
            scroll_x: 0,
            scroll_y: 1,
            page: false,
            target: Target::Desktop,
            delivery_mode: DeliveryMode::Background,
            session: None,
            coordinate_space: None,
        };
        let error = expect_err(platform.scroll(&scroll));
        assert_eq!(error.code, "BACKGROUND_UNAVAILABLE");
    }

    #[test]
    fn invalid_key_arguments_are_rejected_before_any_os_call() {
        let platform = MacosPlatform::new();
        let press = PressKeyRequest {
            key: "not-a-key".to_string(),
            modifiers: Vec::new(),
            target: Target::Desktop,
            session: None,
        };
        let error = expect_err(platform.press_key(&press));
        assert_eq!(error.code, "INVALID_ARGUMENT");
        let modifier_only = PressKeyRequest {
            key: "ctrl".to_string(),
            modifiers: Vec::new(),
            target: Target::Desktop,
            session: None,
        };
        let error = expect_err(platform.press_key(&modifier_only));
        assert_eq!(error.code, "INVALID_ARGUMENT");
        let hotkey = HotkeyRequest {
            keys: vec!["ctrl".to_string(), "shift".to_string()],
            target: Target::Desktop,
            session: None,
        };
        let error = expect_err(platform.hotkey(&hotkey));
        assert_eq!(error.code, "INVALID_ARGUMENT");
    }

    #[test]
    fn missing_accessibility_permission_fails_closed() {
        if accessibility_trusted() {
            eprintln!("NOT_RUN accessibility gate: Accessibility is granted on this host");
            return;
        }
        let platform = MacosPlatform::new();
        let error = expect_err(platform.list_windows(None, false));
        assert_eq!(error.code, "ACCESSIBILITY_PERMISSION_DENIED");
        assert!(!error.applied);
        let error = expect_err(platform.list_windows(Some(std::process::id()), false));
        assert_eq!(error.code, "ACCESSIBILITY_PERMISSION_DENIED");
        let query = WindowStateQuery {
            pid: None,
            window_id: 1,
            query: None,
            include_accessibility_tree: true,
            include_screenshot: false,
            max_elements: 10,
            max_depth: 4,
            max_image_dimension: None,
            timeout_ms: 500,
        };
        let error = expect_err(platform.get_window_state(&query, &AtomicBool::new(false)));
        assert_eq!(error.code, "ACCESSIBILITY_PERMISSION_DENIED");
        let click = ClickRequest {
            target: Target::Desktop,
            position: ClickPosition::Point { x: 10.0, y: 10.0 },
            delivery_mode: DeliveryMode::Foreground,
            button: Button::Left,
            count: 1,
            session: None,
            coordinate_space: None,
            from_element: false,
        };
        let error = expect_err(platform.click(&click));
        assert_eq!(error.code, "ACCESSIBILITY_PERMISSION_DENIED");
        let move_cursor = MoveCursorRequest {
            x: 10.0,
            y: 10.0,
            target: Target::Desktop,
            session: None,
            coordinate_space: None,
        };
        let error = expect_err(platform.move_cursor(&move_cursor));
        assert_eq!(error.code, "ACCESSIBILITY_PERMISSION_DENIED");
        let error = expect_err(platform.focus_window(1));
        assert_eq!(error.code, "ACCESSIBILITY_PERMISSION_DENIED");
        let menu = InvokeMenuRequest {
            pid: None,
            window_id: 1,
            path: vec!["File".to_string()],
            delivery_mode: DeliveryMode::Foreground,
            session: None,
        };
        let error = expect_err(platform.invoke_menu(&menu));
        assert_eq!(error.code, "ACCESSIBILITY_PERMISSION_DENIED");
        let frame = SetWindowFrameRequest {
            pid: None,
            window_id: 1,
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
            session: None,
        };
        let error = expect_err(platform.set_window_frame(&frame));
        assert_eq!(error.code, "ACCESSIBILITY_PERMISSION_DENIED");
    }

    #[test]
    fn missing_screen_recording_permission_fails_closed() {
        if screen_recording_granted() {
            eprintln!("NOT_RUN screen recording gate: Screen Recording is granted on this host");
            return;
        }
        let platform = MacosPlatform::new();
        let error =
            expect_err(platform.screenshot(&Target::Desktop, None, &AtomicBool::new(false)));
        assert_eq!(error.code, "SCREEN_RECORDING_PERMISSION_DENIED");
        assert!(!error.applied);
        let error = expect_err(platform.get_desktop_state(None, &AtomicBool::new(false)));
        assert_eq!(error.code, "SCREEN_RECORDING_PERMISSION_DENIED");
        let error = expect_err(platform.screenshot(
            &Target::Window {
                window_id: 1,
                pid: None,
            },
            None,
            &AtomicBool::new(false),
        ));
        assert_eq!(error.code, "SCREEN_RECORDING_PERMISSION_DENIED");
    }

    #[test]
    fn privileged_read_only_observe_paths() {
        if !accessibility_trusted() || !screen_recording_granted() {
            eprintln!(
                "NOT_RUN macOS observe paths: Accessibility and Screen Recording are not both granted on this host"
            );
            return;
        }
        let platform = MacosPlatform::new();
        let size = platform.get_screen_size().expect("screen size");
        assert!(size.width > 0.0 && size.height > 0.0);
        assert!(size.scale_factor >= 1.0);
        assert!(size.virtual_width > 0 && size.virtual_height > 0);
        let cursor = platform.get_cursor_position().expect("cursor position");
        assert!(cursor.x.is_finite() && cursor.y.is_finite());
        let apps = platform.list_apps().expect("list apps");
        assert!(!apps.is_empty());
        let windows = platform.list_windows(None, false).expect("list windows");
        assert!(windows.len() <= MAX_WINDOWS);
        let own_windows = platform
            .list_windows(Some(std::process::id()), false)
            .expect("list own windows");
        assert!(own_windows.len() <= MAX_WINDOWS);
        let desktop = platform
            .get_desktop_state(None, &AtomicBool::new(false))
            .expect("desktop state");
        assert!(desktop.screen_width > 0 && desktop.screen_height > 0);
        assert!(desktop.capture.width > 0 && desktop.capture.height > 0);
        assert_eq!(
            desktop.capture.rgba.len(),
            desktop.capture.width as usize * desktop.capture.height as usize * 4
        );
    }

    #[test]
    fn clipboard_roundtrip_restores_previous_text() {
        let platform = MacosPlatform::new();
        let previous = match platform.clipboard_read(64_000) {
            Ok(text) => text,
            Err(error) if error.code == "CLIPBOARD_FAILED" => {
                eprintln!("NOT_RUN clipboard roundtrip: the pasteboard is unavailable");
                return;
            }
            Err(error) => panic!("clipboard read failed: {error:?}"),
        };
        let unique = format!(
            "comgu-cua-driver-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        );
        if let Err(error) = platform.clipboard_write(&unique) {
            if error.code == "CLIPBOARD_FAILED" {
                eprintln!("NOT_RUN clipboard roundtrip: the pasteboard is unavailable");
                return;
            }
            panic!("clipboard write failed: {error:?}");
        }
        let read_back = platform
            .clipboard_read(64_000)
            .expect("clipboard read back");
        assert_eq!(read_back, unique);
        let restore = if previous.is_empty() {
            platform.clipboard_write("")
        } else {
            platform.clipboard_write(&previous)
        };
        assert!(restore.is_ok(), "clipboard restore failed");
    }
}
