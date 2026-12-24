# ComGu v5 in-process Core runtime

`comgu-core-runtime` composes the reviewed native pieces into one running Core
for an already authorized, leased v5 profile. It adds no new wire methods and
no new third-party dependencies beyond the workspace lockfile.

## Composition

`CoreRuntime::start(config, lease)` starts, in order:

1. the private `control.token` (existing or created while the lease is held);
2. the three independent MCP route tokens in `mcp-routes.json` (existing or
   created once, `0600` on Unix, never logged);
3. the durable job store and runtime (`v5-jobs.sqlite3`, `Mode::OpenExisting`
   with startup recovery when present, `Mode::CreateNew` otherwise) with the
   `exec_command` job handler registered;
4. the host-approved roots and `FileEngine` through `NativeCoreBackend`;
5. the terminal process manager (`ExecManager`) bound to the shared lease and
   the job recorder;
6. the loopback `McpServer` on `127.0.0.1:0` serving the Core surface and the
   Gemini combined surface (the Desktop surface keeps the default
   `TOOL_UNAVAILABLE` seam unless a desktop backend is supplied);
7. the bounded, secret-free `core.log` lifecycle log.

Any startup failure unwinds the already started pieces in reverse order and
releases the lease.

## Entry points

`comgu-cli` `start --profile <path>` (Unix) and the Linux Core entry
`comgu5-core --profile <path>` (`comgu-linux-core-entry`) both acquire the
profile lease, start `CoreRuntime`, bind the private control socket and serve
through `serve_control_unix` until an authenticated `shutdown`, then call
`shutdown()` and release the lease.

## Control dispatch

`CoreRuntime::dispatch()` returns a `comgu_local_control::host::Dispatch` with
the existing wire frames:

- `status` → `HostReply::health(healthy)` (`lease held / storage not_opened`
  when every component is running and shutdown has not begun, refusal
  otherwise);
- `shutdown` → the health receipt bytes and `stop()`;
- `activity.list` / `activity.detail` → `comgu_activity::handle` over the
  profile job store;
- every other method → strict refusal.

`serve_control_unix(listener)` runs `ControlHost::serve_unix` with that
dispatch on an already bound private socket.

## Bounded shutdown

`CoreRuntime::shutdown()` stops, in reverse order, the MCP listener, the
process manager, the job runtime and finally releases the profile lease. It
returns a `ShutdownReport` with the recorded `ShutdownStep` order and elapsed
time. Dropping the runtime without calling `shutdown` performs the same
sequence.

## Persistent state

All state stays under the approved profile directory: `v5-jobs.sqlite3`,
`control.token`, `mcp-routes.json` and `core.log`. No path, token or secret is
written to the log.

## Tests

Unix-only integration tests (`tests/loopback.rs`, `tests/shutdown.rs`) start
the runtime on a disposable private profile, call `tools/list`, `read` and
`exec_command` over the real MCP loopback, read `activity.list` /
`activity.detail` over the authenticated control socket, verify bounded
shutdown and lease release, and verify the recorded shutdown order. Unit tests
cover route-token parsing/creation, the bounded log, health and the control
wire frames on every platform.
