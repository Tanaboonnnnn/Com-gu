//! Wayland capture and input through `xdg-desktop-portal` over D-Bus.
//!
//! Capture uses `org.freedesktop.portal.Screenshot` (the portal shows its
//! consent dialog; the returned PNG file is read once and removed). Input uses
//! a `org.freedesktop.portal.RemoteDesktop` session combined with a
//! `ScreenCast` source selection so absolute pointer coordinates map to the
//! granted stream's logical size. The session requires the user's explicit
//! portal grant and every call fails closed with a `PORTAL_*` code when the
//! portal, the session, or the grant is unavailable.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};
use zbus::blocking::{Connection, MessageIterator};
use zbus::message::Type as MessageType;
use zbus::zvariant::{DynamicType, ObjectPath, OwnedObjectPath, OwnedValue, Value as ZValue};

use super::{
    MAX_CAPTURE_PIXELS, applied_error, decode_png_rgba, key_name_to_keysym, modifier_keysym,
    rejected, unicode_keysym,
};
use crate::DriverError;
use crate::payload::{
    Button, ClickPosition, ClickRequest, DeliveryMode, DragRequest, HotkeyRequest,
    MoveCursorRequest, PressKeyRequest, ScrollRequest, TypeTextRequest,
};
use crate::platform::{DesktopState, RawCapture, ScreenSize};

const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const REQUEST_PATH_PREFIX: &str = "/org/freedesktop/portal/desktop/request";
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_SCROLL_STEPS: i64 = 100;
const TYPE_CHAR_DELAY_MS: u64 = 6;

fn portal_unavailable() -> DriverError {
    rejected(
        "PORTAL_UNAVAILABLE",
        "the xdg-desktop-portal service is unavailable on the session bus",
    )
}

fn portal_timeout() -> DriverError {
    rejected(
        "PORTAL_TIMEOUT",
        "the desktop portal did not answer within the consent window",
    )
}

fn session_unavailable() -> DriverError {
    rejected(
        "PORTAL_SESSION_UNAVAILABLE",
        "the remote desktop portal session is unavailable",
    )
}

fn background_unavailable() -> DriverError {
    rejected(
        "BACKGROUND_UNAVAILABLE",
        "Wayland input is delivered to the compositor focus; background delivery is unavailable",
    )
}

fn portal_input_fail(error: DriverError, applied: bool) -> DriverError {
    if applied && !error.applied {
        DriverError::applied(error.code, error.message)
    } else {
        error
    }
}

fn portal_input_rejected() -> DriverError {
    rejected("PORTAL_INPUT_FAILED", "the portal input call was refused")
}

struct PortalResponse {
    code: u32,
    results: HashMap<String, OwnedValue>,
}

struct InputSession {
    handle: String,
    stream_node: u32,
    width: u32,
    height: u32,
}

impl InputSession {
    fn clone_info(&self) -> Self {
        Self {
            handle: self.handle.clone(),
            stream_node: self.stream_node,
            width: self.width,
            height: self.height,
        }
    }
}

pub(crate) struct PortalClient {
    conn: Connection,
    responses: Arc<Mutex<HashMap<String, PortalResponse>>>,
    session: Mutex<Option<InputSession>>,
    screenshot_size: Mutex<Option<(u32, u32)>>,
    counter: AtomicU64,
}

impl PortalClient {
    pub(crate) fn connect() -> Result<Self, DriverError> {
        let conn = zbus::blocking::connection::Builder::session()
            .and_then(|builder| builder.method_timeout(Duration::from_secs(15)).build())
            .map_err(|_| portal_unavailable())?;
        let has_owner = conn
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "NameHasOwner",
                &PORTAL_DEST,
            )
            .ok()
            .and_then(|message| message.body().deserialize::<bool>().ok())
            .unwrap_or(false);
        if !has_owner {
            return Err(portal_unavailable());
        }
        let responses = Arc::new(Mutex::new(HashMap::<String, PortalResponse>::new()));
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), ()>>();
        let listener_conn = conn.clone();
        let listener_responses = Arc::clone(&responses);
        thread::Builder::new()
            .name("comgu-cua-portal".to_string())
            .spawn(move || portal_listener(listener_conn, listener_responses, ready_tx))
            .map_err(|_| portal_unavailable())?;
        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => {}
            _ => return Err(portal_unavailable()),
        }
        Ok(Self {
            conn,
            responses,
            session: Mutex::new(None),
            screenshot_size: Mutex::new(None),
            counter: AtomicU64::new(1),
        })
    }

    fn next_token(&self, purpose: &str) -> String {
        let counter = self.counter.fetch_add(1, Ordering::SeqCst);
        format!("comgu_{}_{purpose}_{counter}", std::process::id())
    }

    fn wait_response(
        &self,
        request_path: &str,
        cancel: Option<&AtomicBool>,
    ) -> Result<PortalResponse, DriverError> {
        let deadline = Instant::now() + RESPONSE_TIMEOUT;
        loop {
            let response = self
                .responses
                .lock()
                .ok()
                .and_then(|mut map| map.remove(request_path));
            if let Some(response) = response {
                return Ok(response);
            }
            if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                return Err(DriverError::cancelled());
            }
            if Instant::now() >= deadline {
                return Err(portal_timeout());
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn call_method<B, R>(&self, interface: &str, method: &str, body: &B) -> Result<R, DriverError>
    where
        B: Serialize + DynamicType,
        R: for<'de> zbus::zvariant::DynamicDeserialize<'de>,
    {
        let message = self
            .conn
            .call_method(
                Some(PORTAL_DEST),
                PORTAL_PATH,
                Some(interface),
                method,
                body,
            )
            .map_err(|_| portal_unavailable())?;
        message
            .body()
            .deserialize()
            .map_err(|_| portal_unavailable())
    }

    fn notify_method<B>(&self, interface: &str, method: &str, body: &B) -> Result<(), DriverError>
    where
        B: Serialize + DynamicType,
    {
        self.conn
            .call_method(
                Some(PORTAL_DEST),
                PORTAL_PATH,
                Some(interface),
                method,
                body,
            )
            .map(|_| ())
            .map_err(|_| portal_input_rejected())
    }

    fn portal_request(
        &self,
        interface: &str,
        method: &str,
        body: &(impl Serialize + DynamicType),
        cancel: Option<&AtomicBool>,
    ) -> Result<HashMap<String, OwnedValue>, DriverError> {
        let request: OwnedObjectPath = self.call_method(interface, method, body)?;
        let response = self.wait_response(request.as_str(), cancel)?;
        check_response(response)
    }

    pub(crate) fn screenshot(&self, cancel: &AtomicBool) -> Result<RawCapture, DriverError> {
        let mut options: HashMap<&str, ZValue<'static>> = HashMap::new();
        options.insert("handle_token", ZValue::from(self.next_token("shot")));
        options.insert("interactive", ZValue::from(false));
        options.insert("modal", ZValue::from(false));
        let results = self.portal_request(
            "org.freedesktop.portal.Screenshot",
            "Screenshot",
            &("", options),
            Some(cancel),
        )?;
        let uri = results
            .get("uri")
            .and_then(|value| String::try_from(value.try_clone().ok()?).ok())
            .ok_or_else(|| {
                rejected(
                    "CAPTURE_FAILED",
                    "the portal did not return a screenshot handle",
                )
            })?;
        let path = uri_to_path(&uri).ok_or_else(|| {
            rejected(
                "CAPTURE_FAILED",
                "the portal returned a non-file screenshot URI",
            )
        })?;
        let bytes = std::fs::read(&path)
            .map_err(|_| rejected("CAPTURE_FAILED", "the portal screenshot could not be read"))?;
        let _ = std::fs::remove_file(&path);
        let (rgba, width, height) = decode_png_rgba(&bytes)?;
        if let Ok(mut size) = self.screenshot_size.lock() {
            *size = Some((width, height));
        }
        Ok(RawCapture {
            rgba,
            width,
            height,
            origin_x: 0,
            origin_y: 0,
        })
    }

    pub(crate) fn desktop_state(&self, cancel: &AtomicBool) -> Result<DesktopState, DriverError> {
        let capture = self.screenshot(cancel)?;
        let (screen_width, screen_height) = self
            .session
            .lock()
            .ok()
            .and_then(|guard| {
                guard
                    .as_ref()
                    .map(|session| (session.width, session.height))
            })
            .unwrap_or((capture.width, capture.height));
        Ok(DesktopState {
            screen_width,
            screen_height,
            scale_factor: 1.0,
            capture,
        })
    }

    pub(crate) fn screen_size(&self) -> Result<ScreenSize, DriverError> {
        let session_size = self.session.lock().ok().and_then(|guard| {
            guard
                .as_ref()
                .map(|session| (session.width, session.height))
        });
        let cached = self.screenshot_size.lock().ok().and_then(|guard| *guard);
        let (width, height) = session_size.or(cached).ok_or_else(|| {
            rejected(
                "SCREEN_SIZE_UNAVAILABLE",
                "the Wayland portal reports the desktop size only after a capture or input grant",
            )
        })?;
        Ok(screen_size_from(width, height))
    }

    fn ensure_session(&self) -> Result<InputSession, DriverError> {
        let mut guard = self.session.lock().map_err(|_| session_unavailable())?;
        if let Some(session) = guard.as_ref() {
            return Ok(session.clone_info());
        }
        let session = self.create_session()?;
        let info = session.clone_info();
        *guard = Some(session);
        Ok(info)
    }

    fn close_session(&self, handle: &str) {
        let _ = self.conn.call_method(
            Some(PORTAL_DEST),
            handle,
            Some("org.freedesktop.portal.Session"),
            "Close",
            &(),
        );
    }

    fn create_session(&self) -> Result<InputSession, DriverError> {
        let mut options: HashMap<&str, ZValue<'static>> = HashMap::new();
        options.insert("handle_token", ZValue::from(self.next_token("create")));
        options.insert(
            "session_handle_token",
            ZValue::from(self.next_token("session")),
        );
        let results = self.portal_request(
            "org.freedesktop.portal.RemoteDesktop",
            "CreateSession",
            &(options,),
            None,
        )?;
        let session_handle = results
            .get("session_handle")
            .and_then(|value| {
                let value = value.try_clone().ok()?;
                if let Ok(handle) = String::try_from(value.try_clone().ok()?) {
                    return Some(handle);
                }
                OwnedObjectPath::try_from(value)
                    .ok()
                    .map(|path| path.to_string())
            })
            .ok_or_else(session_unavailable)?;
        let setup = self.setup_session(&session_handle);
        if setup.is_err() {
            self.close_session(&session_handle);
        }
        setup
    }

    fn setup_session(&self, session_handle: &str) -> Result<InputSession, DriverError> {
        let session_path =
            ObjectPath::try_from(session_handle).map_err(|_| session_unavailable())?;

        let mut options: HashMap<&str, ZValue<'static>> = HashMap::new();
        options.insert("handle_token", ZValue::from(self.next_token("sources")));
        options.insert("types", ZValue::from(1u32));
        options.insert("multiple", ZValue::from(false));
        options.insert("cursor_mode", ZValue::from(1u32));
        self.portal_request(
            "org.freedesktop.portal.ScreenCast",
            "SelectSources",
            &(session_path, options),
            None,
        )?;

        let session_path =
            ObjectPath::try_from(session_handle).map_err(|_| session_unavailable())?;
        let mut options: HashMap<&str, ZValue<'static>> = HashMap::new();
        options.insert("handle_token", ZValue::from(self.next_token("devices")));
        options.insert("types", ZValue::from(3u32));
        options.insert("persist_mode", ZValue::from(0u32));
        self.portal_request(
            "org.freedesktop.portal.RemoteDesktop",
            "SelectDevices",
            &(session_path, options),
            None,
        )?;

        let session_path =
            ObjectPath::try_from(session_handle).map_err(|_| session_unavailable())?;
        let mut options: HashMap<&str, ZValue<'static>> = HashMap::new();
        options.insert("handle_token", ZValue::from(self.next_token("start")));
        let results = self.portal_request(
            "org.freedesktop.portal.RemoteDesktop",
            "Start",
            &(session_path, "", options),
            None,
        )?;

        let devices = results
            .get("devices")
            .and_then(|value| u32::try_from(value.try_clone().ok()?).ok())
            .unwrap_or(0);
        if devices & 3 != 3 {
            return Err(rejected(
                "PORTAL_DENIED",
                "the portal did not grant keyboard and pointer control",
            ));
        }
        let streams_value = results
            .get("streams")
            .and_then(|value| value.try_clone().ok())
            .ok_or_else(session_unavailable)?;
        let streams: Vec<(u32, HashMap<String, OwnedValue>)> = streams_value
            .try_into()
            .map_err(|_| session_unavailable())?;
        let (stream_node, properties) =
            streams.into_iter().next().ok_or_else(session_unavailable)?;
        let (width, height, _) = parse_stream_size(&properties).ok_or_else(session_unavailable)?;
        Ok(InputSession {
            handle: session_handle.to_string(),
            stream_node,
            width,
            height,
        })
    }

    fn session_path(session: &InputSession) -> Result<ObjectPath<'_>, DriverError> {
        ObjectPath::try_from(session.handle.as_str()).map_err(|_| session_unavailable())
    }

    fn pointer_absolute(&self, session: &InputSession, x: f64, y: f64) -> Result<(), DriverError> {
        let path = Self::session_path(session)?;
        let options: HashMap<&str, ZValue<'static>> = HashMap::new();
        self.notify_method(
            "org.freedesktop.portal.RemoteDesktop",
            "NotifyPointerMotionAbsolute",
            &(path, options, session.stream_node, x, y),
        )
    }

    fn pointer_button(
        &self,
        session: &InputSession,
        button: Button,
        press: bool,
    ) -> Result<(), DriverError> {
        let button_code = match button {
            Button::Left => 272i32,
            Button::Right => 273i32,
            Button::Middle => 274i32,
        };
        let state = u32::from(press);
        let path = Self::session_path(session)?;
        let options: HashMap<&str, ZValue<'static>> = HashMap::new();
        self.notify_method(
            "org.freedesktop.portal.RemoteDesktop",
            "NotifyPointerButton",
            &(path, options, button_code, state),
        )
    }

    fn pointer_axis_discrete(
        &self,
        session: &InputSession,
        axis: u32,
        steps: i32,
    ) -> Result<(), DriverError> {
        let path = Self::session_path(session)?;
        let options: HashMap<&str, ZValue<'static>> = HashMap::new();
        self.notify_method(
            "org.freedesktop.portal.RemoteDesktop",
            "NotifyPointerAxisDiscrete",
            &(path, options, axis, steps),
        )
    }

    fn keyboard_keysym(
        &self,
        session: &InputSession,
        keysym: u32,
        press: bool,
    ) -> Result<(), DriverError> {
        let state = u32::from(press);
        let path = Self::session_path(session)?;
        let options: HashMap<&str, ZValue<'static>> = HashMap::new();
        self.notify_method(
            "org.freedesktop.portal.RemoteDesktop",
            "NotifyKeyboardKeysym",
            &(path, options, keysym as i32, state),
        )
    }

    pub(crate) fn move_cursor(&self, request: &MoveCursorRequest) -> Result<Value, DriverError> {
        let session = self.ensure_session()?;
        ensure_point(&session, request.x, request.y)?;
        self.pointer_absolute(&session, request.x, request.y)?;
        Ok(json!({
            "effect": "unverifiable",
            "route": "portal",
            "cursor": null,
        }))
    }

    pub(crate) fn click(&self, request: &ClickRequest) -> Result<Value, DriverError> {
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
            return Err(background_unavailable());
        }
        let session = self.ensure_session()?;
        ensure_point(&session, x, y)?;
        let mut applied = false;
        let result = (|| -> Result<(), DriverError> {
            self.pointer_absolute(&session, x, y)?;
            applied = true;
            for index in 0..request.count {
                self.pointer_button(&session, request.button, true)?;
                thread::sleep(Duration::from_millis(12));
                self.pointer_button(&session, request.button, false)?;
                if index + 1 < request.count {
                    thread::sleep(Duration::from_millis(35));
                }
            }
            Ok(())
        })();
        result.map_err(|error| portal_input_fail(error, applied))?;
        Ok(json!({
            "effect": "confirmed",
            "route": "portal",
            "button": request.button.name(),
            "count": request.count,
            "cursor": null,
            "foreground": null,
        }))
    }

    pub(crate) fn drag(
        &self,
        request: &DragRequest,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
        if request.delivery_mode == DeliveryMode::Background {
            return Err(background_unavailable());
        }
        let session = self.ensure_session()?;
        for point in &request.points {
            ensure_point(&session, point.x, point.y)?;
        }
        let mut modifier_keysyms = Vec::new();
        for modifier in &request.modifiers {
            let keysym = modifier_keysym(modifier)
                .ok_or_else(|| rejected("INVALID_ARGUMENT", "unknown modifier"))?;
            modifier_keysyms.push(keysym);
        }
        let mut applied = false;
        let mut pressed_modifiers = 0usize;
        let release = |client: &PortalClient, session: &InputSession, pressed: usize| {
            let _ = client.pointer_button(session, request.button, false);
            for &keysym in modifier_keysyms.iter().take(pressed).rev() {
                let _ = client.keyboard_keysym(session, keysym, false);
            }
        };
        for &keysym in &modifier_keysyms {
            if let Err(error) = self.keyboard_keysym(&session, keysym, true) {
                release(self, &session, pressed_modifiers);
                return Err(portal_input_fail(error, applied));
            }
            pressed_modifiers += 1;
            applied = true;
        }
        let first = request
            .points
            .first()
            .ok_or_else(|| rejected("INVALID_ARGUMENT", "drag requires at least two points"))?;
        if let Err(error) = self.pointer_absolute(&session, first.x, first.y) {
            release(self, &session, pressed_modifiers);
            return Err(portal_input_fail(error, applied));
        }
        if let Err(error) = self.pointer_button(&session, request.button, true) {
            release(self, &session, pressed_modifiers);
            return Err(portal_input_fail(error, true));
        }
        let segments = request.points.len().saturating_sub(1).max(1);
        let steps_per_segment = (request.steps as usize / segments).max(1);
        let total_steps = steps_per_segment * segments;
        let step_delay = if request.duration_ms > 0 {
            Duration::from_millis((request.duration_ms / total_steps as u64).max(1))
        } else {
            Duration::from_millis(12)
        };
        let mut cancelled = false;
        'outer: for segment in 0..segments {
            let start = request.points[segment];
            let end = request.points[segment + 1];
            for step in 1..=steps_per_segment {
                if cancel.load(Ordering::SeqCst) {
                    cancelled = true;
                    break 'outer;
                }
                let t = step as f64 / steps_per_segment as f64;
                let x = start.x + (end.x - start.x) * t;
                let y = start.y + (end.y - start.y) * t;
                if self.pointer_absolute(&session, x, y).is_err() {
                    release(self, &session, pressed_modifiers);
                    return Err(applied_error(
                        "PORTAL_INPUT_FAILED",
                        "the portal drag was interrupted",
                    ));
                }
                thread::sleep(step_delay);
            }
        }
        release(self, &session, pressed_modifiers);
        if cancelled {
            return Err(DriverError::cancelled());
        }
        Ok(json!({
            "effect": "confirmed",
            "route": "portal",
            "button": request.button.name(),
            "cursor": null,
        }))
    }

    pub(crate) fn scroll(&self, request: &ScrollRequest) -> Result<Value, DriverError> {
        if request.delivery_mode == DeliveryMode::Background {
            return Err(background_unavailable());
        }
        let session = self.ensure_session()?;
        ensure_point(&session, request.x, request.y)?;
        let multiplier = if request.page { 3i64 } else { 1i64 };
        let vertical = i64::from(request.scroll_y) * multiplier;
        let horizontal = i64::from(request.scroll_x) * multiplier;
        let mut clamped = false;
        let mut clamp = |value: i64| -> i32 {
            if value.abs() > MAX_SCROLL_STEPS {
                clamped = true;
                (value.signum() * MAX_SCROLL_STEPS) as i32
            } else {
                value as i32
            }
        };
        let vertical_steps = clamp(vertical);
        let horizontal_steps = clamp(horizontal);
        let mut applied = false;
        self.pointer_absolute(&session, request.x, request.y)
            .map_err(|error| portal_input_fail(error, applied))?;
        applied = true;
        if vertical_steps != 0 {
            self.pointer_axis_discrete(&session, 0, vertical_steps)
                .map_err(|error| portal_input_fail(error, applied))?;
        }
        if horizontal_steps != 0 {
            self.pointer_axis_discrete(&session, 1, horizontal_steps)
                .map_err(|error| portal_input_fail(error, applied))?;
        }
        let mut result = json!({"effect": "confirmed", "route": "portal"});
        if clamped {
            result["clamped"] = json!(true);
        }
        Ok(result)
    }

    pub(crate) fn type_text(
        &self,
        request: &TypeTextRequest,
        cancel: &AtomicBool,
    ) -> Result<Value, DriverError> {
        let session = self.ensure_session()?;
        let mut applied = false;
        for ch in request.text.chars() {
            if cancel.load(Ordering::SeqCst) {
                return Err(DriverError::cancelled());
            }
            if ch == '\r' {
                continue;
            }
            let keysym = match ch {
                '\n' => super::KS_RETURN,
                '\t' => super::KS_TAB,
                other => unicode_keysym(other),
            };
            if let Err(error) = self.keyboard_keysym(&session, keysym, true) {
                return Err(portal_input_fail(error, applied));
            }
            applied = true;
            if let Err(error) = self.keyboard_keysym(&session, keysym, false) {
                return Err(portal_input_fail(error, true));
            }
            thread::sleep(Duration::from_millis(TYPE_CHAR_DELAY_MS));
        }
        Ok(json!({
            "effect": "confirmed",
            "route": "portal",
            "chars": request.text.chars().count(),
        }))
    }

    pub(crate) fn press_key(&self, request: &PressKeyRequest) -> Result<Value, DriverError> {
        let session = self.ensure_session()?;
        let keysym = key_name_to_keysym(&request.key)
            .ok_or_else(|| rejected("INVALID_ARGUMENT", "unknown key name"))?;
        let mut keysyms = Vec::new();
        for modifier in &request.modifiers {
            keysyms.push(
                modifier_keysym(modifier)
                    .ok_or_else(|| rejected("INVALID_ARGUMENT", "unknown modifier"))?,
            );
        }
        keysyms.push(keysym);
        self.press_keysyms(&session, &keysyms)?;
        Ok(json!({
            "effect": "confirmed",
            "route": "portal",
            "key": request.key,
        }))
    }

    pub(crate) fn hotkey(&self, request: &HotkeyRequest) -> Result<Value, DriverError> {
        let session = self.ensure_session()?;
        let mut keysyms = Vec::with_capacity(request.keys.len());
        for key in &request.keys {
            keysyms.push(
                key_name_to_keysym(key)
                    .ok_or_else(|| rejected("INVALID_ARGUMENT", "unknown key name"))?,
            );
        }
        self.press_keysyms(&session, &keysyms)?;
        Ok(json!({
            "effect": "confirmed",
            "route": "portal",
            "keys": request.keys,
        }))
    }

    fn press_keysyms(&self, session: &InputSession, keysyms: &[u32]) -> Result<(), DriverError> {
        for (pressed, &keysym) in keysyms.iter().enumerate() {
            if let Err(error) = self.keyboard_keysym(session, keysym, true) {
                for &held in keysyms[..pressed].iter().rev() {
                    let _ = self.keyboard_keysym(session, held, false);
                }
                return Err(portal_input_fail(error, pressed > 0));
            }
        }
        thread::sleep(Duration::from_millis(35));
        for &keysym in keysyms.iter().rev() {
            if let Err(error) = self.keyboard_keysym(session, keysym, false) {
                return Err(portal_input_fail(error, true));
            }
        }
        Ok(())
    }
}

fn portal_listener(
    conn: Connection,
    responses: Arc<Mutex<HashMap<String, PortalResponse>>>,
    ready: Sender<Result<(), ()>>,
) {
    let rule = (|| -> Result<zbus::MatchRule<'_>, ()> {
        let builder = zbus::MatchRule::builder().msg_type(MessageType::Signal);
        let builder = builder
            .interface("org.freedesktop.portal.Request")
            .map_err(|_| ())?;
        let builder = builder.member("Response").map_err(|_| ())?;
        let builder = builder
            .path_namespace(REQUEST_PATH_PREFIX)
            .map_err(|_| ())?;
        Ok(builder.build())
    })();
    let Ok(rule) = rule else {
        let _ = ready.send(Err(()));
        return;
    };
    let mut iterator = match MessageIterator::for_match_rule(rule, &conn, Some(64)) {
        Ok(iterator) => iterator,
        Err(_) => {
            let _ = ready.send(Err(()));
            return;
        }
    };
    let _ = ready.send(Ok(()));
    loop {
        let next = iterator.next();
        let Some(Ok(message)) = next else {
            return;
        };
        let Some(path) = message.header().path().map(|path| path.to_string()) else {
            continue;
        };
        let Ok((code, results)) = message
            .body()
            .deserialize::<(u32, HashMap<String, OwnedValue>)>()
        else {
            continue;
        };
        if let Ok(mut map) = responses.lock() {
            if map.len() < 64 {
                map.insert(path, PortalResponse { code, results });
            }
        }
    }
}

fn check_response(response: PortalResponse) -> Result<HashMap<String, OwnedValue>, DriverError> {
    match response.code {
        0 => Ok(response.results),
        1 => Err(rejected(
            "PORTAL_DENIED",
            "the user cancelled or denied the portal request",
        )),
        _ => Err(rejected("PORTAL_DENIED", "the portal refused the request")),
    }
}

fn ensure_point(session: &InputSession, x: f64, y: f64) -> Result<(), DriverError> {
    if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 {
        return Err(rejected("INVALID_ARGUMENT", "point is outside the desktop"));
    }
    if x >= f64::from(session.width) || y >= f64::from(session.height) {
        return Err(rejected("INVALID_ARGUMENT", "point is outside the desktop"));
    }
    Ok(())
}

fn screen_size_from(width: u32, height: u32) -> ScreenSize {
    ScreenSize {
        width: f64::from(width),
        height: f64::from(height),
        scale_factor: 1.0,
        virtual_x: 0,
        virtual_y: 0,
        virtual_width: width.min(i32::MAX as u32) as i32,
        virtual_height: height.min(i32::MAX as u32) as i32,
    }
}

fn valid_stream_size(width: i32, height: i32) -> Option<(u32, u32)> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let pixels = i64::from(width) * i64::from(height);
    if pixels > MAX_CAPTURE_PIXELS {
        return None;
    }
    Some((width as u32, height as u32))
}

fn parse_stream_size(properties: &HashMap<String, OwnedValue>) -> Option<(u32, u32, bool)> {
    let mut logical = None;
    let mut size = None;
    for key in ["logical_size", "size"] {
        if let Some(value) = properties.get(key).and_then(|value| value.try_clone().ok()) {
            if let Ok((width, height)) = <(i32, i32)>::try_from(value) {
                if let Some((width, height)) = valid_stream_size(width, height) {
                    if key == "logical_size" {
                        logical = Some((width, height));
                    } else {
                        size = Some((width, height));
                    }
                }
            }
        }
    }
    logical
        .map(|(width, height)| (width, height, true))
        .or_else(|| size.map(|(width, height)| (width, height, false)))
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok()?;
            let value = u8::from_str_radix(hex, 16).ok()?;
            out.push(value);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path = if let Some(path) = rest.strip_prefix('/') {
        format!("/{path}")
    } else {
        let path = rest.strip_prefix("localhost/")?;
        format!("/{path}")
    };
    percent_decode(&path).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uri_conversion_handles_local_and_percent_encoding() {
        assert_eq!(
            uri_to_path("file:///tmp/ComGu%20shot.png"),
            Some(PathBuf::from("/tmp/ComGu shot.png"))
        );
        assert_eq!(
            uri_to_path("file://localhost/tmp/shot.png"),
            Some(PathBuf::from("/tmp/shot.png"))
        );
        assert_eq!(uri_to_path("doc:///tmp/shot.png"), None);
        assert_eq!(uri_to_path("file://remote/tmp/shot.png"), None);
    }

    #[test]
    fn percent_decoder_rejects_truncated_sequences() {
        assert_eq!(percent_decode("a%2").as_deref(), None);
        assert_eq!(percent_decode("a%zz").as_deref(), None);
        assert_eq!(percent_decode("a%2Fb").as_deref(), Some("a/b"));
    }

    #[test]
    fn response_codes_map_to_success_and_denied() {
        let ok = check_response(PortalResponse {
            code: 0,
            results: HashMap::new(),
        });
        assert!(ok.is_ok());
        let cancelled = check_response(PortalResponse {
            code: 1,
            results: HashMap::new(),
        })
        .unwrap_err();
        assert_eq!(cancelled.code, "PORTAL_DENIED");
        assert!(!cancelled.applied);
        let failed = check_response(PortalResponse {
            code: 2,
            results: HashMap::new(),
        })
        .unwrap_err();
        assert_eq!(failed.code, "PORTAL_DENIED");
    }

    #[test]
    fn stream_size_validation_rejects_zero_and_huge_sizes() {
        assert_eq!(valid_stream_size(1280, 800), Some((1280, 800)));
        assert_eq!(valid_stream_size(0, 800), None);
        assert_eq!(valid_stream_size(-5, 800), None);
        assert_eq!(valid_stream_size(100_000, 100_000), None);
    }

    #[test]
    fn input_points_must_be_inside_the_granted_stream() {
        let session = InputSession {
            handle: "/org/freedesktop/portal/desktop/session/1/test".to_string(),
            stream_node: 42,
            width: 1280,
            height: 800,
        };
        assert!(ensure_point(&session, 0.0, 0.0).is_ok());
        assert!(ensure_point(&session, 1279.5, 799.5).is_ok());
        assert_eq!(
            ensure_point(&session, 1280.0, 10.0).unwrap_err().code,
            "INVALID_ARGUMENT"
        );
        assert_eq!(
            ensure_point(&session, -1.0, 10.0).unwrap_err().code,
            "INVALID_ARGUMENT"
        );
    }

    #[test]
    fn screen_size_keeps_virtual_bounds_in_range() {
        let size = screen_size_from(1920, 1080);
        assert_eq!(size.width, 1920.0);
        assert_eq!(size.height, 1080.0);
        assert_eq!(size.virtual_width, 1920);
        assert_eq!(size.virtual_height, 1080);
    }
}
