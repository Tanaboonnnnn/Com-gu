use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use comgu_cua_adapter::capability::CapabilitySet;
use comgu_cua_adapter::protocol::{DriverFrame, PROTOCOL_VERSION};
use serde_json::{Value, json};

const DRIVER: &str = env!("CARGO_BIN_EXE_comgu-cua-driver");

struct DriverProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
}

impl DriverProcess {
    fn spawn() -> Self {
        Self::spawn_with(|_| {})
    }

    fn spawn_with(configure: impl FnOnce(&mut Command)) -> Self {
        let mut command = Command::new(DRIVER);
        configure(&mut command);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn driver");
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
        Self {
            child,
            stdin,
            lines: rx,
        }
    }

    fn send(&mut self, value: &Value) {
        let stdin = self.stdin.as_mut().expect("driver stdin");
        let mut line = serde_json::to_vec(value).unwrap();
        line.push(b'\n');
        stdin.write_all(&line).unwrap();
        stdin.flush().unwrap();
    }

    fn send_raw(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().expect("driver stdin");
        stdin.write_all(line.as_bytes()).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
    }

    fn recv_line(&self, timeout: Duration) -> String {
        self.lines
            .recv_timeout(timeout)
            .expect("driver frame within timeout")
    }

    fn recv_frame(&self, timeout: Duration) -> DriverFrame {
        let line = self.recv_line(timeout);
        serde_json::from_str(&line).unwrap_or_else(|error| panic!("invalid driver frame: {error}"))
    }

    fn recv_result(
        &self,
        timeout: Duration,
    ) -> (u64, bool, Option<bool>, bool, Option<String>, Option<Value>) {
        match self.recv_frame(timeout) {
            DriverFrame::JobResult {
                id,
                ok,
                applied,
                cancelled,
                code,
                error: _,
                payload,
            } => (id, ok, applied, cancelled, code, payload),
            other => panic!("expected result frame, got {other:?}"),
        }
    }

    fn close_stdin(&mut self) {
        self.stdin.take();
    }

    fn wait_exit(&mut self, timeout: Duration) -> Option<i32> {
        let start = Instant::now();
        loop {
            match self.child.try_wait().unwrap() {
                Some(status) => return status.code(),
                None if start.elapsed() >= timeout => return None,
                None => thread::sleep(Duration::from_millis(20)),
            }
        }
    }
}

impl Drop for DriverProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn handshake_ping_pong_and_shutdown() {
    let mut driver = DriverProcess::spawn();
    match driver.recv_frame(Duration::from_secs(5)) {
        DriverFrame::Ready {
            protocol,
            capabilities,
        } => {
            assert_eq!(protocol, PROTOCOL_VERSION);
            assert_eq!(capabilities, comgu_cua_driver::platform::capabilities());
        }
        other => panic!("expected ready, got {other:?}"),
    }
    driver.send(&json!({"type": "ping", "id": 7}));
    assert_eq!(
        driver.recv_frame(Duration::from_secs(5)),
        DriverFrame::Pong { id: 7 }
    );
    driver.send(&json!({"type": "shutdown"}));
    assert_eq!(driver.wait_exit(Duration::from_secs(5)), Some(0));
}

#[cfg(target_os = "linux")]
#[test]
fn linux_ready_reports_the_selected_backend_without_a_gui_probe() {
    // Fake display labels are intentional: the handshake describes implemented
    // routes in the selected session, not successful consent or GUI access.
    let cases = [
        ("", "", CapabilitySet::NONE),
        (
            "",
            "mock-wayland-0",
            CapabilitySet::SCREEN.union(CapabilitySet::CONTROL),
        ),
        (":123", "", CapabilitySet::ALL),
        (":123", "mock-wayland-0", CapabilitySet::ALL),
    ];
    for (display, wayland, expected) in cases {
        let mut driver = DriverProcess::spawn_with(|command| {
            command
                .env("DISPLAY", display)
                .env("WAYLAND_DISPLAY", wayland);
        });
        assert_eq!(
            driver.recv_frame(Duration::from_secs(5)),
            DriverFrame::Ready {
                protocol: PROTOCOL_VERSION,
                capabilities: expected,
            },
            "DISPLAY={display:?}, WAYLAND_DISPLAY={wayland:?}"
        );
        driver.send(&json!({"type": "shutdown"}));
        assert_eq!(driver.wait_exit(Duration::from_secs(5)), Some(0));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn wayland_unsupported_routes_return_explicit_no_effect_refusals() {
    let mut driver = DriverProcess::spawn_with(|command| {
        command
            .env_remove("DISPLAY")
            .env("WAYLAND_DISPLAY", "mock-wayland-0");
    });
    assert_eq!(
        driver.recv_frame(Duration::from_secs(5)),
        DriverFrame::Ready {
            protocol: PROTOCOL_VERSION,
            capabilities: CapabilitySet::SCREEN.union(CapabilitySet::CONTROL),
        },
    );
    // No actual GUI call, portal consent or clipboard access occurs: these
    // routes are structurally unsupported by the Wayland implementation.
    for (id, (op, payload, refusal)) in [
        (
            "observe",
            json!({"action": "list_windows"}),
            "WAYLAND_WINDOW_UNAVAILABLE",
        ),
        (
            "control",
            json!({"action": "focus", "window": 101}),
            "WAYLAND_WINDOW_UNAVAILABLE",
        ),
        (
            "observe",
            json!({"action": "screenshot", "target": {"window": 101}}),
            "WAYLAND_WINDOW_UNAVAILABLE",
        ),
        (
            "observe",
            json!({"action": "get_window_state", "window_id": 101, "include_screenshot": true}),
            "WAYLAND_WINDOW_UNAVAILABLE",
        ),
        (
            "control",
            json!({"action": "click", "target": {"window": 101}, "x": 10, "y": 10}),
            "WAYLAND_WINDOW_UNAVAILABLE",
        ),
        ("clipboard_read", json!({}), "CLIPBOARD_UNAVAILABLE"),
        (
            "clipboard_write",
            json!({"text": "synthetic"}),
            "CLIPBOARD_UNAVAILABLE",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        driver.send(&json!({"type": "execute", "id": id, "op": op, "payload": payload}));
        let (returned_id, ok, applied, cancelled, code, payload) =
            driver.recv_result(Duration::from_secs(5));
        assert_eq!(returned_id, id as u64);
        assert!(!ok);
        assert_eq!(applied, Some(false));
        assert!(!cancelled);
        assert_eq!(code.as_deref(), Some(refusal));
        assert!(payload.is_none());
    }
    driver.send(&json!({"type": "ping", "id": 101}));
    assert_eq!(
        driver.recv_frame(Duration::from_secs(5)),
        DriverFrame::Pong { id: 101 }
    );
    driver.send(&json!({"type": "shutdown"}));
    assert_eq!(driver.wait_exit(Duration::from_secs(5)), Some(0));
}

#[test]
fn unknown_op_and_invalid_payload_are_rejected_without_crashing() {
    let mut driver = DriverProcess::spawn();
    let _ = driver.recv_frame(Duration::from_secs(5));

    driver.send(&json!({"type": "execute", "id": 1, "op": "fly", "payload": {}}));
    let (id, ok, applied, cancelled, code, payload) = driver.recv_result(Duration::from_secs(5));
    assert_eq!(id, 1);
    assert!(!ok);
    assert_eq!(applied, Some(false));
    assert!(!cancelled);
    assert_eq!(code.as_deref(), Some("INVALID_ARGUMENT"));
    assert!(payload.is_none());

    driver.send(&json!({
        "type": "execute",
        "id": 2,
        "op": "observe",
        "payload": {"action": "teleport"}
    }));
    let (id, ok, applied, _, code, _) = driver.recv_result(Duration::from_secs(5));
    assert_eq!(id, 2);
    assert!(!ok);
    assert_eq!(applied, Some(false));
    assert_eq!(code.as_deref(), Some("INVALID_ARGUMENT"));

    driver.send(&json!({
        "type": "execute",
        "id": 3,
        "op": "control",
        "payload": {"action": "click", "x": 1}
    }));
    let (id, ok, applied, _, code, _) = driver.recv_result(Duration::from_secs(5));
    assert_eq!(id, 3);
    assert!(!ok);
    assert_eq!(applied, Some(false));
    assert_eq!(code.as_deref(), Some("INVALID_ARGUMENT"));

    driver.send(&json!({
        "type": "execute",
        "id": 4,
        "op": "control",
        "payload": {"action": "wait", "ms": 5}
    }));
    let (id, ok, applied, cancelled, code, payload) = driver.recv_result(Duration::from_secs(5));
    assert_eq!(id, 4);
    assert!(ok);
    assert_eq!(applied, Some(true));
    assert!(!cancelled);
    assert!(code.is_none());
    assert_eq!(payload.unwrap()["waited_ms"], json!(5));

    driver.send(&json!({"type": "ping", "id": 5}));
    assert_eq!(
        driver.recv_frame(Duration::from_secs(5)),
        DriverFrame::Pong { id: 5 }
    );
    driver.send(&json!({"type": "shutdown"}));
    assert_eq!(driver.wait_exit(Duration::from_secs(5)), Some(0));
}

#[test]
fn coordinate_space_without_a_prior_capture_is_refused() {
    let mut driver = DriverProcess::spawn();
    let _ = driver.recv_frame(Duration::from_secs(5));
    driver.send(&json!({
        "type": "execute",
        "id": 30,
        "op": "control",
        "payload": {
            "action": "click",
            "x": 10,
            "y": 20,
            "coordinate_space": {"width": 100, "height": 100}
        }
    }));
    let (id, ok, applied, cancelled, code, payload) = driver.recv_result(Duration::from_secs(5));
    assert_eq!(id, 30);
    assert!(!ok);
    assert_eq!(applied, Some(false));
    assert!(!cancelled);
    assert_eq!(code.as_deref(), Some("SCREENSHOT_CONTEXT_MISSING"));
    assert!(payload.is_none());
    driver.send(&json!({"type": "shutdown"}));
    assert_eq!(driver.wait_exit(Duration::from_secs(5)), Some(0));
}

#[test]
fn malformed_and_unknown_field_frames_are_ignored() {
    let mut driver = DriverProcess::spawn();
    let _ = driver.recv_frame(Duration::from_secs(5));
    driver.send_raw("not json");
    driver.send_raw(r#"{"type":"ping","id":1,"extra":true}"#);
    driver.send_raw(r#"{"type":"bogus"}"#);
    driver.send(&json!({"type": "ping", "id": 2}));
    assert_eq!(
        driver.recv_frame(Duration::from_secs(5)),
        DriverFrame::Pong { id: 2 }
    );
    driver.send(&json!({"type": "shutdown"}));
    assert_eq!(driver.wait_exit(Duration::from_secs(5)), Some(0));
}

#[test]
fn cancel_stops_an_in_flight_wait() {
    let mut driver = DriverProcess::spawn();
    let _ = driver.recv_frame(Duration::from_secs(5));
    driver.send(&json!({
        "type": "execute",
        "id": 10,
        "op": "control",
        "payload": {"action": "wait", "ms": 5000}
    }));
    thread::sleep(Duration::from_millis(80));
    driver.send(&json!({"type": "cancel", "id": 10}));
    let started = Instant::now();
    let (id, ok, applied, cancelled, code, payload) = driver.recv_result(Duration::from_secs(3));
    assert_eq!(id, 10);
    assert!(!ok);
    assert_eq!(applied, Some(false));
    assert!(cancelled);
    assert_eq!(code.as_deref(), Some("CANCELLED"));
    assert!(payload.is_none());
    assert!(started.elapsed() < Duration::from_secs(2));
    driver.send(&json!({"type": "ping", "id": 11}));
    assert_eq!(
        driver.recv_frame(Duration::from_secs(5)),
        DriverFrame::Pong { id: 11 }
    );
    driver.send(&json!({"type": "shutdown"}));
    assert_eq!(driver.wait_exit(Duration::from_secs(5)), Some(0));
}

#[test]
fn second_execute_while_busy_is_rejected() {
    let mut driver = DriverProcess::spawn();
    let _ = driver.recv_frame(Duration::from_secs(5));
    driver.send(&json!({
        "type": "execute",
        "id": 20,
        "op": "control",
        "payload": {"action": "wait", "ms": 300}
    }));
    thread::sleep(Duration::from_millis(30));
    driver.send(&json!({
        "type": "execute",
        "id": 21,
        "op": "control",
        "payload": {"action": "wait", "ms": 0}
    }));
    let mut saw_busy = false;
    let mut saw_done = false;
    for _ in 0..2 {
        let (id, ok, applied, cancelled, code, _) = driver.recv_result(Duration::from_secs(5));
        if id == 21 {
            assert!(!ok);
            assert_eq!(applied, Some(false));
            assert!(!cancelled);
            assert_eq!(code.as_deref(), Some("BUSY"));
            saw_busy = true;
        } else if id == 20 {
            assert!(ok);
            saw_done = true;
        }
    }
    assert!(saw_busy && saw_done);
    driver.send(&json!({"type": "shutdown"}));
    assert_eq!(driver.wait_exit(Duration::from_secs(5)), Some(0));
}

#[test]
fn stdin_eof_exits_cleanly() {
    let mut driver = DriverProcess::spawn();
    let _ = driver.recv_frame(Duration::from_secs(5));
    driver.close_stdin();
    assert_eq!(driver.wait_exit(Duration::from_secs(5)), Some(0));
}
