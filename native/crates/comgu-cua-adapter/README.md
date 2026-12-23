# ComGu v5: lazy-loaded CUA sidecar adapter

Phase 8 adapter crate (`comgu-cua-adapter`) that wires the pure lifecycle
coordinator in `native/crates/comgu-cua-lifecycle` to a real sidecar child
process, timers, host authorization and live capability grants.

This crate is the adapter shell, not a GUI driver. It does not capture pixels,
synthesize input, touch the clipboard, prompt for OS permissions, install or
download anything, or expose a network endpoint. The concrete driver protocol
and platform primitives remain behind the sidecar process. The bundled
`comgu-cua-synthetic-driver` binary is a **test fixture only** (it is never
packaged and is not a production driver).

## Contract

- **Lazy start:** the sidecar is spawned only when an authorized,
  capability-granted GUI request is accepted. Non-GUI work never calls the
  adapter. A refused request (authorizer denial, missing grant, oversized
  payload) produces no lifecycle effect and no process.
- **Readiness:** requests wait for the driver's `ready` handshake (protocol
  version and capability list). Nothing is dispatched before readiness; the
  startup deadline is enforced by the lifecycle (`startup_ms`, default 15 s).
- **Single instance:** one serialized owner thread owns the lifecycle and the
  single child process. Concurrent requests during startup coalesce onto one
  `Start`; a new `Start` is refused if a previous child is still owned.
- **Health and crash detection:** while `READY`/`IDLE` the adapter sends
  `ping` frames every `health_interval_ms` and requires a matching `pong`
  within `health_timeout_ms`; a missed or mismatched pong is a runtime fault.
  A child exit is detected from stdout EOF plus `try_wait` (with a short
  `exit_grace_ms` window so a closing pipe is not misread as a live fault).
  A driver crash never panics or exits Core: the active request is reported
  `Interrupted(DriverExited)`, pending requests `NotStarted(DriverExited)`,
  and the lifecycle recovers after `recovery_backoff_ms`.
- **Idle timeout:** `idle_ms` defaults to **120 s**. The driver is retired only
  from `IDLE`, which the lifecycle enters only when no job is active and the
  pending queue is empty. A request that arrives during `STOPPING` is accepted
  and waits for confirmed exit, recovery backoff and a fresh readiness
  handshake on a new generation.
- **No zombies or orphans:** the owner always kills and reaps its direct child
  on stop timeout, shutdown, drop and owner-thread unwind. Graceful stop sends
  `shutdown` and closes stdin; the sidecar contract requires the driver to exit
  on stdin EOF and not leave descendants holding stdio. The adapter never
  spawns a second child while one is owned.
- **No public endpoint:** the only transport is newline-delimited JSON over the
  child's private stdin/stdout pipes (`Stdio::piped()`); stderr is discarded.
  The crate contains no socket, listener, HTTP client or network code (a test
  scans `src/` for network APIs).
- **Capability guard:** operations map to required capabilities
  (`observe` → screen, `control` → control, `clipboard_read` →
  clipboard read, `clipboard_write` → clipboard write). The adapter checks the
  injected authorizer and the live `GrantTable` before accepting a request and
  rechecks authorizer, grants and the driver-reported capabilities immediately
  before dispatch. A revoked grant or unsupported capability never reaches the
  driver.
- **Fail closed:** malformed, unknown, oversized, out-of-order or unsolicited
  driver frames are protocol faults; a fault quarantines the generation
  (`RuntimeFault`/`StartupFailed`), stops the child and requires confirmed exit
  before recovery. A driver error without explicit `applied: false` is treated
  as `Unknown`, never as success or cancellation. Stop that cannot be confirmed
  leaves the lifecycle `FAILED` and blocks new admission.

## Lifecycle mapping

| Lifecycle phase | Adapter behavior |
| --- | --- |
| `STOPPED` | No process, no timer, no polling; blocks on the command channel |
| `STARTING` | Spawns the sidecar once; waits for `ready`; startup deadline armed |
| `READY` | Dispatches the next pending request immediately |
| `BUSY` | One active request; job deadline and cancel grace armed |
| `IDLE` | Health pings; 120 s idle deadline; new request reuses the generation |
| `STOPPING` | Sends `shutdown`, closes stdin, waits for exit; new requests queue |
| `FAILED` | Stop unconfirmed; force-kill and reap retried; admission blocked |
| `RECOVERING` | Backoff, then `STOPPED`; fresh demand starts a new generation |

The pure coordinator (`comgu-cua-driver-lifecycle`) remains the single source
of truth for transitions, queue bounds (16 pending by default), generation
matching, cancellation grace and shutdown semantics.

## Wire protocol (version 1)

Adapter → driver (stdin, one JSON object per line):

- `{"type":"ping","id":N}`
- `{"type":"execute","id":N,"op":"observe|control|clipboard_read|clipboard_write","payload":...}`
- `{"type":"cancel","id":N}`
- `{"type":"shutdown"}`

Driver → adapter (stdout, one JSON object per line):

- `{"type":"ready","protocol":1,"capabilities":["screen","control","clipboard_read","clipboard_write"]}`
- `{"type":"pong","id":N}`
- `{"type":"result","id":N,"ok":true,"payload":...}`
- `{"type":"result","id":N,"ok":false,"applied":false,"cancelled":false,"code":"...","error":"..."}`

Frames are strict: unknown types, unknown fields, missing fields, wrong types,
non-UTF-8 lines and lines over `max_frame_bytes` (default 8 MiB) are rejected.
`ok:false` with `applied:false` settles the request as a driver rejection with
no side effect and keeps the driver; `ok:false` without that proof (or with
`applied:true`) is an unknown outcome that quarantines the driver.

## Public API

```rust
let grants = Arc::new(GrantTable::new(CapabilitySet::SCREEN | CapabilitySet::CONTROL));
let adapter = CuaAdapter::new(
    AdapterConfig::default(),                 // idle 120 s, health 5 s / 2 s, payload 256 KiB
    SidecarCommand::new("path/to/sidecar"),   // fixed program, args and env
    Arc::new(|request: &GuiRequest| Ok(())),  // trusted host authorizer
    Arc::clone(&grants),
)?;
let response = adapter.execute(GuiRequest::new(Operation::Observe, json!({})))?;
adapter.shutdown()?;
```

- `CuaAdapter::submit` returns a `JobHandle` (`wait`, `cancel`); `execute` is
  submit + wait. `phase()` reports the current phase (and the last cached phase
  after shutdown). `shutdown()` is idempotent and waits for confirmed exit.
- `CuaAdapter` is `Send + Sync + Clone`; dropping the last handle shuts the
  adapter down and stops the sidecar. Core should call the blocking API from a
  blocking task.
- `Authorizer::authorize` runs on the serialized owner thread before acceptance
  and again before dispatch. It must be local, fast and non-blocking; user
  approval and request-id deduplication belong upstream.
- `GrantTable` is lock-free and may be updated live by the host; the adapter
  re-reads it at both checkpoints.

## Owner integration requirements

- The sidecar must be an owned executable launched with fixed arguments; it
  must speak protocol 1, exit on stdin EOF, and not leave descendants holding
  its stdio. The adapter kills and reaps only its direct child.
- The host must supply a real authorizer and the current OS permission grants;
  the adapter never grants, prompts for or infers permissions.
- Request payloads are opaque driver arguments bounded by `max_payload_bytes`
  (default 256 KiB); response frames are bounded by `max_frame_bytes`.
- The adapter does not persist jobs, deduplicate request ids, or reconcile
  outcomes after Core restart; those remain with the Job Engine and the host.

## Verification

Local Windows x64 (Rust 1.97.1 `x86_64-pc-windows-gnu`, `CARGO_TARGET_DIR` and
test temp on `D:`, every cargo command wrapped with the shared build-slot
wrapper):

- `cargo fmt --manifest-path native/Cargo.toml --all -- --check`: clean.
- `cargo test --manifest-path native/Cargo.toml --locked --workspace`: green.
- `cargo clippy --manifest-path native/Cargo.toml --locked --workspace --all-targets -- -D warnings`: clean.
- `comgu-cua-adapter` tests: 12 unit + 5 capability + 12 failure + 10 lifecycle
  + 1 network-surface = 40 tests, all passing against the synthetic driver
  child process. Coverage includes lazy start, authorization refusal before
  start, concurrent startup coalescing, single-instance reuse, readiness wait,
  idle retirement and restart, idle never stopping active/pending work, a new
  request during shutdown, graceful shutdown, drop, hung-driver kill after the
  stop deadline, crash during a job and while idle with recovery, health-check
  failure, startup failure/malformed ready/wrong protocol/startup timeout,
  malformed/unsolicited/oversized frames, driver error with and without
  no-effect proof, job timeout, confirmed and unconfirmed cancellation, pending
  cancellation, live grant revocation before dispatch, driver capability
  mismatch, payload bound and the no-network source scan.
- Hosted `v5_native_probe` run: see the lane report (Linux x64, Windows x64,
  macOS arm64).

## NOT_RUN

- A real CUA driver (upstream `cua-driver` or an owned capture/input sidecar),
  live GUI capture/input/clipboard, OS permission prompts and real screen or
  accessibility access.
- Packaging, bundling, signing, installation or release of any sidecar.
- Local macOS/Linux execution (covered only by the hosted probe when run).
- Resource/latency measurements of a real driver process.
