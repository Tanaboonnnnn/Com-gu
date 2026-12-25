#![cfg(target_os = "linux")]

mod common;

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use x11rb::connection::Connection as X11Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, SelectionNotifyEvent,
    WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

const DRIVER: &str = env!("CARGO_BIN_EXE_comgu-cua-driver");
const SCREEN_WIDTH: u16 = 1280;
const SCREEN_HEIGHT: u16 = 800;
const WIN_X: i16 = 40;
const WIN_Y: i16 = 60;
const WIN_W: u16 = 320;
const WIN_H: u16 = 200;
const BACKGROUND_PIXEL: u32 = 0x0033_66cc;
const EXPECTED_RGBA: [u8; 4] = [0x33, 0x66, 0xcc, 0xff];

struct DriverProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    next_id: u64,
}

impl DriverProcess {
    fn spawn(display: Option<&str>, wayland: Option<&str>, invalid_bus: bool) -> Self {
        let mut command = Command::new(DRIVER);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("AT_SPI_BUS_ADDRESS");
        if let Some(display) = display {
            command.env("DISPLAY", display);
        }
        if let Some(wayland) = wayland {
            command.env("WAYLAND_DISPLAY", wayland);
        }
        if invalid_bus {
            command.env(
                "DBUS_SESSION_BUS_ADDRESS",
                "unix:path=/nonexistent/comgu-no-session-bus",
            );
        }
        let mut child = command.spawn().expect("spawn driver");
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("driver stdout");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if tx.send(line.trim_end().to_string()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        let driver = Self {
            child,
            stdin,
            lines: rx,
            next_id: 1,
        };
        let ready = driver.recv_json(Duration::from_secs(10));
        assert_eq!(ready["type"], json!("ready"));
        assert_eq!(ready["protocol"], json!(1));
        driver
    }

    fn send(&mut self, value: &Value) {
        let stdin = self.stdin.as_mut().expect("driver stdin");
        let mut line = serde_json::to_vec(value).unwrap();
        line.push(b'\n');
        stdin.write_all(&line).unwrap();
        stdin.flush().unwrap();
    }

    fn recv_json(&self, timeout: Duration) -> Value {
        let line = self.lines.recv_timeout(timeout).expect("driver frame");
        serde_json::from_str(&line).expect("valid driver frame")
    }

    fn request(&mut self, op: &str, payload: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"type": "execute", "id": id, "op": op, "payload": payload}));
        let frame = self.recv_json(Duration::from_secs(30));
        assert_eq!(frame["type"], json!("result"));
        assert_eq!(frame["id"], json!(id));
        frame
    }

    fn ok(&mut self, op: &str, payload: Value) -> Value {
        let frame = self.request(op, payload);
        assert_eq!(frame["ok"], json!(true), "operation failed: {frame}");
        frame["payload"].clone()
    }

    fn error(&mut self, op: &str, payload: Value) -> (String, bool) {
        let frame = self.request(op, payload);
        assert_eq!(frame["ok"], json!(false), "expected failure: {frame}");
        (
            frame["code"].as_str().expect("error code").to_string(),
            frame["applied"].as_bool().unwrap_or(false),
        )
    }

    fn shutdown(mut self) {
        self.send(&json!({"type": "shutdown"}));
        self.stdin.take();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for DriverProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Xvfb {
    child: Child,
    display: String,
}

impl Xvfb {
    fn start() -> Option<Self> {
        for number in 90..120 {
            if std::path::Path::new(&format!("/tmp/.X{number}-lock")).exists() {
                continue;
            }
            let display = format!(":{number}");
            let mut child = match Command::new("Xvfb")
                .args([
                    display.as_str(),
                    "-screen",
                    "0",
                    "1280x800x24",
                    // The readiness probe drops the last client before the test connects.
                    "-noreset",
                    "-nolisten",
                    "tcp",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(child) => child,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
                Err(_) => continue,
            };
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if let Ok(Some(_)) = child.try_wait() {
                    break;
                }
                if RustConnection::connect(Some(&display)).is_ok() {
                    return Some(Self { child, display });
                }
                if Instant::now() >= deadline {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        None
    }
}

impl Drop for Xvfb {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct TestWindow {
    conn: RustConnection,
    window: u32,
    clipboard_prop: Atom,
    root: u32,
}

fn intern(conn: &RustConnection, name: &[u8]) -> Atom {
    conn.intern_atom(false, name).unwrap().reply().unwrap().atom
}

fn create_test_window(display: &str) -> TestWindow {
    let (conn, screen_num) = RustConnection::connect(Some(display)).expect("connect test window");
    let root = conn.setup().roots[screen_num].root;
    let window = conn.generate_id().expect("window id");
    let aux = CreateWindowAux::new()
        .background_pixel(BACKGROUND_PIXEL)
        .event_mask(
            EventMask::STRUCTURE_NOTIFY
                | EventMask::EXPOSURE
                | EventMask::BUTTON_PRESS
                | EventMask::BUTTON_RELEASE
                | EventMask::POINTER_MOTION
                | EventMask::BUTTON_MOTION
                | EventMask::KEY_PRESS
                | EventMask::KEY_RELEASE
                | EventMask::PROPERTY_CHANGE
                | EventMask::FOCUS_CHANGE,
        );
    conn.create_window(
        0,
        window,
        root,
        WIN_X,
        WIN_Y,
        WIN_W,
        WIN_H,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &aux,
    )
    .expect("create test window");
    let wm_pid = intern(&conn, b"_NET_WM_PID");
    conn.change_property32(
        PropMode::REPLACE,
        window,
        wm_pid,
        AtomEnum::CARDINAL,
        &[std::process::id()],
    )
    .unwrap();
    let net_wm_name = intern(&conn, b"_NET_WM_NAME");
    let utf8 = intern(&conn, b"UTF8_STRING");
    conn.change_property8(
        PropMode::REPLACE,
        window,
        net_wm_name,
        utf8,
        b"ComGu X11 Test Window",
    )
    .unwrap();
    conn.change_property8(
        PropMode::REPLACE,
        window,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        b"comgu-test\0ComGuTest\0",
    )
    .unwrap();
    conn.map_window(window).unwrap();
    conn.sync().unwrap();
    thread::sleep(Duration::from_millis(80));
    let clipboard_prop = intern(&conn, b"COMGU_TEST_SELECTION");
    TestWindow {
        conn,
        window,
        clipboard_prop,
        root,
    }
}

impl TestWindow {
    fn drain_events(&self) -> Vec<Event> {
        let mut events = Vec::new();
        while let Ok(Some(event)) = self.conn.poll_for_event() {
            events.push(event);
        }
        events
    }

    fn wait_events(&self, timeout: Duration, ready: impl Fn(&[Event]) -> bool) -> Vec<Event> {
        let deadline = Instant::now() + timeout;
        let mut events = self.drain_events();
        while !ready(&events) {
            if Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(10));
            events.extend(self.drain_events());
        }
        events
    }

    fn wait_for_input_focus(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if let Ok(cookie) = self.conn.get_input_focus() {
                if let Ok(reply) = cookie.reply() {
                    if reply.focus == self.window {
                        return true;
                    }
                }
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn keysym_keycode(&self, keysym: u32) -> Option<u8> {
        let setup = self.conn.setup();
        let first = setup.min_keycode;
        let count = setup.max_keycode - setup.min_keycode + 1;
        let reply = self
            .conn
            .get_keyboard_mapping(first, count)
            .ok()?
            .reply()
            .ok()?;
        let per = usize::from(reply.keysyms_per_keycode);
        for row in 0..(reply.keysyms.len() / per) {
            if reply.keysyms[row * per] == keysym {
                return Some(first + row as u8);
            }
        }
        None
    }

    fn read_clipboard(&self) -> Vec<u8> {
        let clipboard = intern(&self.conn, b"CLIPBOARD");
        let utf8 = intern(&self.conn, b"UTF8_STRING");
        let incr = intern(&self.conn, b"INCR");
        let _ = self.conn.delete_property(self.window, self.clipboard_prop);
        self.conn
            .convert_selection(self.window, clipboard, utf8, self.clipboard_prop, 0u32)
            .unwrap();
        self.conn.flush().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut notified = false;
        while Instant::now() < deadline {
            match self.conn.poll_for_event() {
                Ok(Some(Event::SelectionNotify(notify))) => {
                    if notify.requestor == self.window && notify.property != 0 {
                        notified = true;
                        break;
                    }
                }
                Ok(Some(_)) => {}
                Ok(None) => thread::sleep(Duration::from_millis(2)),
                Err(error) => panic!("selection wait failed: {error}"),
            }
        }
        assert!(notified, "selection notify was not received");
        let reply = self
            .conn
            .get_property(
                false,
                self.window,
                self.clipboard_prop,
                AtomEnum::ANY,
                0,
                16,
            )
            .unwrap()
            .reply()
            .unwrap();
        if reply.type_ != incr {
            return reply.value;
        }
        self.conn
            .delete_property(self.window, self.clipboard_prop)
            .unwrap();
        self.conn.flush().unwrap();
        let mut collected = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let mut new_value = false;
            while let Ok(Some(event)) = self.conn.poll_for_event() {
                if let Event::PropertyNotify(notify) = event {
                    if notify.window == self.window
                        && notify.atom == self.clipboard_prop
                        && notify.state == x11rb::protocol::xproto::Property::NEW_VALUE
                    {
                        new_value = true;
                    }
                }
            }
            if !new_value {
                thread::sleep(Duration::from_millis(2));
                continue;
            }
            let reply = self
                .conn
                .get_property(
                    true,
                    self.window,
                    self.clipboard_prop,
                    AtomEnum::ANY,
                    0,
                    65536,
                )
                .unwrap()
                .reply()
                .unwrap();
            if reply.value.is_empty() {
                return collected;
            }
            collected.extend_from_slice(&reply.value);
            assert!(collected.len() <= 512 * 1024, "INCR transfer is bounded");
        }
        panic!("INCR transfer timed out");
    }
}

fn decode_png_rgba(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().expect("png header");
    let info = reader.info();
    let width = info.width;
    let height = info.height;
    assert_eq!(info.color_type, png::ColorType::Rgba);
    let mut buffer = vec![0u8; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut buffer).expect("png frame");
    buffer.truncate(frame.buffer_size());
    (width, height, buffer)
}

fn decode_capture_payload(payload: &Value) -> (u32, u32, Vec<u8>) {
    assert_eq!(payload["mime"], json!("image/png"));
    let width = payload["width"].as_u64().expect("width") as u32;
    let height = payload["height"].as_u64().expect("height") as u32;
    let bytes = common::base64_decode(payload["image_base64"].as_str().expect("image_base64"));
    let (png_width, png_height, rgba) = decode_png_rgba(&bytes);
    assert_eq!((png_width, png_height), (width, height));
    (width, height, rgba)
}

fn pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * width + x) as usize) * 4;
    [
        rgba[offset],
        rgba[offset + 1],
        rgba[offset + 2],
        rgba[offset + 3],
    ]
}

#[test]
fn linux_headless_display_paths_fail_closed() {
    let mut driver = DriverProcess::spawn(None, None, false);
    for (op, payload) in [
        ("observe", json!({"action": "list_windows"})),
        ("observe", json!({"action": "screenshot"})),
        ("observe", json!({"action": "get_desktop_state"})),
        ("observe", json!({"action": "get_screen_size"})),
        ("observe", json!({"action": "get_cursor_position"})),
        ("observe", json!({"action": "list_windows", "pid": 1})),
        ("control", json!({"action": "click", "x": 1, "y": 1})),
        ("clipboard_read", json!({})),
        ("clipboard_write", json!({"text": "x"})),
    ] {
        let (code, applied) = driver.error(op, payload);
        assert_eq!(code, "DISPLAY_UNAVAILABLE", "{op}");
        assert!(!applied);
    }
    let apps = driver.ok("observe", json!({"action": "list_apps"}));
    let list = apps["apps"].as_array().expect("apps array");
    assert!(
        list.iter()
            .any(|app| app["pid"].as_u64() == Some(u64::from(std::process::id())))
    );
    let waited = driver.ok("control", json!({"action": "wait", "ms": 5}));
    assert_eq!(waited["waited_ms"], json!(5));
    driver.shutdown();
}

#[test]
fn wayland_portal_fails_closed_when_unavailable() {
    let mut driver = DriverProcess::spawn(None, Some("wayland-99"), true);
    let (code, applied) = driver.error("observe", json!({"action": "screenshot"}));
    assert_eq!(code, "PORTAL_UNAVAILABLE");
    assert!(!applied);
    let (code, applied) = driver.error("observe", json!({"action": "list_windows"}));
    assert_eq!(code, "WAYLAND_WINDOW_UNAVAILABLE");
    assert!(!applied);
    let (code, applied) = driver.error("observe", json!({"action": "get_cursor_position"}));
    assert_eq!(code, "CURSOR_UNAVAILABLE");
    assert!(!applied);
    let (code, applied) = driver.error("clipboard_read", json!({}));
    assert_eq!(code, "CLIPBOARD_UNAVAILABLE");
    assert!(!applied);
    let (code, applied) = driver.error("observe", json!({"action": "get_screen_size"}));
    assert_eq!(code, "PORTAL_UNAVAILABLE");
    assert!(!applied);
    driver.shutdown();
}

#[test]
fn x11_backend_observe_control_and_clipboard_under_xvfb() {
    let Some(xvfb) = Xvfb::start() else {
        eprintln!("NOT_RUN: Xvfb binary is unavailable; skipping X11 backend test");
        return;
    };
    let display = xvfb.display.clone();
    let test_window = create_test_window(&display);
    let window_id = u64::from(test_window.window);
    let test_pid = u64::from(std::process::id());
    let mut driver = DriverProcess::spawn(Some(&display), None, false);

    // ---- observe: list_windows
    let listed = driver.ok(
        "observe",
        json!({"action": "list_windows", "pid": test_pid}),
    );
    let windows = listed["windows"].as_array().expect("windows array");
    let found = windows
        .iter()
        .find(|entry| entry["window_id"].as_u64() == Some(window_id))
        .expect("test window is listed");
    assert_eq!(found["pid"].as_u64(), Some(test_pid));
    assert_eq!(found["title"], json!("ComGu X11 Test Window"));
    assert_eq!(found["class"], json!("ComGuTest"));
    assert_eq!(found["rect"]["x"], json!(f64::from(WIN_X)));
    assert_eq!(found["rect"]["y"], json!(f64::from(WIN_Y)));
    assert_eq!(found["rect"]["width"], json!(f64::from(WIN_W)));
    assert_eq!(found["rect"]["height"], json!(f64::from(WIN_H)));
    assert_eq!(found["is_on_screen"], json!(true));

    // ---- observe: screen size and cursor
    let size = driver.ok("observe", json!({"action": "get_screen_size"}));
    assert_eq!(size["width"], json!(f64::from(SCREEN_WIDTH)));
    assert_eq!(size["height"], json!(f64::from(SCREEN_HEIGHT)));
    assert_eq!(size["virtual"]["width"], json!(SCREEN_WIDTH));
    let cursor = driver.ok("observe", json!({"action": "get_cursor_position"}));
    assert_eq!(cursor["available"], json!(true));

    // ---- observe: window screenshot pixels (kept in memory only)
    let shot = driver.ok(
        "observe",
        json!({"action": "screenshot", "target": {"window": window_id}}),
    );
    let (shot_width, shot_height, shot_rgba) = decode_capture_payload(&shot);
    assert_eq!(
        (shot_width, shot_height),
        (u32::from(WIN_W), u32::from(WIN_H))
    );
    assert_eq!(shot["origin"]["x"], json!(i64::from(WIN_X)));
    assert_eq!(shot["origin"]["y"], json!(i64::from(WIN_Y)));
    assert_eq!(pixel(&shot_rgba, shot_width, 10, 10), EXPECTED_RGBA);
    assert_eq!(
        pixel(&shot_rgba, shot_width, shot_width - 1, shot_height - 1),
        EXPECTED_RGBA
    );

    // ---- observe: desktop screenshot and state
    let screen = driver.ok(
        "observe",
        json!({"action": "screenshot", "target": "screen"}),
    );
    let (screen_shot_w, screen_shot_h, screen_rgba) = decode_capture_payload(&screen);
    assert!(screen_shot_w <= 1280 && screen_shot_h <= 800);
    assert_eq!(screen_shot_w, 1280);
    assert_eq!(screen_shot_h, 800);
    let window_pixel = pixel(
        &screen_rgba,
        screen_shot_w,
        WIN_X as u32 + 20,
        WIN_Y as u32 + 20,
    );
    assert_eq!(window_pixel, EXPECTED_RGBA);

    let desktop = driver.ok("observe", json!({"action": "get_desktop_state"}));
    assert_eq!(desktop["platform"], json!("linux"));
    assert_eq!(desktop["display"], json!("primary"));
    assert_eq!(desktop["screen_width"], json!(u64::from(SCREEN_WIDTH)));
    assert_eq!(desktop["screen_height"], json!(u64::from(SCREEN_HEIGHT)));
    assert_eq!(desktop["screenshot_mime_type"], json!("image/png"));
    let desktop_bytes = common::base64_decode(desktop["image_base64"].as_str().unwrap());
    let (desktop_w, desktop_h) = common::png_dimensions(&desktop_bytes);
    assert_eq!(
        desktop_w as u64,
        desktop["screenshot_width"].as_u64().unwrap()
    );
    assert_eq!(
        desktop_h as u64,
        desktop["screenshot_height"].as_u64().unwrap()
    );

    // ---- observe: list_apps and get_window_state
    let apps = driver.ok("observe", json!({"action": "list_apps"}));
    assert!(
        apps["apps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|app| app["pid"].as_u64() == Some(test_pid))
    );
    let state = driver.ok(
        "observe",
        json!({
            "action": "get_window_state",
            "window_id": window_id,
            "pid": test_pid,
            "max_elements": 20,
            "max_depth": 4,
            "timeout_ms": 500
        }),
    );
    assert_eq!(state["window_id"].as_u64(), Some(window_id));
    assert_eq!(state["pid"].as_u64(), Some(test_pid));
    assert_eq!(state["window_title"], json!("ComGu X11 Test Window"));
    assert!(state["snapshot_id"].as_str().unwrap_or("").starts_with('s'));
    assert!(state["elements"].is_array());
    assert_eq!(state["degraded"], json!(true));
    assert!(state["screenshot"]["mime"] == json!("image/png"));
    let state_shot = decode_capture_payload(&state["screenshot"]);
    assert_eq!(state_shot.0, u32::from(WIN_W));
    let (code, applied) = driver.error(
        "control",
        json!({
            "action": "click",
            "target": {"window": window_id},
            "element_token": "s00000001:0"
        }),
    );
    assert_eq!(code, "STALE_ELEMENT_TOKEN");
    assert!(!applied);

    // ---- control: focus, move, click, double click
    let _ = test_window.drain_events();
    let focused = driver.ok(
        "control",
        json!({"action": "focus_window", "window": window_id}),
    );
    assert_eq!(focused["focused"], json!(true));
    assert_eq!(focused["foreground"].as_u64(), Some(window_id));

    let target_x = i64::from(WIN_X) + i64::from(WIN_W / 2);
    let target_y = i64::from(WIN_Y) + i64::from(WIN_H / 2);
    let moved = driver.ok(
        "control",
        json!({"action": "move_cursor", "x": target_x, "y": target_y}),
    );
    assert_eq!(moved["effect"], json!("confirmed"));
    let cursor = driver.ok("observe", json!({"action": "get_cursor_position"}));
    assert!((cursor["x"].as_f64().unwrap() - target_x as f64).abs() <= 2.0);
    assert!((cursor["y"].as_f64().unwrap() - target_y as f64).abs() <= 2.0);

    let clicked = driver.ok(
        "control",
        json!({
            "action": "click",
            "target": {"window": window_id},
            "x": WIN_W / 2,
            "y": WIN_H / 2
        }),
    );
    assert_eq!(clicked["effect"], json!("confirmed"));
    assert_eq!(clicked["route"], json!("xtest"));
    let events = test_window.wait_events(Duration::from_secs(2), |events| {
        events
            .iter()
            .filter(|event| matches!(event, Event::ButtonPress(_)))
            .count()
            >= 1
    });
    let press = events
        .iter()
        .find_map(|event| match event {
            Event::ButtonPress(press) => Some(*press),
            _ => None,
        })
        .expect("button press event");
    assert_eq!(press.detail, 1);
    assert_eq!(i32::from(press.event_x), i32::from(WIN_W / 2));
    assert_eq!(i32::from(press.event_y), i32::from(WIN_H / 2));
    assert_eq!(i32::from(press.root_x), target_x as i32);
    assert_eq!(i32::from(press.root_y), target_y as i32);

    let _ = test_window.drain_events();
    let doubled = driver.ok(
        "control",
        json!({
            "action": "double_click",
            "target": {"window": window_id},
            "x": WIN_W / 2,
            "y": WIN_H / 2
        }),
    );
    assert_eq!(doubled["effect"], json!("confirmed"));
    let events = test_window.wait_events(Duration::from_secs(2), |events| {
        events
            .iter()
            .filter(|event| matches!(event, Event::ButtonPress(_)))
            .count()
            >= 2
    });
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, Event::ButtonPress(_)))
            .count(),
        2
    );

    // ---- control: background click, scroll, drag
    let _ = test_window.drain_events();
    let background = driver.ok(
        "control",
        json!({
            "action": "click",
            "target": {"window": window_id},
            "x": 120,
            "y": 80,
            "delivery_mode": "background"
        }),
    );
    assert_eq!(background["route"], json!("send_event"));
    let events = test_window.wait_events(Duration::from_secs(2), |events| {
        events
            .iter()
            .filter(|event| matches!(event, Event::ButtonPress(_)))
            .count()
            >= 1
    });
    if !events
        .iter()
        .any(|event| matches!(event, Event::ButtonPress(_)))
    {
        let attributes = test_window
            .conn
            .get_window_attributes(test_window.window)
            .ok()
            .and_then(|cookie| cookie.reply().ok());
        eprintln!("background click response: {background}");
        eprintln!("test window attributes: {attributes:?}");
        eprintln!("events observed: {events:?}");
    }
    let press = events
        .iter()
        .find_map(|event| match event {
            Event::ButtonPress(press) => Some(*press),
            _ => None,
        })
        .expect("background button press event");
    assert_eq!(i32::from(press.event_x), 120);
    assert_eq!(i32::from(press.event_y), 80);

    let _ = test_window.drain_events();
    let scrolled = driver.ok(
        "control",
        json!({
            "action": "scroll",
            "target": {"window": window_id},
            "x": WIN_W / 2,
            "y": WIN_H / 2,
            "direction": "down",
            "amount": 2
        }),
    );
    assert_eq!(scrolled["effect"], json!("confirmed"));
    let events = test_window.wait_events(Duration::from_secs(2), |events| {
        events
            .iter()
            .filter(|event| matches!(event, Event::ButtonPress(press) if press.detail == 5))
            .count()
            >= 2
    });
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, Event::ButtonPress(press) if press.detail == 5))
            .count(),
        2
    );

    let _ = test_window.drain_events();
    let dragged = driver.ok(
        "control",
        json!({
            "action": "drag",
            "target": {"window": window_id},
            "from_x": 40.0,
            "from_y": 40.0,
            "to_x": 160.0,
            "to_y": 120.0,
            "duration_ms": 120,
            "steps": 8
        }),
    );
    assert_eq!(dragged["effect"], json!("confirmed"));
    let events = test_window.wait_events(Duration::from_secs(2), |events| {
        events
            .iter()
            .any(|event| matches!(event, Event::MotionNotify(_)))
            && events
                .iter()
                .any(|event| matches!(event, Event::ButtonPress(press) if press.detail == 1))
            && events
                .iter()
                .any(|event| matches!(event, Event::ButtonRelease(release) if release.detail == 1))
    });
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::ButtonPress(press) if press.detail == 1))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::ButtonRelease(release) if release.detail == 1))
    );

    // ---- control: press_key, hotkey, type_text
    let _ = test_window.drain_events();
    let pressed = driver.ok("control", json!({"action": "press_key", "key": "a"}));
    assert_eq!(pressed["effect"], json!("confirmed"));
    let expected_a = test_window
        .keysym_keycode(b'a' as u32)
        .expect("keycode for a");
    let events = test_window.wait_events(Duration::from_secs(2), |events| {
        events
            .iter()
            .any(|event| matches!(event, Event::KeyPress(press) if press.detail == expected_a))
            && events.iter().any(
                |event| matches!(event, Event::KeyRelease(press) if press.detail == expected_a),
            )
    });
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::KeyPress(press) if press.detail == expected_a))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::KeyRelease(press) if press.detail == expected_a))
    );

    let _ = test_window.drain_events();
    let hotkey = driver.ok(
        "control",
        json!({"action": "hotkey", "keys": ["ctrl", "a"]}),
    );
    assert_eq!(hotkey["effect"], json!("confirmed"));
    let control_key = test_window
        .keysym_keycode(0xffe3)
        .expect("keycode for Control_L");
    let events = test_window.wait_events(Duration::from_secs(2), |events| {
        events
            .iter()
            .any(|event| matches!(event, Event::KeyPress(press) if press.detail == control_key))
            && events
                .iter()
                .any(|event| matches!(event, Event::KeyPress(press) if press.detail == expected_a))
            && events.iter().any(
                |event| matches!(event, Event::KeyRelease(press) if press.detail == expected_a),
            )
            && events.iter().any(
                |event| matches!(event, Event::KeyRelease(press) if press.detail == control_key),
            )
    });
    let pressed_keys: Vec<u8> = events
        .iter()
        .filter_map(|event| match event {
            Event::KeyPress(press) => Some(press.detail),
            _ => None,
        })
        .collect();
    assert!(pressed_keys.contains(&control_key));
    assert!(pressed_keys.contains(&expected_a));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::KeyRelease(press) if press.detail == expected_a)),
        "hotkey did not release the a key"
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::KeyRelease(press) if press.detail == control_key)),
        "hotkey did not release the control key"
    );

    let _ = test_window.drain_events();
    assert!(
        test_window.wait_for_input_focus(Duration::from_secs(2)),
        "test window did not hold the input focus before typing"
    );
    let typed = driver.ok(
        "control",
        json!({"action": "type_text", "text": "ab\n", "target": {"window": window_id}}),
    );
    assert_eq!(typed["effect"], json!("confirmed"));
    assert_eq!(typed["chars"], json!(3));
    let expected_b = test_window
        .keysym_keycode(b'b' as u32)
        .expect("keycode for b");
    let return_key = test_window
        .keysym_keycode(0xff0d)
        .expect("keycode for Return");
    let events = test_window.wait_events(Duration::from_secs(3), |events| {
        events
            .iter()
            .filter(|event| matches!(event, Event::KeyPress(_)))
            .count()
            >= 3
    });
    let typed_keys: Vec<u8> = events
        .iter()
        .filter_map(|event| match event {
            Event::KeyPress(press) => Some(press.detail),
            _ => None,
        })
        .collect();
    assert_eq!(
        typed_keys.len(),
        3,
        "typed keycodes: {typed_keys:?} (expected [{expected_a}, {expected_b}, {return_key}])"
    );
    assert_eq!(typed_keys[0], expected_a, "typed keycodes: {typed_keys:?}");
    assert_eq!(typed_keys[1], expected_b, "typed keycodes: {typed_keys:?}");
    assert_eq!(typed_keys[2], return_key, "typed keycodes: {typed_keys:?}");

    let _ = test_window.drain_events();
    let unicode = driver.ok(
        "control",
        json!({"action": "type_text", "text": "éé", "target": {"window": window_id}}),
    );
    assert_eq!(unicode["effect"], json!("confirmed"));
    assert_eq!(unicode["chars"], json!(2));
    let events = test_window.wait_events(Duration::from_secs(3), |events| {
        events
            .iter()
            .filter(|event| matches!(event, Event::KeyPress(_)))
            .count()
            >= 2
    });
    let unicode_keys: Vec<u8> = events
        .iter()
        .filter_map(|event| match event {
            Event::KeyPress(press) => Some(press.detail),
            _ => None,
        })
        .collect();
    assert_eq!(unicode_keys.len(), 2);
    assert_eq!(unicode_keys[0], unicode_keys[1]);
    assert_ne!(unicode_keys[0], expected_a);
    assert_ne!(unicode_keys[0], expected_b);
    assert_ne!(unicode_keys[0], return_key);
    let spare = unicode_keys[0];
    let mapping = test_window
        .conn
        .get_keyboard_mapping(spare, 1)
        .expect("keyboard mapping request")
        .reply()
        .expect("keyboard mapping reply");
    assert!(
        mapping.keysyms.iter().all(|&keysym| keysym == 0),
        "borrowed spare keycode {spare} was not restored: {:?}",
        mapping.keysyms
    );

    // ---- control: set_window_frame readback
    let framed = driver.ok(
        "control",
        json!({
            "action": "set_window_frame",
            "window_id": window_id,
            "pid": test_pid,
            "x": 100,
            "y": 120,
            "width": 360,
            "height": 240
        }),
    );
    assert_eq!(framed["effect"], json!("confirmed"));
    assert_eq!(framed["bounds"]["x"], json!(100));
    assert_eq!(framed["bounds"]["y"], json!(120));
    assert_eq!(framed["bounds"]["width"], json!(360));
    assert_eq!(framed["bounds"]["height"], json!(240));
    assert_eq!(framed["route"], json!("moveresize_window"));

    // ---- clipboard: write, X11-side read, INCR, driver read, external owner
    let unique = format!(
        "comgu-cua-driver-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    );
    let written = driver.ok("clipboard_write", json!({"text": unique}));
    assert_eq!(written["ok"], json!(true));
    assert_eq!(written["written_type"], json!("text"));
    assert_eq!(test_window.read_clipboard(), unique.as_bytes());
    let read = driver.ok("clipboard_read", json!({}));
    assert_eq!(read["text"], json!(unique));

    let large = format!("comgu-large-{}", "x".repeat(70_000));
    let written = driver.ok("clipboard_write", json!({"text": large}));
    assert_eq!(written["ok"], json!(true));
    let observed = test_window.read_clipboard();
    assert_eq!(observed.len(), large.len());
    assert_eq!(observed, large.as_bytes());
    let read = driver.ok("clipboard_read", json!({}));
    let read_text = read["text"].as_str().unwrap_or("");
    assert_eq!(read_text.chars().count(), 64_000);
    assert!(large.starts_with(read_text));

    let external_text = "external-clipboard-text";
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let (ready_tx, ready_rx) = mpsc::channel::<()>();
    let external_display = display.clone();
    let external = thread::spawn(move || {
        let Ok((conn, screen_num)) = RustConnection::connect(Some(&external_display)) else {
            return;
        };
        let root = conn.setup().roots[screen_num].root;
        let window = conn.generate_id().expect("external window id");
        conn.create_window(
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
            &CreateWindowAux::new(),
        )
        .unwrap();
        let clipboard = intern(&conn, b"CLIPBOARD");
        let utf8 = intern(&conn, b"UTF8_STRING");
        conn.set_selection_owner(window, clipboard, 0u32).unwrap();
        conn.sync().unwrap();
        let _ = ready_tx.send(());
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && stop_rx.try_recv().is_err() {
            match conn.poll_for_event() {
                Ok(Some(Event::SelectionRequest(request))) => {
                    let property = if request.property == 0 {
                        request.target
                    } else {
                        request.property
                    };
                    conn.change_property8(
                        PropMode::REPLACE,
                        request.requestor,
                        property,
                        utf8,
                        external_text.as_bytes(),
                    )
                    .unwrap();
                    let notify = SelectionNotifyEvent {
                        response_type: x11rb::protocol::xproto::SELECTION_NOTIFY_EVENT,
                        sequence: 0,
                        time: request.time,
                        requestor: request.requestor,
                        selection: request.selection,
                        target: request.target,
                        property,
                    };
                    conn.send_event(false, request.requestor, EventMask::NO_EVENT, notify)
                        .unwrap();
                    conn.flush().unwrap();
                }
                Ok(Some(_)) | Ok(None) => thread::sleep(Duration::from_millis(2)),
                Err(_) => break,
            }
        }
    });
    let _ = ready_rx.recv_timeout(Duration::from_secs(5));
    thread::sleep(Duration::from_millis(120));
    let read = driver.ok("clipboard_read", json!({}));
    assert_eq!(read["text"], json!(external_text));
    let _ = stop_tx.send(());
    let _ = external.join();

    // ---- control: wait and sessions
    let waited = driver.ok("control", json!({"action": "wait", "ms": 10}));
    assert_eq!(waited["waited_ms"], json!(10));
    let started = driver.ok(
        "observe",
        json!({"action": "start_session", "session": "xvfb-run"}),
    );
    assert_eq!(started["active"], json!(true));
    let ended = driver.ok(
        "control",
        json!({"action": "end_session", "session": "xvfb-run"}),
    );
    assert_eq!(ended["active"], json!(false));

    driver.shutdown();
    let _ = test_window.root;
}
