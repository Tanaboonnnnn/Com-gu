# ComGu v5: owned CUA driver sidecar

`comgu-cua-driver` is the owned, optional Computer Use driver binary for
ComGu v5. It speaks protocol version 1 over private stdio pipes to
`comgu-cua-adapter` and implements a narrow, documented operation allowlist.
It is deliberately small: **no network crates, no telemetry, no updater, no
HTTP server, no PowerShell, no Node, no cloud, no perception extension**.

The adapter (`native/crates/comgu-cua-adapter`) remains the integration layer:
lazy start only on an authorized GUI request, host authorization, live
capability grants, single-instance lifecycle, health pings, 120 s idle
retirement, crash recovery and fail-closed frame parsing. The driver is a
separate binary configured by the host through the adapter's `SidecarCommand`.

## Configuration

The adapter does not search `PATH` or read an environment variable to find a
driver. The host passes a fixed `SidecarCommand`:

```rust
let sidecar = SidecarCommand::new("C:/Program Files/ComGu/comgu-cua-driver.exe");
// optional fixed args/env: .arg("--...").env("KEY", "VALUE")
let adapter = CuaAdapter::new(config, sidecar, authorizer, grants)?;
```

`comgu-cua-driver` takes **no arguments** and reads **no environment
variables**. It is spawned with piped stdin/stdout; stderr is discarded by the
adapter. The only transport is newline-delimited JSON over those pipes; there
is no listener, socket or public endpoint.

## Protocol (version 1)

On start the driver writes exactly one line to stdout:

```json
{"type":"ready","protocol":1,"capabilities":["screen","control","clipboard_read","clipboard_write"]}
```

Adapter → driver (stdin, one JSON object per line, strict `deny_unknown_fields`,
input line bound 1 MiB):

- `{"type":"ping","id":N}` → `{"type":"pong","id":N}`
- `{"type":"execute","id":N,"op":"observe|control|clipboard_read|clipboard_write","payload":{...}}`
- `{"type":"cancel","id":N}` → sets the in-flight job's cancel flag
- `{"type":"shutdown"}` → exit 0

Driver → adapter (stdout, protocol only):

- `{"type":"ready","protocol":1,"capabilities":[...]}`
- `{"type":"pong","id":N}`
- `{"type":"result","id":N,"ok":true,"applied":true,"payload":{...}}`
- `{"type":"result","id":N,"ok":false,"applied":false,"cancelled":false,"code":"...","error":"..."}`
- `{"type":"result","id":N,"ok":false,"applied":false,"cancelled":true,"code":"CANCELLED","error":"cancelled"}`

Semantics:

- `applied:false` means the driver proved no side effect happened (validation
  error, unknown window, blocked before input). The adapter reports a clean
  driver rejection and keeps the driver.
- `applied:true` on `ok:false` means a side effect may have happened (partial
  `SendInput`, clipboard cleared but publish failed). The adapter treats the
  outcome as unknown and quarantines the driver.
- Unknown op, unknown action, unknown fields, wrong types and out-of-range
  values return `ok:false`, `applied:false`, `code:"INVALID_ARGUMENT"`; the
  driver never crashes on a bad payload.
- One job is in flight at a time. A second `execute` while busy returns
  `code:"BUSY"`, `applied:false`. `cancel` cancels `wait`, `drag` and `type`
  at bounded checkpoints; quick operations may finish before cancel arrives.
- Malformed input lines are ignored with a generic stderr diagnostic (never
  the payload). An oversized input line exits 2. Stdin EOF exits 0.
- Diagnostics go to stderr only and never include payloads, clipboard text,
  window titles or secrets.

## Operations and payload schemas

All payloads are JSON objects. Unknown fields are rejected. Optional `session`
labels are accepted on most actions (1–200 chars); ordinary actions create or
reuse an active session and never revive an ended one.

### `observe`

| `action` | Payload | Result |
| --- | --- | --- |
| `screenshot` | `target?` (`"screen"` default, `{"window":id}`, `{"kind":"window","pid":p,"window_id":id}`, `{"kind":"desktop","display_id":"primary"}`), `max_width?` (1–2560, default 1280), `max_image_dimension?` (0–2560, long-edge cap; 0 = native capped at 2560; cannot combine with `max_width`) | `{image_base64, mime:"image/png", width, height, scale, frame_id, origin:{x,y}, source_width, source_height}` |
| `list_windows` | `pid?`, `on_screen_only?` | `{windows:[{id, window_id, pid, app_name, title, class, rect:{x,y,width,height}, bounds:{...}, is_on_screen, minimized, foreground, z_index}], truncated}` |
| `list_apps` | `{}` | `{apps:[{pid, name, running, active, launch_path?}]}` |
| `get_window_state` | `window_id` (required), `pid?`, `query?` (≤300 chars), `include_accessibility_tree?` (default true), `include_screenshot?` (default true), `max_elements?` (1–1000, default 200), `max_depth?` (1–64, default 12), `timeout_ms?` (100–10000, default 1000), `max_image_dimension?` | `{pid, window_id, app_name, window_title, window_bounds, snapshot_id, elements:[{element_index, role, depth, element_token, label?, value?, enabled?, selected?, is_password?, actions?, parent_index?, frame?}], element_count, returned_element_count, elements_complete, truncated, truncation_reason?, degraded?, degraded_reason?, screenshot?}` |
| `get_desktop_state` | `max_image_dimension?` (default 1280) | `{platform, display:"primary", screenshot_width, screenshot_height, screen_width, screen_height, scale_factor, screenshot_mime_type:"image/png", image_base64, frame_id, scale, origin, source_width, source_height}` |
| `get_screen_size` | `{}` | `{width, height, scale_factor, virtual:{x,y,width,height}}` |
| `get_cursor_position` | `{}` | `{x, y, available:true}` |
| `start_session` / `get_session` / `end_session` | `session?` | session record / `{session, active:false}` |
| `list_sessions` | `{}` | `{sessions:[...], next_cursor:null}` |
| `sessions` | `operation: "start"|"get"|"list"|"end"`, `session?` | same as above |

Screenshot details:

- `target:"screen"` captures the virtual desktop with GDI `BitBlt` (the
  `CopyFromScreen` equivalent). `target:{"window":id}` captures that exact
  window with `PrintWindow(PW_RENDERFULLCONTENT)` and **never** falls back to
  desktop pixels; if the window is minimized or `PrintWindow` fails the result
  is `CAPTURE_FAILED`.
- PNG encoding uses the `png` crate (RGBA, fast compression). Captures are
  downscaled with bilinear filtering when wider than the cap. Encoded base64
  is bounded to 5.5 MB so the result frame stays below the adapter's 8 MiB
  frame bound; larger captures return `CAPTURE_TOO_LARGE` (`applied:false`).
- `width`/`height` are the returned PNG dimensions; `scale = width /
  source_width`; `origin` is the desktop pixel of the capture's top-left
  corner. To map a screenshot pixel `(sx, sy)` to a desktop pixel:
  `desktop = origin + (sx, sy) / scale`.
- `frame_id` is a monotonically increasing capture id (driver-local).

Accessibility walk (`get_window_state`):

- Windows uses a bounded MSAA (`IAccessible`) walk with `max_elements`,
  `max_depth` and a wall-clock `timeout_ms` budget; a walk that hits a budget
  returns a partial tree flagged `truncated` with `truncation_reason`
  (`max_elements`, `max_depth`, `timeout`, `budget`). When MSAA is unavailable
  or empty, a bounded child-window enumeration provides elements and the
  result is flagged `degraded` (`msaa_unavailable` / `msaa_empty`).
- `element_token` is `s<snapshot:08x>:<index>` and is valid for the last 16
  snapshots. `click` with `element_token` resolves the stored element frame
  center and clicks there in the foreground; unknown/expired tokens return
  `STALE_ELEMENT_TOKEN` (`applied:false`).

### `control`

| `action` | Payload | Result |
| --- | --- | --- |
| `click` | `x`,`y` or `element_token`; `target?`; `delivery_mode?` (`foreground` default, `background`); `button?` (`left` default, `right`, `middle`); `count?` (1–3) | `{effect, route, button, count, cursor?, foreground?}` |
| `double_click` | same as `click` without `count` (count fixed to 2) | same |
| `move` / `move_cursor` | `x`, `y`, `target?` | `{effect, route:"sendinput", cursor}` |
| `drag` | `from_x`,`from_y`,`to_x`,`to_y` or `path:[{x,y}...]` (2–64 points); `duration_ms?` (0–10000); `steps?` (1–200, default 12); `button?`; `modifier?` (≤4 of ctrl/alt/shift/win); `target?`; `delivery_mode?` | `{effect, route, button, cursor?}` |
| `scroll` | `x`,`y`; `direction?` (`up`/`down`/`left`/`right`) with `amount?` (1–50) and `by?` (`line` default, `page`); or `scroll_x?`/`scroll_y?` (−10000..10000, positive y = scroll down); `target?`; `delivery_mode?` | `{effect, route}` |
| `type` / `type_text` | `text` (≤4000 chars), `target?` | `{effect, route:"sendinput", chars}` |
| `press_key` | `key` (name or single printable ASCII char), `modifiers?` (≤4), `target?` | `{effect, route:"sendinput", key}` |
| `hotkey` | `keys` (2–6 key names), `target?` | `{effect, route:"sendinput", keys}` |
| `keypress` | `keys` (1–6 key names), `target?` | same as `hotkey` |
| `focus_window` / `focus` | `window` (id) | `{effect:"confirmed", route:"focus", focused:true, foreground}` |
| `set_window_frame` | `window_id`, `pid?`, `x`,`y`,`width`,`height` | `{effect:"confirmed"|"partial", route:"set_window_pos", bounds}` |
| `invoke_menu` | `window_id`, `pid?`, `path` (1–16 labels, trimmed, case-sensitive), `delivery_mode?` | `{effect:"confirmed", route:"menu", command_id}` |
| `wait` | `ms?` (0–10000) | `{waited_ms}` (cancellable) |
| `start_session` / `get_session` / `end_session` / `list_sessions` / `sessions` | as in `observe` | same |

Key names: `ctrl`/`control`, `alt`, `shift`, `win`/`super`/`cmd`, `enter`/`return`,
`tab`, `esc`/`escape`, `space`, `backspace`, `delete`/`del`, `insert`, `home`,
`end`, `pageup`, `pagedown`, `up`, `down`, `left`, `right`, `f1`–`f12`,
`printscreen`, `capslock`, or a single printable ASCII character.

Coordinates and delivery:

- Desktop targets use virtual-desktop pixels (the same space as
  `list_windows` bounds and `get_desktop_state`). Window targets use
  window-local pixels (origin = the window's top-left corner from
  `list_windows`). Out-of-desktop points are rejected with `INVALID_ARGUMENT`.
- Foreground input uses `SendInput` with absolute coordinates normalized to
  0..65535 across the virtual desktop (`MOUSEEVENTF_ABSOLUTE |
  MOUSEEVENTF_VIRTUALDESK`), Unicode keyboard events (`KEYEVENTF_UNICODE`),
  virtual keys and wheel events. Chords hold modifiers for 35 ms before
  release; typing flushes in batches of 200 events; drags pace steps (12 ms
  default, or `duration_ms / steps`).
- Background delivery is available for window targets only: `click`, `scroll`
  and `drag` post `WM_*` messages to the window without moving the pointer or
  focus. Desktop targets refuse `background` with `BACKGROUND_UNAVAILABLE`
  (`applied:false`).
- `focus_window` uses `SetForegroundWindow` with the v4 fallback
  (`AttachThreadInput` to the foreground thread, restore if minimized, and an
  ALT tap retry), then confirms the foreground change within 250 ms.
- `invoke_menu` resolves each label one live Win32 menu level at a time,
  refuses missing/ambiguous/disabled items and posts `WM_COMMAND` for the
  final command id. It never falls back to pixels.
- `set_window_frame` calls `SetWindowPos(SWP_NOZORDER | SWP_NOACTIVATE)` and
  verifies the resulting geometry with `GetWindowRect` (1 px tolerance).

### `clipboard_read` / `clipboard_write`

- `clipboard_read`: payload `{}` (optional `include_text`, `session`). Returns
  `{text, types:["text"], supported:true, privacy_sensitive:true,
  content_redacted_from_telemetry:true}`. Reads `CF_UNICODETEXT`, bounded to
  64,000 UTF-16 units (a trailing split surrogate is dropped). Non-text or
  empty clipboard returns `text:""`.
- `clipboard_write`: payload `{text}` (≤100,000 chars). Returns
  `{ok:true, supported:true, written_type:"text", types:["text"],
  privacy_sensitive:true, content_redacted_from_telemetry:true}`. Writes
  `CF_UNICODETEXT`; clipboard open is retried up to 10 times (20 ms apart).
- Clipboard content is never logged, persisted or included in errors.

## Platform status

| Platform | Status |
| --- | --- |
| Windows x64 | Complete: GDI/PrintWindow capture, SendInput, clipboard, EnumWindows, Toolhelp process list, MSAA walk + child-window fallback, Win32 menus, SetWindowPos, sessions, snapshots. |
| Linux x64 | Split point for a follow-up lane. `platform/unsupported.rs` compiles and returns `UNSUPPORTED_PLATFORM` (`applied:false`) for GUI/clipboard calls; protocol, validation, sessions and `wait` work. Planned: X11 (`XGetImage`, XTest, X selections) and Wayland portal (`org.freedesktop.portal.ScreenCast` + `RemoteDesktop` over the session bus). |
| macOS arm64 | Split point for a follow-up lane. Same fail-closed stub. Planned: AX (`AXUIElement`) bounded walk, ScreenCaptureKit capture, CGEvent input, NSPasteboard. |

The shared crate (protocol, strict payload parsing, validation, capture
scaling/PNG/base64, sessions, snapshot tokens, `Platform` trait) is complete
and OS-independent; a Linux or macOS lane only needs to add
`platform/linux.rs` or `platform/macos.rs` and wire it in `platform::current()`.

## Privacy and safety

- No network surface: a test scans `src/` for network APIs and for
  PowerShell/Node/HTTP strings.
- The driver never logs payloads, clipboard text, window titles or secrets.
- Tests create their own test window; they never capture, save or report the
  owner's real desktop. Full-screen capture is exercised in memory only,
  asserting PNG dimensions and never writing it to disk or printing it.
- Clipboard tests save the previous clipboard text, write a unique test
  string, verify the round trip and restore the previous text; content is
  never printed.
- `screenshot` of a window never falls back to desktop pixels; `PrintWindow`
  failure is reported as `CAPTURE_FAILED`.

## Verification

Local Windows x64 (Rust 1.97.1 `x86_64-pc-windows-gnu`, `CARGO_TARGET_DIR` on
`D:`, every cargo command wrapped with the shared build-slot wrapper):

```sh
export PATH="/c/Users/teant/mingw64/bin:$PATH"
export CARGO_TARGET_DIR=D:/comgu_v5/.capy-build/COMG-29
node D:/comgu_v5/.capy-build/build-slot.mjs -- cargo +1.97.1-x86_64-pc-windows-gnu fmt --manifest-path native/Cargo.toml --all -- --check
node D:/comgu_v5/.capy-build/build-slot.mjs -- cargo +1.97.1-x86_64-pc-windows-gnu clippy --manifest-path native/Cargo.toml --locked --workspace --all-targets -- -D warnings
node D:/comgu_v5/.capy-build/build-slot.mjs -- cargo +1.97.1-x86_64-pc-windows-gnu test --manifest-path native/Cargo.toml --locked --workspace
```

Test coverage:

- Unit tests: base64 vectors, PNG round trip, bilinear scaling, payload
  parsing/validation bounds, strict unknown-field rejection, key names, role
  mapping, session lifecycle, snapshot token expiry, wait/cancel.
- Protocol tests (`tests/protocol.rs`): drive the real binary over stdio —
  ready handshake, ping/pong, unknown op/action, invalid payload, malformed
  line recovery, cancel of an in-flight wait, shutdown and stdin EOF.
- Integration tests (`tests/integration.rs`): `comgu-cua-adapter` spawns the
  real `comgu-cua-driver` binary and runs observe (list_windows, window
  screenshot via PrintWindow, full-screen capture in memory, get_window_state,
  get_screen_size, get_cursor_position, list_apps, get_desktop_state), control
  (focus, move, click, double_click, scroll, type_text, press_key, hotkey,
  drag, set_window_frame, invoke_menu, wait), clipboard round trip with
  restore, and sessions. On non-Windows hosts the adapter+driver handshake and
  fail-closed `UNSUPPORTED_PLATFORM` path are exercised.
- `tests/no_network.rs`: scans `src/` for network APIs and PowerShell/Node/HTTP
  strings.

## NOT_RUN

- Real GUI capture/input on Linux and macOS (hosted runners are headless);
  those platform modules are the documented split point.
- Real UIA (as opposed to MSAA) tree walking, DPI-scaled multi-monitor
  coordinate edge cases, elevated (UIPI) windows, and OS permission prompts.
- Packaging, bundling, signing or installation of the driver binary.
- Resource/latency measurements of the driver process.
