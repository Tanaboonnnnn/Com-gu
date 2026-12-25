mod common;

use std::sync::Arc;
#[cfg(windows)]
use std::time::Duration;

use comgu_cua_adapter::{
    AdapterConfig, Authorizer, CapabilitySet, CuaAdapter, CuaError, GrantTable, GuiRequest,
    LifecycleConfig, Operation, SidecarCommand,
};
#[cfg(windows)]
use serde_json::Value;
use serde_json::json;

static GUI_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn gui_test_guard() -> std::sync::MutexGuard<'static, ()> {
    GUI_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn driver_command() -> SidecarCommand {
    SidecarCommand::new(env!("CARGO_BIN_EXE_comgu-cua-driver"))
}

fn fast_config() -> AdapterConfig {
    AdapterConfig {
        lifecycle: LifecycleConfig {
            idle_ms: 10_000,
            startup_ms: 10_000,
            job_ms: 10_000,
            cancel_grace_ms: 500,
            stop_ms: 2_000,
            recovery_backoff_ms: 50,
            max_pending: 16,
        },
        health_interval_ms: 10_000,
        health_timeout_ms: 1_000,
        ..AdapterConfig::default()
    }
}

fn adapter() -> CuaAdapter {
    adapter_with_command(driver_command())
}

fn adapter_with_command(command: SidecarCommand) -> CuaAdapter {
    let authorizer: Arc<dyn Authorizer> = Arc::new(|_: &GuiRequest| Ok(()));
    let grants = Arc::new(GrantTable::new(CapabilitySet::ALL));
    CuaAdapter::new(fast_config(), command, authorizer, grants).expect("adapter")
}

#[cfg(windows)]
fn observe(adapter: &CuaAdapter, payload: Value) -> Value {
    adapter
        .execute(GuiRequest::new(Operation::Observe, payload))
        .expect("observe")
        .payload
}

#[cfg(windows)]
fn control(adapter: &CuaAdapter, payload: Value) -> Value {
    adapter
        .execute(GuiRequest::new(Operation::Control, payload))
        .expect("control")
        .payload
}

#[cfg(windows)]
fn control_retrying_focus(adapter: &CuaAdapter, payload: Value) -> Value {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        match adapter.execute(GuiRequest::new(Operation::Control, payload.clone())) {
            Ok(response) => return response.payload,
            Err(CuaError::DriverRejected { code, .. })
                if code == "FOCUS_FAILED" && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => panic!("control: {error:?}"),
        }
    }
}

#[cfg(windows)]
fn clipboard_read(adapter: &CuaAdapter) -> Value {
    adapter
        .execute(GuiRequest::new(Operation::ClipboardRead, json!({})))
        .expect("clipboard read")
        .payload
}

#[cfg(windows)]
fn clipboard_write(adapter: &CuaAdapter, text: &str) -> Value {
    adapter
        .execute(GuiRequest::new(
            Operation::ClipboardWrite,
            json!({"text": text}),
        ))
        .expect("clipboard write")
        .payload
}

#[cfg(windows)]
fn assert_png_payload(payload: &Value) {
    assert_eq!(payload["mime"], json!("image/png"));
    let width = payload["width"].as_u64().expect("width") as u32;
    let height = payload["height"].as_u64().expect("height") as u32;
    assert!(width > 0 && height > 0);
    let encoded = payload["image_base64"].as_str().expect("image_base64");
    let bytes = common::base64_decode(encoded);
    let (png_width, png_height) = common::png_dimensions(&bytes);
    assert_eq!((png_width, png_height), (width, height));
    let decoder = png::Decoder::new(std::io::Cursor::new(&bytes));
    let reader = decoder.read_info().expect("PNG header");
    assert_eq!(reader.info().width, width);
    assert_eq!(reader.info().height, height);
}

#[test]
fn adapter_handshake_with_real_driver() {
    let _guard = gui_test_guard();
    let adapter = adapter();
    let result = adapter.execute(GuiRequest::new(
        Operation::Observe,
        json!({"action": "list_windows"}),
    ));
    #[cfg(windows)]
    {
        let response = result.expect("list_windows on windows");
        assert!(response.payload["windows"].is_array());
    }
    #[cfg(target_os = "linux")]
    {
        let display_set = std::env::var_os("DISPLAY").is_some_and(|value| !value.is_empty());
        let wayland_set =
            std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty());
        match result {
            Ok(response) => {
                assert!(display_set, "list_windows succeeded without DISPLAY");
                assert!(response.payload["windows"].is_array());
            }
            Err(CuaError::Refused(comgu_cua_adapter::Refusal::UnsupportedByDriver(missing)))
                if !display_set && !wayland_set =>
            {
                assert_eq!(missing, CapabilitySet::SCREEN);
            }
            Err(CuaError::DriverRejected { code, .. }) => {
                if !display_set && wayland_set {
                    assert_eq!(code, "WAYLAND_WINDOW_UNAVAILABLE");
                } else {
                    assert_eq!(code, "DISPLAY_UNAVAILABLE");
                }
            }
            other => panic!("expected a list_windows result, got {other:?}"),
        }
    }
    #[cfg(target_os = "macos")]
    {
        match result {
            Ok(response) => assert!(response.payload["windows"].is_array()),
            Err(CuaError::DriverRejected { code, .. })
                if code == "ACCESSIBILITY_PERMISSION_DENIED" =>
            {
                println!(
                    "NOT_RUN macos list_windows through adapter: Accessibility is not granted on this host"
                );
            }
            other => panic!(
                "expected list_windows or ACCESSIBILITY_PERMISSION_DENIED on macOS, got {other:?}"
            ),
        }
    }
    adapter.shutdown().expect("shutdown");
}

#[cfg(target_os = "linux")]
#[test]
fn wayland_adapter_refuses_clipboard_before_dispatch_and_remains_usable() {
    use comgu_cua_adapter::Refusal;

    let adapter = adapter_with_command(
        driver_command()
            .env("DISPLAY", "")
            .env("WAYLAND_DISPLAY", "mock-wayland-0"),
    );
    for (operation, payload, missing) in [
        (
            Operation::ClipboardRead,
            json!({}),
            CapabilitySet::CLIPBOARD_READ,
        ),
        (
            Operation::ClipboardWrite,
            json!({"text": "synthetic"}),
            CapabilitySet::CLIPBOARD_WRITE,
        ),
    ] {
        let denied = adapter
            .execute(GuiRequest::new(operation, payload))
            .unwrap_err();
        assert_eq!(
            denied,
            CuaError::Refused(Refusal::UnsupportedByDriver(missing))
        );
    }
    // A report about missing clipboard support must not fault or globally
    // disable the driver. Repeated requests still work in the same session.
    for _ in 0..2 {
        let waited = adapter
            .execute(GuiRequest::new(
                Operation::Control,
                json!({"action": "wait", "ms": 0}),
            ))
            .expect("non-GUI control route");
        assert_eq!(waited.payload["waited_ms"], json!(0));
    }
    let denied = adapter
        .execute(GuiRequest::new(
            Operation::Observe,
            json!({"action": "list_windows"}),
        ))
        .unwrap_err();
    assert!(matches!(denied, CuaError::DriverRejected { ref code, .. }
        if code == "WAYLAND_WINDOW_UNAVAILABLE"));
    adapter.shutdown().expect("shutdown");
}

#[cfg(target_os = "macos")]
#[test]
fn macos_host_non_gui_ops_and_permission_gate() {
    let _guard = gui_test_guard();
    let adapter = adapter();
    let waited = adapter
        .execute(GuiRequest::new(
            Operation::Control,
            json!({"action": "wait", "ms": 10}),
        ))
        .expect("wait works without permissions");
    assert_eq!(waited.payload["waited_ms"], json!(10));

    let started = adapter
        .execute(GuiRequest::new(
            Operation::Observe,
            json!({"action": "start_session", "session": "macos-run"}),
        ))
        .expect("start_session");
    assert_eq!(started.payload["active"], json!(true));
    let ended = adapter
        .execute(GuiRequest::new(
            Operation::Control,
            json!({"action": "end_session", "session": "macos-run"}),
        ))
        .expect("end_session");
    assert_eq!(ended.payload["active"], json!(false));

    let background = adapter.execute(GuiRequest::new(
        Operation::Control,
        json!({"action": "click", "x": 1, "y": 1, "delivery_mode": "background"}),
    ));
    match background {
        Err(CuaError::DriverRejected { code, .. }) => {
            assert_eq!(code, "BACKGROUND_UNAVAILABLE");
        }
        other => panic!("expected BACKGROUND_UNAVAILABLE, got {other:?}"),
    }

    match adapter.execute(GuiRequest::new(
        Operation::Observe,
        json!({"action": "get_desktop_state"}),
    )) {
        Ok(response) => {
            assert_eq!(response.payload["platform"], json!("macos"));
            assert_eq!(response.payload["screenshot_mime_type"], json!("image/png"));
            let bytes = common::base64_decode(
                response.payload["image_base64"]
                    .as_str()
                    .expect("image_base64"),
            );
            let (width, height) = common::png_dimensions(&bytes);
            assert_eq!(
                u64::from(width),
                response.payload["screenshot_width"].as_u64().unwrap()
            );
            assert_eq!(
                u64::from(height),
                response.payload["screenshot_height"].as_u64().unwrap()
            );
        }
        Err(CuaError::DriverRejected { code, .. })
            if code == "SCREEN_RECORDING_PERMISSION_DENIED" =>
        {
            println!(
                "NOT_RUN macos get_desktop_state through adapter: Screen Recording is not granted on this host"
            );
        }
        other => panic!(
            "expected desktop state or SCREEN_RECORDING_PERMISSION_DENIED on macOS, got {other:?}"
        ),
    }

    let previous = match adapter.execute(GuiRequest::new(Operation::ClipboardRead, json!({}))) {
        Ok(response) => response.payload["text"].as_str().unwrap_or("").to_string(),
        Err(CuaError::DriverRejected { code, .. }) if code == "CLIPBOARD_FAILED" => {
            println!("NOT_RUN macos clipboard roundtrip: the pasteboard is unavailable");
            adapter.shutdown().expect("shutdown");
            return;
        }
        other => panic!("clipboard read failed: {other:?}"),
    };
    let unique = format!(
        "comgu-cua-driver-adapter-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    );
    let written = match adapter.execute(GuiRequest::new(
        Operation::ClipboardWrite,
        json!({"text": unique}),
    )) {
        Ok(response) => response.payload,
        Err(CuaError::DriverRejected { code, .. }) if code == "CLIPBOARD_FAILED" => {
            println!("NOT_RUN macos clipboard roundtrip: the pasteboard is unavailable");
            adapter.shutdown().expect("shutdown");
            return;
        }
        other => panic!("clipboard write failed: {other:?}"),
    };
    assert_eq!(written["written_type"], json!("text"));
    let read_back = adapter
        .execute(GuiRequest::new(Operation::ClipboardRead, json!({})))
        .expect("clipboard read back")
        .payload;
    assert_eq!(read_back["text"], json!(unique));
    adapter
        .execute(GuiRequest::new(
            Operation::ClipboardWrite,
            json!({"text": previous}),
        ))
        .expect("clipboard restore");
    adapter.shutdown().expect("shutdown");
}

#[cfg(windows)]
#[test]
fn windows_observe_control_clipboard_and_sessions() {
    use common::win::{TestWindow, cursor_position, window_pid};

    let _guard = gui_test_guard();
    let window = TestWindow::create("ComGu CUA Driver Test Window", 120, 120, 420, 260);
    let hwnd = window.hwnd();
    let pid = window.pid();
    let adapter = adapter();

    // ---- observe: list_windows
    let listed = observe(&adapter, json!({"action": "list_windows"}));
    let windows = listed["windows"].as_array().expect("windows array");
    let found = windows
        .iter()
        .find(|entry| entry["id"].as_u64() == Some(hwnd))
        .expect("test window is listed");
    assert_eq!(found["pid"].as_u64(), Some(u64::from(pid)));
    assert_eq!(found["window_id"].as_u64(), Some(hwnd));
    assert!(found["rect"]["width"].as_f64().unwrap_or(0.0) > 0.0);
    assert_eq!(window_pid(hwnd), pid);

    // ---- observe: screenshot of the test window via PrintWindow
    let shot = observe(
        &adapter,
        json!({"action": "screenshot", "target": {"window": hwnd}}),
    );
    assert_png_payload(&shot);
    assert!(shot["width"].as_u64().unwrap() <= 1280);
    assert!(shot["scale"].as_f64().unwrap() > 0.0);
    assert!(shot["frame_id"].as_u64().unwrap() >= 1);
    let (wx, wy, ww, wh) = window.rect();
    assert_eq!(shot["origin"]["x"].as_i64(), Some(i64::from(wx)));
    assert_eq!(shot["origin"]["y"].as_i64(), Some(i64::from(wy)));

    // ---- observe: full-screen capture kept in memory only
    let screen = observe(&adapter, json!({"action": "screenshot"}));
    assert_png_payload(&screen);
    assert!(screen["width"].as_u64().unwrap() <= 1280);
    assert!(screen["height"].as_u64().unwrap() > 0);

    // ---- observe: desktop state kept in memory only
    let desktop = observe(&adapter, json!({"action": "get_desktop_state"}));
    assert_eq!(desktop["platform"], json!("windows"));
    assert_eq!(desktop["display"], json!("primary"));
    assert_eq!(desktop["screenshot_mime_type"], json!("image/png"));
    assert!(desktop["screen_width"].as_u64().unwrap() > 0);
    assert!(desktop["screenshot_width"].as_u64().unwrap() <= 1280);
    let desktop_bytes = common::base64_decode(desktop["image_base64"].as_str().unwrap());
    let (dw, dh) = common::png_dimensions(&desktop_bytes);
    assert_eq!(dw as u64, desktop["screenshot_width"].as_u64().unwrap());
    assert_eq!(dh as u64, desktop["screenshot_height"].as_u64().unwrap());

    // ---- observe: screen size, cursor, apps
    let size = observe(&adapter, json!({"action": "get_screen_size"}));
    assert!(size["width"].as_f64().unwrap() > 0.0);
    assert!(size["height"].as_f64().unwrap() > 0.0);
    assert!(size["scale_factor"].as_f64().unwrap() > 0.0);
    let cursor = observe(&adapter, json!({"action": "get_cursor_position"}));
    assert_eq!(cursor["available"], json!(true));
    let apps = observe(&adapter, json!({"action": "list_apps"}));
    let app_list = apps["apps"].as_array().expect("apps array");
    assert!(!app_list.is_empty());
    assert!(
        app_list
            .iter()
            .any(|app| app["pid"].as_u64() == Some(u64::from(pid)))
    );

    // ---- observe: get_window_state (bounded accessibility walk + screenshot)
    let state = observe(
        &adapter,
        json!({
            "action": "get_window_state",
            "window_id": hwnd,
            "pid": pid,
            "max_elements": 50,
            "max_depth": 6,
            "timeout_ms": 1000
        }),
    );
    assert_eq!(state["window_id"].as_u64(), Some(hwnd));
    assert_eq!(state["pid"].as_u64(), Some(u64::from(pid)));
    assert!(state["snapshot_id"].as_str().unwrap_or("").starts_with('s'));
    assert!(state["elements"].is_array());
    assert!(state["element_count"].as_u64().is_some());
    let state_shot = &state["screenshot"];
    assert_png_payload(state_shot);

    // ---- control: focus, move, click, double click, background click, scroll
    let focused =
        control_retrying_focus(&adapter, json!({"action": "focus_window", "window": hwnd}));
    assert_eq!(focused["focused"], json!(true));
    assert!(common::wait_until(Duration::from_secs(1), || window.foreground()));

    let center_x = wx + ww / 2;
    let center_y = wy + wh / 2;
    let moved = control(
        &adapter,
        json!({"action": "move_cursor", "x": center_x, "y": center_y}),
    );
    assert_eq!(moved["effect"], json!("confirmed"));
    let (cx, cy) = cursor_position();
    assert!((cx - center_x).abs() <= 2 && (cy - center_y).abs() <= 2);

    let clicked = control(
        &adapter,
        json!({"action": "click", "target": {"window": hwnd}, "x": ww / 2, "y": wh / 2}),
    );
    assert_eq!(clicked["effect"], json!("confirmed"));
    assert!(common::wait_until(Duration::from_secs(1), || window
        .clicks()
        >= 1));

    let before_double = window.clicks();
    let doubled = control(
        &adapter,
        json!({"action": "double_click", "target": {"window": hwnd}, "x": ww / 2, "y": wh / 2}),
    );
    assert_eq!(doubled["effect"], json!("confirmed"));
    assert!(common::wait_until(Duration::from_secs(1), || {
        window.clicks() >= before_double + 2
    }));

    let before_background = window.clicks();
    let background = control(
        &adapter,
        json!({
            "action": "click",
            "target": {"window": hwnd},
            "x": ww / 2,
            "y": wh / 2,
            "delivery_mode": "background"
        }),
    );
    assert_eq!(background["route"], json!("post_message"));
    assert!(common::wait_until(Duration::from_secs(1), || {
        window.clicks() > before_background
    }));

    let before_wheel = window.wheel();
    let scrolled = control(
        &adapter,
        json!({
            "action": "scroll",
            "target": {"window": hwnd},
            "x": ww / 2,
            "y": wh / 2,
            "direction": "down",
            "amount": 2
        }),
    );
    assert_eq!(scrolled["effect"], json!("confirmed"));
    assert!(common::wait_until(Duration::from_secs(1), || {
        window.wheel() != before_wheel
    }));

    // ---- control: type_text, press_key, hotkey
    let text = format!("comgu-{}", pid);
    let typed = control_retrying_focus(
        &adapter,
        json!({"action": "type_text", "text": text, "target": {"window": hwnd}}),
    );
    assert_eq!(typed["effect"], json!("confirmed"));
    assert!(common::wait_until(Duration::from_secs(2), || {
        window.typed_text() == text
    }));
    assert_eq!(window.title(), format!("ComGuTest:{text}"));

    let before_keys = window.keydowns();
    let pressed = control(&adapter, json!({"action": "press_key", "key": "a"}));
    assert_eq!(pressed["effect"], json!("confirmed"));
    assert!(common::wait_until(Duration::from_secs(1), || {
        window.keydowns() > before_keys && window.last_vk() == 0x41
    }));

    let before_hotkey = window.keydowns();
    let hotkey = control(&adapter, json!({"action": "hotkey", "keys": ["ctrl", "a"]}));
    assert_eq!(hotkey["effect"], json!("confirmed"));
    assert!(common::wait_until(Duration::from_secs(1), || {
        window.keydowns() >= before_hotkey + 2 && window.last_vk() == 0x41
    }));

    // ---- control: drag
    let dragged = control(
        &adapter,
        json!({
            "action": "drag",
            "target": {"window": hwnd},
            "from_x": 40.0,
            "from_y": 40.0,
            "to_x": 160.0,
            "to_y": 120.0,
            "duration_ms": 120,
            "steps": 8
        }),
    );
    assert_eq!(dragged["effect"], json!("confirmed"));
    assert!(common::wait_until(Duration::from_secs(1), || {
        window.drag_moves() > 0
    }));

    // ---- control: set_window_frame
    let framed = control(
        &adapter,
        json!({
            "action": "set_window_frame",
            "window_id": hwnd,
            "pid": pid,
            "x": wx + 20,
            "y": wy + 20,
            "width": ww,
            "height": wh
        }),
    );
    assert_eq!(framed["effect"], json!("confirmed"));
    assert_eq!(framed["bounds"]["x"].as_i64(), Some(i64::from(wx + 20)));
    assert_eq!(framed["bounds"]["y"].as_i64(), Some(i64::from(wy + 20)));

    // ---- control: invoke_menu
    let menu = control(
        &adapter,
        json!({
            "action": "invoke_menu",
            "window_id": hwnd,
            "pid": pid,
            "path": ["File", "Test Item"]
        }),
    );
    assert_eq!(menu["effect"], json!("confirmed"));
    assert_eq!(menu["command_id"].as_u64(), Some(101));
    assert!(common::wait_until(Duration::from_secs(1), || {
        window.menu_commands() >= 1 && window.last_command() == 101
    }));

    // ---- control: wait
    let waited = control(&adapter, json!({"action": "wait", "ms": 30}));
    assert_eq!(waited["waited_ms"], json!(30));

    // ---- control: stale element token and desktop background refusal
    let stale = adapter.execute(GuiRequest::new(
        Operation::Control,
        json!({
            "action": "click",
            "target": {"window": hwnd},
            "element_token": "s00000001:0"
        }),
    ));
    match stale {
        Err(CuaError::DriverRejected { code, .. }) => assert_eq!(code, "STALE_ELEMENT_TOKEN"),
        other => panic!("expected STALE_ELEMENT_TOKEN, got {other:?}"),
    }
    let refused = adapter.execute(GuiRequest::new(
        Operation::Control,
        json!({
            "action": "click",
            "x": center_x,
            "y": center_y,
            "delivery_mode": "background"
        }),
    ));
    match refused {
        Err(CuaError::DriverRejected { code, .. }) => assert_eq!(code, "BACKGROUND_UNAVAILABLE"),
        other => panic!("expected BACKGROUND_UNAVAILABLE, got {other:?}"),
    }

    // ---- sessions
    let started = observe(
        &adapter,
        json!({"action": "start_session", "session": "test-run"}),
    );
    assert_eq!(started["active"], json!(true));
    let got = observe(
        &adapter,
        json!({"action": "get_session", "session": "test-run"}),
    );
    assert_eq!(got["state"], json!("active"));
    let listed_sessions = observe(&adapter, json!({"action": "list_sessions"}));
    assert!(
        listed_sessions["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["session"] == json!("test-run"))
    );
    let ended = control(
        &adapter,
        json!({"action": "end_session", "session": "test-run"}),
    );
    assert_eq!(ended["active"], json!(false));

    // ---- clipboard round trip: save, write, read back, restore. Never print content.
    let previous = clipboard_read(&adapter)["text"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let unique = format!(
        "comgu-cua-driver-test-{}-{}",
        pid,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    );
    let written = clipboard_write(&adapter, &unique);
    assert_eq!(written["ok"], json!(true));
    let read_back = clipboard_read(&adapter)["text"]
        .as_str()
        .unwrap_or("")
        .to_string();
    assert_eq!(read_back, unique);
    let restored = clipboard_write(&adapter, &previous);
    assert_eq!(restored["ok"], json!(true));
    let after_restore = clipboard_read(&adapter)["text"]
        .as_str()
        .unwrap_or("")
        .to_string();
    assert_eq!(after_restore, previous);

    adapter.shutdown().expect("shutdown");
    drop(window);
}
