#![forbid(unsafe_code)]

use comgu_core_runtime::{CuaDesktopBackend, desktop_capabilities};
use comgu_mcp_server::{
    DesktopBackend, DesktopTool, DesktopToolCall, EffectiveCapabilities, LiveContext, ToolContent,
    ToolOutcome,
};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

static NEXT: AtomicU64 = AtomicU64::new(0);

// A fixture uses a separate executable copy so the synthetic driver can find
// its neighboring JSON. Concurrent copy + process spawn can leave a newly
// copied executable open for writing in another forked child until exec,
// making an otherwise valid launch fail with ETXTBSY on Linux. Coordinate
// this test binary's fixture lifetimes, not the production driver or its
// readiness/authorization checks. Missing-binary and echo fixtures also spawn.
static SYNTHETIC_PROCESS_FIXTURE: Mutex<()> = Mutex::new(());

fn synthetic_process_fixture() -> MutexGuard<'static, ()> {
    SYNTHETIC_PROCESS_FIXTURE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
}

// Real, compressed one-bit PNG fixtures with the dimensions reported by the driver.
const WINDOW_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAZAAAAEsAQAAAADFzNhvAAAAJklEQVR42u3BMQEAAADCoPVPbQlPoAAAAAAAAAAAAAAAAAAAgKcBO8QAAfyeO9sAAAAASUVORK5CYII=";
const DESKTOP_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAABQAAAALQAQAAAADnBuD7AAAAh0lEQVR42u3BMQEAAADCoPVPbQlPoAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAB4GsTfAAGc95RKAAAAAElFTkSuQmCC";
const CAPTURE_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAoAAAAHgAQAAAAAdquFJAAAAPUlEQVR42u3BAQ0AAADCoPdPbQ43oAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAADgzwCX4AABS8wbSgAAAABJRU5ErkJggg==";

struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new(label: &str) -> Self {
        let base = std::env::var_os("COMGU_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let path = base.join(format!(
            "comgu-cua-bridge-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(&path).expect("create scratch directory");
        Self { path }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn synthetic_driver_name() -> &'static str {
    if cfg!(windows) {
        "comgu-cua-synthetic-driver.exe"
    } else {
        "comgu-cua-synthetic-driver"
    }
}

fn find_synthetic_driver(exe: &Path) -> Option<PathBuf> {
    let name = synthetic_driver_name();
    for dir in exe.ancestors().skip(1) {
        let direct = dir.join(name);
        if direct.is_file() {
            return Some(direct);
        }
        let deps = dir.join("deps").join(name);
        if deps.is_file() {
            return Some(deps);
        }
        let build = dir.join("build").join("comgu-cua-adapter");
        let mut hashes: Vec<PathBuf> = match fs::read_dir(&build) {
            Ok(entries) => entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .filter(|path| path.is_dir())
                .collect(),
            Err(_) => Vec::new(),
        };
        hashes.sort();
        for hash in hashes {
            for candidate in [
                hash.join("out").join(name),
                hash.join(name),
                hash.join("deps").join(name),
            ] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn synthetic_driver_binary() -> PathBuf {
    let exe = std::env::current_exe().expect("test executable path");
    find_synthetic_driver(&exe).unwrap_or_else(|| {
        panic!(
            "comgu-cua-synthetic-driver binary missing next to {}; build comgu-cua-adapter first (cargo test --workspace builds it)",
            exe.display()
        )
    })
}

struct Bridge {
    backend: CuaDesktopBackend,
    _scratch: Scratch,
    // Fields drop in declaration order: stop the child and remove its copy
    // before releasing the guard for the next fixture.
    _process_fixture: MutexGuard<'static, ()>,
}

fn bridge_with_fixture(label: &str, fixture: Value) -> Bridge {
    let process_fixture = synthetic_process_fixture();
    let driver = synthetic_driver_binary();
    let scratch = Scratch::new(label);
    let copied = scratch.path.join(synthetic_driver_name());
    fs::copy(&driver, &copied).expect("copy synthetic driver");
    let fixture_path = copied.with_extension("fixture.json");
    fs::write(
        &fixture_path,
        serde_json::to_vec_pretty(&fixture).expect("serialize fixture"),
    )
    .expect("write fixture");
    let backend = CuaDesktopBackend::new(&copied).expect("backend");
    Bridge {
        backend,
        _scratch: scratch,
        _process_fixture: process_fixture,
    }
}

fn rich_fixture() -> Value {
    json!({
        "list_windows": {
            "windows": [
                {
                    "window_id": 101,
                    "pid": 4242,
                    "title": "Notepad - Untitled",
                    "app_name": "notepad.exe",
                    "rect": {"x": 10, "y": 20, "width": 800, "height": 600},
                    "foreground": true,
                    "minimized": false,
                    "is_on_screen": true
                },
                {
                    "window_id": 202,
                    "pid": 5151,
                    "title": "Calculator",
                    "app_name": "calc.exe",
                    "rect": {"x": 100, "y": 120, "width": 320, "height": 480},
                    "foreground": false,
                    "minimized": true,
                    "is_on_screen": true
                }
            ]
        },
        "get_window_state": {
            "window_id": 101,
            "pid": 4242,
            "app_name": "notepad.exe",
            "window_title": "Notepad - Untitled",
            "window_bounds": {"x": 10, "y": 20, "width": 800, "height": 600},
            "snapshot_id": "snap-1",
            "elements": [
                {
                    "element_token": "s00000001:0",
                    "role": "button",
                    "label": "Save",
                    "automation_id": "saveBtn",
                    "frame": {"x": 1, "y": 2, "w": 80, "h": 24},
                    "enabled": true
                },
                {
                    "element_token": "s00000001:1",
                    "role": "edit",
                    "label": "Text editor",
                    "enabled": false,
                    "is_password": false
                }
            ],
            "screenshot": {
                "frame_id": 7,
                "width": 400,
                "height": 300,
                "image_base64": WINDOW_PNG,
                "mime": "image/png",
                "coordinate_space": {"width": 400, "height": 300}
            }
        },
        "get_desktop_state": {
            "frame_id": 9,
            "screenshot_width": 1280,
            "screenshot_height": 720,
            "image_base64": DESKTOP_PNG,
            "screenshot_mime_type": "image/png",
            "coordinate_space": {"width": 1280, "height": 720}
        },
        "screenshot": {
            "frame_id": 11,
            "width": 640,
            "height": 480,
            "image_base64": CAPTURE_PNG,
            "mime": "image/png",
            "coordinate_space": {"width": 640, "height": 480}
        },
        "clipboard_read": {"text": "hello from clipboard"},
        "clipboard_write": {},
        "click": {},
        "type": {},
        "keypress": {}
    })
}

fn no_foreground_fixture() -> Value {
    json!({
        "list_windows": {
            "windows": [
                {
                    "window_id": 303,
                    "pid": 6262,
                    "title": "Background",
                    "app_name": "bg.exe",
                    "rect": {"x": 0, "y": 0, "width": 100, "height": 100},
                    "foreground": false,
                    "minimized": false,
                    "is_on_screen": true
                }
            ]
        },
        "get_desktop_state": {
            "frame_id": 9,
            "screenshot_width": 1280,
            "screenshot_height": 720,
            "image_base64": DESKTOP_PNG,
            "screenshot_mime_type": "image/png",
            "coordinate_space": {"width": 1280, "height": 720}
        },
        "click": {}
    })
}

fn gone_fixture() -> Value {
    json!({
        "list_windows": {"windows": []},
        "get_window_state": {
            "window_id": 101,
            "app_name": "notepad.exe",
            "window_title": "Notepad - Untitled",
            "elements": []
        }
    })
}

fn call(
    backend: &CuaDesktopBackend,
    tool: DesktopTool,
    arguments: Value,
    capabilities: EffectiveCapabilities,
) -> ToolOutcome {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio runtime");
    runtime.block_on(async {
        backend
            .call(DesktopToolCall {
                tool,
                arguments: &arguments,
                request_id: None,
                live: LiveContext { capabilities },
                owner_authority: None,
            })
            .await
    })
}

fn observe(
    backend: &CuaDesktopBackend,
    arguments: Value,
    capabilities: EffectiveCapabilities,
) -> ToolOutcome {
    call(backend, DesktopTool::Observe, arguments, capabilities)
}

fn computer(
    backend: &CuaDesktopBackend,
    arguments: Value,
    capabilities: EffectiveCapabilities,
) -> ToolOutcome {
    call(backend, DesktopTool::Computer, arguments, capabilities)
}

fn text(outcome: &ToolOutcome) -> String {
    match outcome.content.first() {
        Some(ToolContent::Text(text)) => text.clone(),
        other => panic!("expected text content, got {other:?}"),
    }
}

fn image(outcome: &ToolOutcome) -> Option<(&str, &str)> {
    outcome.content.iter().find_map(|content| match content {
        ToolContent::Image { data, mime_type } => Some((data.as_str(), mime_type.as_str())),
        ToolContent::Text(_) => None,
    })
}

fn assert_ok(outcome: &ToolOutcome) -> String {
    assert!(!outcome.is_error, "unexpected error: {}", text(outcome));
    text(outcome)
}

fn assert_error(outcome: &ToolOutcome, expected: &str) -> String {
    assert!(outcome.is_error, "expected error, got: {}", text(outcome));
    let body = text(outcome);
    assert!(
        body.starts_with(expected),
        "expected error starting with {expected:?}, got {body:?}"
    );
    body
}

#[test]
fn observe_covers_active_window_ui_windows_and_wait_for() {
    let bridge = bridge_with_fixture("observe", rich_fixture());
    let caps = desktop_capabilities();

    let active = observe(&bridge.backend, json!({}), caps);
    let body = assert_ok(&active);
    assert!(
        body.contains("window: 101  notepad.exe  Notepad - Untitled"),
        "{body}"
    );
    assert!(body.contains("bounds: 10,20 800x600"), "{body}");
    assert!(body.contains("snapshot: snap-1"), "{body}");
    assert!(body.contains("controls:"), "{body}");
    assert!(
        body.contains("s00000001:0  button \"Save\" id=\"saveBtn\" desktop=1,2 80x24"),
        "{body}"
    );
    assert!(
        body.contains("s00000001:1  edit \"Text editor\" disabled"),
        "{body}"
    );
    assert!(
        body.contains("frame: 7  400x300 — pass frameId 7 with any coordinates you read off it"),
        "{body}"
    );
    assert_eq!(image(&active), Some((WINDOW_PNG, "image/png")));

    let windows = observe(&bridge.backend, json!({"what": "windows"}), caps);
    let body = assert_ok(&windows);
    assert!(
        body.starts_with("id  program  position  size  state  title"),
        "{body}"
    );
    assert!(
        body.contains("101  notepad.exe  10,20  800x600  foreground  Notepad - Untitled"),
        "{body}"
    );
    assert!(
        body.contains("202  calc.exe  100,120  320x480  minimized  Calculator"),
        "{body}"
    );
    assert_eq!(image(&windows), None);

    let filtered = observe(
        &bridge.backend,
        json!({"what": "windows", "match": "calc"}),
        caps,
    );
    let body = assert_ok(&filtered);
    assert!(body.contains("202  calc.exe"), "{body}");
    assert!(!body.contains("101  notepad.exe"), "{body}");

    let no_match = observe(
        &bridge.backend,
        json!({"what": "windows", "match": "zzz"}),
        caps,
    );
    assert_eq!(assert_ok(&no_match), "No visible windows match.");

    let limited = observe(
        &bridge.backend,
        json!({"what": "windows", "max_elements": 1}),
        caps,
    );
    let body = assert_ok(&limited);
    assert!(body.contains("101  notepad.exe"), "{body}");
    assert!(!body.contains("202  calc.exe"), "{body}");
    assert!(
        body.contains("… showing 1 of 2 matching windows; narrow match or raise max_elements"),
        "{body}"
    );

    let ui = observe(&bridge.backend, json!({"what": "ui", "window": 101}), caps);
    let body = assert_ok(&ui);
    assert!(
        body.contains("window: 101  notepad.exe  Notepad - Untitled"),
        "{body}"
    );
    assert!(body.contains("snapshot: snap-1"), "{body}");
    assert!(body.contains("controls:"), "{body}");
    assert!(body.contains("s00000001:0  button \"Save\""), "{body}");
    assert_eq!(image(&ui), None);

    let window = observe(
        &bridge.backend,
        json!({"what": "window", "window": 101}),
        caps,
    );
    let body = assert_ok(&window);
    assert!(
        body.contains("window: 101  notepad.exe  Notepad - Untitled"),
        "{body}"
    );
    assert!(body.contains("frame: 7  400x300"), "{body}");
    assert!(
        body.contains("s00000001:1  edit \"Text editor\" disabled"),
        "{body}"
    );
    assert_eq!(image(&window), Some((WINDOW_PNG, "image/png")));

    let waited = observe(&bridge.backend, json!({"wait_for": "Calc"}), caps);
    let body = assert_ok(&waited);
    assert!(
        body.starts_with(
            "Found \"Calculator\" (calc.exe) as window 202.\n\nwindow: 101  notepad.exe"
        ),
        "{body}"
    );
    assert_eq!(image(&waited), Some((WINDOW_PNG, "image/png")));

    let timeout = observe(
        &bridge.backend,
        json!({"wait_for": "Missing", "timeout_ms": 0}),
        caps,
    );
    assert_error(
        &timeout,
        "WAIT_TIMEOUT: no window title matched \"Missing\" within 0 ms",
    );
}

#[test]
fn observe_active_falls_back_to_the_primary_monitor() {
    let bridge = bridge_with_fixture("desktop", no_foreground_fixture());
    let caps = desktop_capabilities();

    let active = observe(&bridge.backend, json!({}), caps);
    let body = assert_ok(&active);
    assert!(
        body.starts_with(
            "No foreground window, so this is the whole primary monitor.\nframe: 9  1280x720 — pass frameId 9 with any coordinates you read off it"
        ),
        "{body}"
    );
    assert_eq!(image(&active), Some((DESKTOP_PNG, "image/png")));

    let no_shot = observe(&bridge.backend, json!({"screenshot": false}), caps);
    assert_eq!(assert_ok(&no_shot), "No foreground window.");
    assert_eq!(image(&no_shot), None);

    let click = computer(
        &bridge.backend,
        json!({"actions": [{"type": "click", "x": 12, "y": 34}], "frameId": 9}),
        caps,
    );
    assert_eq!(assert_ok(&click), "Done 1/1 via driver: click.");
}

#[test]
fn computer_actions_use_recorded_frames_and_clipboard() {
    let bridge = bridge_with_fixture("computer", rich_fixture());
    let caps = desktop_capabilities();

    let observed = observe(
        &bridge.backend,
        json!({"what": "window", "window": 101}),
        caps,
    );
    assert_ok(&observed);

    let click_ref = computer(
        &bridge.backend,
        json!({"actions": [{"type": "click_ref", "ref": "s00000001:0"}]}),
        caps,
    );
    assert_eq!(assert_ok(&click_ref), "Done 1/1 via driver: click_ref.");

    let click = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "click", "x": 50, "y": 60, "button": "right"}],
            "frameId": 7
        }),
        caps,
    );
    assert_eq!(assert_ok(&click), "Done 1/1 via driver: click.");

    let stale = computer(
        &bridge.backend,
        json!({"actions": [{"type": "click", "x": 1, "y": 2}], "frameId": 999}),
        caps,
    );
    assert_error(
        &stale,
        "STALE_FRAME: frame 999 is no longer retained. Take a new screenshot or call observe again and point at the new frame.",
    );

    let typed = computer(
        &bridge.backend,
        json!({"actions": [{"type": "type", "text": "hello"}]}),
        caps,
    );
    assert_eq!(assert_ok(&typed), "Done 1/1 via driver: type.");

    let keypress = computer(
        &bridge.backend,
        json!({"actions": [{"type": "keypress", "keys": ["ctrl", "s"]}]}),
        caps,
    );
    assert_eq!(assert_ok(&keypress), "Done 1/1 via driver: keypress.");

    let clipboard = computer(
        &bridge.backend,
        json!({
            "actions": [
                {"type": "write_clipboard", "text": "secret"},
                {"type": "read_clipboard"}
            ]
        }),
        caps,
    );
    assert_eq!(
        assert_ok(&clipboard),
        "Done 2/2 via driver: write_clipboard, read_clipboard.\nClipboard read 1: \"hello from clipboard\""
    );

    let mixed = computer(
        &bridge.backend,
        json!({
            "actions": [
                {"type": "wait", "ms": 0},
                {"type": "click_ref", "ref": "s00000001:0"}
            ]
        }),
        caps,
    );
    assert_eq!(
        assert_ok(&mixed),
        "Done 2/2 via local+driver: wait, click_ref."
    );

    let set_value = computer(
        &bridge.backend,
        json!({"actions": [{"type": "set_value", "ref": "s00000001:1", "text": "x"}]}),
        caps,
    );
    assert_error(
        &set_value,
        "UNSUPPORTED: set_value is not supported by the wired CUA driver; use click_ref then type.",
    );

    let crop = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "click_ref", "ref": "s00000001:0"}],
            "frameId": 7,
            "captureAfter": true,
            "captureCrop": {"x": 0, "y": 0, "width": 10, "height": 10}
        }),
        caps,
    );
    assert_error(
        &crop,
        "UNSUPPORTED: captureCrop is not supported by the wired CUA driver.",
    );

    let capture_desktop = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "click_ref", "ref": "s00000001:0"}],
            "captureAfter": true
        }),
        caps,
    );
    let body = assert_ok(&capture_desktop);
    assert_eq!(
        body,
        "Done 1/1 via driver: click_ref.\nCaptured frame 11, 640x480. Use this frame for the next coordinates."
    );
    assert_eq!(image(&capture_desktop), Some((CAPTURE_PNG, "image/png")));

    let click_captured = computer(
        &bridge.backend,
        json!({"actions": [{"type": "click", "x": 5, "y": 6}], "frameId": 11}),
        caps,
    );
    assert_eq!(assert_ok(&click_captured), "Done 1/1 via driver: click.");

    let capture_window = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "click_ref", "ref": "s00000001:0"}],
            "captureAfter": true,
            "captureWindow": 101,
            "captureMaxWidth": 800
        }),
        caps,
    );
    let body = assert_ok(&capture_window);
    assert!(body.contains("Captured frame 11, 640x480."), "{body}");
    assert_eq!(image(&capture_window), Some((CAPTURE_PNG, "image/png")));
}

#[test]
fn post_action_verification_reports_confirmed_actions_without_inviting_replay() {
    let bridge = bridge_with_fixture("post-verify", rich_fixture());
    let result = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "type", "text": "hello"}, {"type": "keypress", "keys": ["Enter"]}],
            "verify": {"until": "window_exists", "match": "does not exist", "timeout_ms": 0}
        }),
        desktop_capabilities(),
    );
    let body = assert_error(
        &result,
        "POSTCONDITION_FAILED: completed_count=2. VERIFY_TIMEOUT:",
    );
    assert!(body.contains("Do not replay"), "{body}");
}

#[test]
fn post_action_capture_requires_a_usable_frame_before_advertising_it() {
    let bridge = bridge_with_fixture(
        "post-capture",
        json!({"screenshot": {"frame_id": 81, "width": 400, "height": 300}}),
    );
    let caps = desktop_capabilities();
    let result = computer(
        &bridge.backend,
        json!({"actions": [{"type": "type", "text": "hello"}], "captureAfter": true}),
        caps,
    );
    let body = assert_error(&result, "CAPTURE_FAILED:");
    assert!(body.contains("completed_count=1."), "{body}");
    assert!(body.contains("Do not replay"), "{body}");
    assert_eq!(image(&result), None);
    let reuse = computer(
        &bridge.backend,
        json!({"actions": [{"type": "click", "x": 1, "y": 1}], "frameId": 81}),
        caps,
    );
    assert_error(&reuse, "STALE_FRAME:");
}

#[test]
fn invalid_reused_capture_id_invalidates_previous_coordinates() {
    let mut fixture = rich_fixture();
    fixture["screenshot"]["frame_id"] = json!(7);
    fixture["screenshot"]["image_base64"] = json!("malformed");
    let bridge = bridge_with_fixture("reused-invalid-id", fixture);
    let caps = desktop_capabilities();
    let observed = observe(
        &bridge.backend,
        json!({"what": "window", "window": 101}),
        caps,
    );
    assert!(assert_ok(&observed).contains("frame: 7"));
    let click = json!({"actions": [{"type": "click", "x": 1, "y": 2}], "frameId": 7});
    assert_ok(&computer(&bridge.backend, click.clone(), caps));
    assert_ok(&computer(&bridge.backend, click.clone(), caps));
    let result = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "wait", "ms": 0}], "captureAfter": true
        }),
        caps,
    );
    assert_error(&result, "CAPTURE_FAILED:");
    assert_error(&computer(&bridge.backend, click, caps), "STALE_FRAME:");
}

#[test]
fn malformed_capture_payloads_cannot_become_model_visible_frames() {
    let caps = desktop_capabilities();
    for (label, data, mime, width, height) in [
        ("not-base64", "%%%", "image/png", 400, 300),
        ("not-png", "AAAA", "image/png", 400, 300),
        ("wrong-mime", WINDOW_PNG, "image/jpeg", 400, 300),
        ("wrong-dimensions", WINDOW_PNG, "image/png", 640, 480),
        ("truncated-png", "iVBORw0KGgo=", "image/png", 400, 300),
        (
            "truncated-pixels",
            "iVBORw0KGgoAAAANSUhEUgAAAZAAAAEsAQAAAADFzNhvAAAAJklEQVQ=",
            "image/png",
            400,
            300,
        ),
    ] {
        let shot = json!({
            "frame_id": 81, "width": width, "height": height,
            "coordinate_space": {"width": width, "height": height},
            "mime": mime, "image_base64": data,
        });
        let bridge = bridge_with_fixture(
            label,
            json!({
                "screenshot": shot,
                "get_window_state": {"window_id": 101, "screenshot": shot},
                "list_windows": {"windows": []},
                "get_desktop_state": {
                    "frame_id": 81, "screenshot_width": width, "screenshot_height": height,
                    "coordinate_space": {"width": width, "height": height},
                    "screenshot_mime_type": mime, "image_base64": data,
                },
            }),
        );
        let result = computer(
            &bridge.backend,
            json!({"actions": [{"type": "type", "text": "hello"}], "captureAfter": true}),
            caps,
        );
        let body = assert_error(&result, "CAPTURE_FAILED:");
        assert!(body.contains("completed_count=1."), "{body}");
        assert!(body.contains("Do not replay"), "{body}");
        assert_eq!(image(&result), None);
        let observed = observe(
            &bridge.backend,
            json!({"what": "window", "window": 101}),
            caps,
        );
        let body = assert_ok(&observed);
        assert!(body.contains("screenshot: unavailable"), "{body}");
        assert!(!body.contains("frame: 81"), "{body}");
        assert_eq!(image(&observed), None);
        let desktop = observe(&bridge.backend, json!({}), caps);
        assert_error(&desktop, "CAPTURE_FAILED:");
        assert_eq!(image(&desktop), None);
        let reuse = computer(
            &bridge.backend,
            json!({"actions": [{"type": "click", "x": 1, "y": 1}], "frameId": 81}),
            caps,
        );
        assert_error(&reuse, "STALE_FRAME:");
    }
}

#[test]
fn verify_paths_and_capture_modes() {
    let bridge = bridge_with_fixture("verify", rich_fixture());
    let caps = desktop_capabilities();

    let exists = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "wait", "ms": 0}],
            "verify": {"until": "window_exists", "match": "Notepad"}
        }),
        caps,
    );
    let body = assert_ok(&exists);
    assert!(body.contains("Verified window_exists in "), "{body}");
    assert!(
        body.contains("found window 101 \"Notepad - Untitled\"."),
        "{body}"
    );
    assert_eq!(image(&exists), None);

    let foreground = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "wait", "ms": 0}],
            "verify": {"until": "foreground", "window": 101}
        }),
        caps,
    );
    let body = assert_ok(&foreground);
    assert!(body.contains("Verified foreground in "), "{body}");
    assert!(body.contains("window 101 is foreground."), "{body}");

    let closed = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "wait", "ms": 0}],
            "verify": {"until": "window_closed", "match": "Missing"}
        }),
        caps,
    );
    let body = assert_ok(&closed);
    assert!(body.contains("Verified window_closed in "), "{body}");
    assert!(body.contains("no window matches \"Missing\"."), "{body}");

    let ui_appears = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "wait", "ms": 0}],
            "verify": {"until": "ui_appears", "window": 101, "match": "Save", "role": "button"}
        }),
        caps,
    );
    let body = assert_ok(&ui_appears);
    assert!(body.contains("Verified ui_appears in "), "{body}");
    assert!(body.contains("found control matching \"Save\"."), "{body}");

    let ui_timeout = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "wait", "ms": 0}],
            "verify": {
                "until": "ui_appears",
                "window": 101,
                "match": "Save",
                "role": "slider",
                "timeout_ms": 0
            }
        }),
        caps,
    );
    assert_error(
        &ui_timeout,
        "POSTCONDITION_FAILED: completed_count=1. VERIFY_TIMEOUT: ui_appears was not satisfied within 0 ms",
    );

    let capture_always = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "wait", "ms": 0}],
            "verify": {"until": "window_exists", "match": "Notepad", "capture": "always"}
        }),
        caps,
    );
    let body = assert_ok(&capture_always);
    assert!(body.contains("Verified window_exists in "), "{body}");
    assert!(body.contains("Captured frame 11, 640x480."), "{body}");
    assert_eq!(image(&capture_always), Some((CAPTURE_PNG, "image/png")));

    let capture_on_change = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "wait", "ms": 0}],
            "verify": {"until": "window_exists", "match": "Notepad", "capture": "on_change"}
        }),
        caps,
    );
    let body = assert_ok(&capture_on_change);
    assert!(body.contains("Verified window_exists in "), "{body}");
    assert!(!body.contains("Captured frame"), "{body}");
    assert_eq!(image(&capture_on_change), None);
}

#[test]
fn verify_and_observe_handle_absent_windows_and_controls() {
    let bridge = bridge_with_fixture("gone", gone_fixture());
    let caps = desktop_capabilities();

    let windows = observe(&bridge.backend, json!({"what": "windows"}), caps);
    assert_eq!(assert_ok(&windows), "No visible windows match.");

    let ui = observe(&bridge.backend, json!({"what": "ui", "window": 101}), caps);
    assert_eq!(assert_ok(&ui), "No controls exposed in window 101.");

    let ui_match = observe(
        &bridge.backend,
        json!({"what": "ui", "window": 101, "match": "Save"}),
        caps,
    );
    assert_eq!(
        assert_ok(&ui_match),
        "No controls in window 101 match \"Save\"."
    );

    let window_no_shot = observe(
        &bridge.backend,
        json!({"what": "window", "window": 101, "screenshot": false}),
        caps,
    );
    assert_eq!(
        assert_ok(&window_no_shot),
        "window: 101  notepad.exe  Notepad - Untitled\ncontrols: none exposed"
    );

    let window_shot = observe(
        &bridge.backend,
        json!({"what": "window", "window": 101}),
        caps,
    );
    assert_eq!(
        assert_ok(&window_shot),
        "window: 101  notepad.exe  Notepad - Untitled\nscreenshot: unavailable"
    );
    assert_eq!(image(&window_shot), None);

    let no_foreground = observe(&bridge.backend, json!({"screenshot": false}), caps);
    assert_eq!(assert_ok(&no_foreground), "No foreground window.");

    let closed = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "wait", "ms": 0}],
            "verify": {"until": "window_closed", "match": "Calculator"}
        }),
        caps,
    );
    let body = assert_ok(&closed);
    assert!(body.contains("Verified window_closed in "), "{body}");
    assert!(body.contains("no window matches \"Calculator\"."), "{body}");

    let disappeared = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "wait", "ms": 0}],
            "verify": {"until": "ui_disappears", "window": 101, "match": "Save"}
        }),
        caps,
    );
    let body = assert_ok(&disappeared);
    assert!(body.contains("Verified ui_disappears in "), "{body}");
    assert!(body.contains("no control matches \"Save\"."), "{body}");

    let disappeared_foreground = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "wait", "ms": 0}],
            "verify": {"until": "ui_disappears", "match": "Save"}
        }),
        caps,
    );
    let body = assert_ok(&disappeared_foreground);
    assert!(body.contains("Verified ui_disappears in "), "{body}");
    assert!(body.contains("no control matches \"Save\"."), "{body}");

    let ui_timeout = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "wait", "ms": 0}],
            "verify": {"until": "ui_appears", "window": 101, "match": "Save", "timeout_ms": 0}
        }),
        caps,
    );
    assert_error(
        &ui_timeout,
        "POSTCONDITION_FAILED: completed_count=1. VERIFY_TIMEOUT: ui_appears was not satisfied within 0 ms",
    );

    let exists_timeout = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "wait", "ms": 0}],
            "verify": {"until": "window_exists", "match": "Calculator", "timeout_ms": 0}
        }),
        caps,
    );
    assert_error(
        &exists_timeout,
        "POSTCONDITION_FAILED: completed_count=1. VERIFY_TIMEOUT: window_exists was not satisfied within 0 ms",
    );

    let foreground_timeout = computer(
        &bridge.backend,
        json!({
            "actions": [{"type": "wait", "ms": 0}],
            "verify": {"until": "foreground", "window": 101, "timeout_ms": 0}
        }),
        caps,
    );
    assert_error(
        &foreground_timeout,
        "POSTCONDITION_FAILED: completed_count=1. VERIFY_TIMEOUT: foreground was not satisfied within 0 ms",
    );
}

#[test]
fn capability_denials_fail_closed_before_the_driver_starts() {
    let _process_fixture = synthetic_process_fixture();
    let scratch = Scratch::new("missing");
    let missing = scratch.path.join("comgu-cua-driver.exe");
    let backend = CuaDesktopBackend::new(&missing).expect("backend");
    let caps = desktop_capabilities();

    let mut no_screen = caps;
    no_screen.screen = false;
    let observe_denied = observe(&backend, json!({}), no_screen);
    assert_error(
        &observe_denied,
        "TOOL_DISABLED: screen observation was turned off.",
    );
    let verify_denied = computer(
        &backend,
        json!({
            "actions": [{"type": "wait", "ms": 0}],
            "verify": {"until": "window_exists", "match": "x"}
        }),
        no_screen,
    );
    assert_error(
        &verify_denied,
        "TOOL_DISABLED: verification and result capture need the See the screen permission.",
    );
    let capture_denied = computer(
        &backend,
        json!({"actions": [{"type": "wait", "ms": 0}], "captureAfter": true}),
        no_screen,
    );
    assert_error(
        &capture_denied,
        "TOOL_DISABLED: verification and result capture need the See the screen permission.",
    );

    let mut no_control = caps;
    no_control.control = false;
    let click_denied = computer(
        &backend,
        json!({"actions": [{"type": "click_ref", "ref": "s00000001:0"}]}),
        no_control,
    );
    assert_error(
        &click_denied,
        "TOOL_DISABLED: mouse and keyboard control is disabled by the current ComGu permissions. Ask the user to enable \"Control mouse and keyboard\" in the app, then retry.",
    );
    let wait_only = computer(
        &backend,
        json!({"actions": [{"type": "wait", "ms": 0}]}),
        no_control,
    );
    assert_eq!(assert_ok(&wait_only), "Done 1/1 via local: wait.");
    let clipboard_attempt = computer(
        &backend,
        json!({"actions": [{"type": "read_clipboard"}]}),
        no_control,
    );
    assert_error(
        &clipboard_attempt,
        "PARTIAL_BATCH: completed_count=0 failed_index=0. TOOL_UNAVAILABLE:",
    );

    let mut no_clipboard_read = caps;
    no_clipboard_read.clipboard_read = false;
    let read_denied = computer(
        &backend,
        json!({"actions": [{"type": "read_clipboard"}]}),
        no_clipboard_read,
    );
    assert_error(
        &read_denied,
        "TOOL_DISABLED: read_clipboard needs the Read the clipboard permission.",
    );

    let mut no_clipboard_write = caps;
    no_clipboard_write.clipboard_write = false;
    let write_denied = computer(
        &backend,
        json!({"actions": [{"type": "write_clipboard", "text": "x"}]}),
        no_clipboard_write,
    );
    assert_error(
        &write_denied,
        "TOOL_DISABLED: write_clipboard needs the Replace clipboard text permission.",
    );

    let mut no_desktop = caps;
    no_desktop.control = false;
    no_desktop.clipboard_read = false;
    no_desktop.clipboard_write = false;
    let all_denied = computer(
        &backend,
        json!({"actions": [{"type": "wait", "ms": 0}]}),
        no_desktop,
    );
    assert_error(
        &all_denied,
        "TOOL_DISABLED: mouse and keyboard control is disabled and no clipboard permission is active.",
    );
}

#[test]
fn owner_grant_revocation_between_admission_and_dispatch_stops_batch() {
    use std::sync::{Arc, atomic::AtomicUsize};
    let bridge = bridge_with_fixture("live-owner-authority", rich_fixture());
    let checks = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&checks);
    let caps = desktop_capabilities();
    let authority: comgu_mcp_server::DesktopOwnerAuthority = Arc::new(move || {
        // Call-lock preflight (1), first admission/dispatch (2/3), second
        // admission (4). Revoke only at the second immediate dispatch check.
        if calls.fetch_add(1, Ordering::SeqCst) < 4 {
            caps
        } else {
            EffectiveCapabilities::default()
        }
    });
    let arguments = json!({"actions": [
        {"type": "type", "text": "first"},
        {"type": "type", "text": "second"}
    ]});
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let result = runtime.block_on(bridge.backend.call(DesktopToolCall {
        tool: DesktopTool::Computer,
        arguments: &arguments,
        request_id: None,
        live: LiveContext { capabilities: caps },
        owner_authority: Some(authority),
    }));
    let body = assert_error(&result, "PARTIAL_BATCH: completed_count=1 failed_index=1.");
    assert!(body.contains("TOOL_DISABLED: missing grant"), "{body}");
    assert_eq!(checks.load(Ordering::SeqCst), 5);
}

#[test]
fn synthetic_driver_echo_mode_and_capability_denials_against_a_real_driver() {
    let _process_fixture = synthetic_process_fixture();
    let driver = synthetic_driver_binary();
    let backend = CuaDesktopBackend::new(&driver).expect("backend");
    let caps = desktop_capabilities();

    let windows = observe(&backend, json!({"what": "windows"}), caps);
    assert_eq!(assert_ok(&windows), "No visible windows match.");

    let click = computer(
        &backend,
        json!({"actions": [{"type": "click_ref", "ref": "s00000001:0"}]}),
        caps,
    );
    assert_eq!(assert_ok(&click), "Done 1/1 via driver: click_ref.");

    let clipboard = computer(
        &backend,
        json!({"actions": [{"type": "read_clipboard"}]}),
        caps,
    );
    assert_eq!(
        assert_ok(&clipboard),
        "Done 1/1 via driver: read_clipboard.\nClipboard read 1: (empty)"
    );

    let mut no_clipboard_read = caps;
    no_clipboard_read.clipboard_read = false;
    let denied = computer(
        &backend,
        json!({"actions": [{"type": "read_clipboard"}]}),
        no_clipboard_read,
    );
    assert_error(
        &denied,
        "TOOL_DISABLED: read_clipboard needs the Read the clipboard permission.",
    );
}

// The actual OAuth gateway and exact same CUA adapter are exercised against
// the synthetic driver only. Pause at the second real adapter dispatch check
// to prove that rotating/removing the bearer after request admission cannot
// authorize the next action of an already running batch.
#[cfg(unix)]
#[path = "support/gateway.rs"]
mod gateway_support;
#[cfg(unix)]
#[path = "support/mod.rs"]
mod runtime_support;

#[cfg(unix)]
#[test]
fn gemini_full_desktop_reuses_cua_and_revokes_queued_oauth_authority() {
    use comgu_core_runtime::{
        ConnectionConfig, CoreRuntime, CoreRuntimeConfig, GeminiGatewayConfig, RouteSpec, Settings,
        SettingsEdit,
    };
    use comgu_profile::ProfileLease;
    use gateway_support as gw;
    use std::sync::{Arc, atomic::AtomicUsize, mpsc};
    use std::time::Duration;

    struct Pause {
        reached: mpsc::SyncSender<()>,
        proceed: Mutex<mpsc::Receiver<()>>,
    }
    struct PausingCua {
        backend: CuaDesktopBackend,
        pause: Mutex<Option<Pause>>,
        pause_after_result: Mutex<Option<Pause>>,
    }
    impl DesktopBackend for PausingCua {
        fn call<'a>(
            &'a self,
            mut request: DesktopToolCall<'a>,
        ) -> comgu_mcp_server::BoxFuture<'a, ToolOutcome> {
            if let Some(pause) = self.pause.lock().unwrap().take() {
                let proof = request
                    .owner_authority
                    .take()
                    .expect("host passes scoped live authority");
                let checks = AtomicUsize::new(0);
                request.owner_authority = Some(Arc::new(move || {
                    // Same actual adapter checks as the direct bridge regression:
                    // call lock, first admit/dispatch, second admit/dispatch.
                    if checks.fetch_add(1, Ordering::SeqCst) == 4 {
                        if pause.reached.send(()).is_err()
                            || pause
                                .proceed
                                .lock()
                                .unwrap()
                                .recv_timeout(Duration::from_secs(5))
                                .is_err()
                        {
                            return EffectiveCapabilities::default();
                        }
                    }
                    proof()
                }));
            }
            let after = self.pause_after_result.lock().unwrap().take();
            Box::pin(async move {
                let result = self.backend.call(request).await;
                if let Some(after) = after {
                    tokio::task::spawn_blocking(move || {
                        after.reached.send(()).unwrap();
                        after
                            .proceed
                            .lock()
                            .unwrap()
                            .recv_timeout(Duration::from_secs(5))
                            .unwrap();
                    })
                    .await
                    .unwrap();
                }
                result
            })
        }
    }

    let Bridge {
        backend,
        _scratch: _driver_scratch,
        _process_fixture,
    } = bridge_with_fixture("gemini-full-desktop", rich_fixture());
    let backend = Arc::new(PausingCua {
        backend,
        pause: Mutex::new(None),
        pause_after_result: Mutex::new(None),
    });
    let scratch = runtime_support::Scratch::new("gemini-full-desktop");
    let profile = scratch.profile();
    let root = scratch.dir("project");
    {
        let _lease = ProfileLease::try_acquire(&profile).unwrap();
        Settings::edit(&profile, SettingsEdit::Add(root)).unwrap();
        Settings::edit(
            &profile,
            SettingsEdit::Share {
                alias: "project".into(),
                chatgpt: true,
                gemini: "read".into(),
            },
        )
        .unwrap();
    }
    let start = |restore: bool| {
        let route = if restore {
            GeminiGatewayConfig::restore(0)
        } else {
            GeminiGatewayConfig::start(
                RouteSpec::Manual {
                    issuer: gw::MANUAL_ISSUER.into(),
                },
                0,
            )
        };
        CoreRuntime::start(
            CoreRuntimeConfig::new(&profile)
                .with_connections(ConnectionConfig::new().with_gateway(route))
                .with_capabilities(desktop_capabilities())
                .with_desktop_backend(backend.clone()),
            ProfileLease::try_acquire(&profile).unwrap(),
        )
        .unwrap()
    };
    let pair = |runtime: &CoreRuntime| {
        let client = gw::TestClient::new(runtime.gateway_port().unwrap());
        let pin = runtime.gateway().unwrap().arm().unwrap().pin;
        let registered = gw::register_client(&client, &[], "client_secret_post").json();
        gw::authorize_and_exchange(
            &client,
            gw::MANUAL_ISSUER,
            registered["client_id"].as_str().unwrap(),
            registered["client_secret"].as_str().unwrap(),
            &pin,
            "client_secret_post",
            &[],
            &[],
        )
        .access
    };
    let projection = |runtime: &CoreRuntime| -> comgu_local_control::state::SurfaceState {
        use comgu_local_control::{Method, Request, host::Dispatch};
        let reply = runtime.dispatch().handle(Request::new(Method::ToolsState));
        comgu_local_control::state::decode_tools_state_reply(reply.body())
            .unwrap()
            .surfaces
            .into_iter()
            .find(|surface| surface.surface == "gemini")
            .unwrap()
    };
    let names = |response: gw::TestResponse| -> Vec<String> {
        assert_eq!(response.status, 200, "{}", response.text());
        response.rpc()["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let runtime = start(false);
    let off = projection(&runtime);
    assert!(
        !off.capabilities.screen
            && !off.capabilities.control
            && !off.capabilities.clipboard_read
            && !off.capabilities.clipboard_write
    );
    assert!(
        off.tools
            .iter()
            .all(|tool| tool.name != "observe" && tool.name != "computer")
    );
    let old_access = pair(&runtime);
    let client = gw::TestClient::new(runtime.gateway_port().unwrap());
    assert_eq!(
        names(client.mcp(Some(&old_access), &gw::list_body(), &[])),
        ["read", "view_image", "find"]
    );
    assert!(
        client
            .mcp(
                Some(&old_access),
                &gw::call_body(json!(10), "observe", json!({})),
                &[]
            )
            .rpc()["error"]
            .is_object()
    );
    runtime.gateway().unwrap().save_route("project").unwrap();
    Settings::edit(&profile, SettingsEdit::GeminiDesktopEnabled(true)).unwrap();
    assert_eq!(
        client.mcp(Some(&old_access), &gw::list_body(), &[]).status,
        401
    );
    assert!(runtime.shutdown().completed());

    let runtime = start(true);
    let client = gw::TestClient::new(runtime.gateway_port().unwrap());
    assert_eq!(
        client.mcp(Some(&old_access), &gw::list_body(), &[]).status,
        401
    );
    let access = pair(&runtime);
    assert_eq!(
        names(client.mcp(Some(&access), &gw::list_body(), &[])),
        ["read", "view_image", "find", "observe", "computer"]
    );
    let projected = projection(&runtime);
    assert!(
        projected.capabilities.screen
            && projected.capabilities.control
            && projected.capabilities.clipboard_read
            && projected.capabilities.clipboard_write
    );
    assert!(
        projected
            .tools
            .iter()
            .any(|tool| tool.name == "observe" && tool.live)
    );
    assert!(
        projected
            .tools
            .iter()
            .any(|tool| tool.name == "computer" && tool.live)
    );
    assert_eq!(client.mcp(None, &gw::list_body(), &[]).status, 401);
    let init = client.mcp(Some(&access), &gw::initialize_body(), &[]).rpc();
    assert!(
        init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("not isolated to a window")
    );
    let raw_port = runtime.mcp_port().unwrap();
    let raw = runtime_support::url_path(runtime.gemini_url().unwrap(), raw_port);
    assert_eq!(
        runtime_support::tool_names(&runtime_support::post_json(
            raw_port,
            raw,
            &runtime_support::list_body(false)
        )),
        ["read", "view_image", "find"]
    );
    assert!(
        runtime_support::post_json(
            raw_port,
            raw,
            &runtime_support::call_body(json!(11), "observe", json!({}))
        )
        .sse_json()["error"]
            .is_object()
    );

    let observed = client
        .mcp(
            Some(&access),
            &gw::call_body(json!(12), "observe", json!({"what":"window", "window":101})),
            &[],
        )
        .rpc();
    assert!(
        observed["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Notepad"),
        "{observed}"
    );
    assert!(
        observed["result"]["content"]
            .as_array()
            .unwrap()
            .iter()
            .any(|part| part["type"] == "image")
    );
    let focus = client
        .mcp(
            Some(&access),
            &gw::call_body(
                json!(13),
                "computer",
                json!({"actions":[{"type":"focus","window":101}]}),
            ),
            &[],
        )
        .rpc();
    assert_ne!(focus["result"]["isError"], true, "{focus}");
    assert!(
        focus["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Done 1/1")
    );
    let background = client.mcp(Some(&access), &gw::call_body(json!(14), "computer", json!({"actions":[{"type":"click_ref","ref":"s00000001:0","delivery_mode":"background"}]})), &[]).rpc();
    assert_eq!(background["result"]["isError"], true, "{background}");

    let (reached_tx, reached_rx) = mpsc::sync_channel(1);
    let (proceed_tx, proceed_rx) = mpsc::sync_channel(1);
    *backend.pause.lock().unwrap() = Some(Pause {
        reached: reached_tx,
        proceed: Mutex::new(proceed_rx),
    });
    let gateway_port = runtime.gateway_port().unwrap();
    let worker = std::thread::spawn(move || {
        gw::TestClient::new(gateway_port).mcp(
            Some(&access),
            &gw::call_body(
                json!(15),
                "computer",
                json!({"actions":[{"type":"type","text":"first"},{"type":"type","text":"second"}]}),
            ),
            &[],
        )
    });
    reached_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("second dispatch reached");
    runtime
        .gateway()
        .unwrap()
        .revoke()
        .expect("owner revokes OAuth while GUI batch runs");
    proceed_tx.send(()).unwrap();
    let batch = worker.join().unwrap().rpc();
    assert_eq!(batch["result"]["isError"], true, "{batch}");
    assert!(
        batch["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("PARTIAL_BATCH: completed_count=1 failed_index=1."),
        "{batch}"
    );
    let desktop = runtime_support::url_path(runtime.desktop_url().unwrap(), raw_port);
    let local = runtime_support::post_json(
        raw_port,
        desktop,
        &runtime_support::call_body(
            json!(16),
            "computer",
            json!({"actions":[{"type":"wait","ms":0}]}),
        ),
    )
    .sse_json();
    assert_ne!(local["result"]["isError"], true, "{local}");
    let renewed = pair(&runtime);
    // Native capture itself returns a real fixture PNG. Revocation after
    // native completion but before delivery must withhold that image.
    let (captured_tx, captured_rx) = mpsc::sync_channel(1);
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    *backend.pause_after_result.lock().unwrap() = Some(Pause {
        reached: captured_tx,
        proceed: Mutex::new(release_rx),
    });
    let capture_worker = std::thread::spawn(move || {
        gw::TestClient::new(gateway_port).mcp(
            Some(&renewed),
            &gw::call_body(json!(17), "observe", json!({"what":"window", "window":101})),
            &[],
        )
    });
    captured_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("synthetic capture already completed");
    runtime.gateway().unwrap().revoke().unwrap();
    release_tx.send(()).unwrap();
    let withheld = capture_worker.join().unwrap().rpc();
    assert_eq!(withheld["result"]["isError"], true);
    assert!(
        withheld["result"]["content"]
            .as_array()
            .unwrap()
            .iter()
            .all(|part| part["type"] != "image" && !part.to_string().contains("Notepad")),
        "{withheld}"
    );
    let renewed = pair(&runtime);
    Settings::edit(&profile, SettingsEdit::GeminiDesktopEnabled(false)).unwrap();
    assert_eq!(
        client.mcp(Some(&renewed), &gw::list_body(), &[]).status,
        401
    );
    let revoked = projection(&runtime);
    assert!(
        !revoked.capabilities.screen
            && !revoked.capabilities.control
            && !revoked.capabilities.clipboard_read
            && !revoked.capabilities.clipboard_write
    );
    assert!(
        !revoked
            .tools
            .iter()
            .any(|tool| (tool.name == "observe" || tool.name == "computer") && tool.live)
    );
    assert!(runtime.shutdown().completed());
    drop(backend);
}
