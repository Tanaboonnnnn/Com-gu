# ComGu v5 in-process Core runtime

`comgu-core-runtime` composes the reviewed native pieces into one running Core
for an already authorized, leased v5 profile. It adds no new third-party
dependencies beyond the workspace lockfile.

## Composition

`CoreRuntime::start(config, lease)` starts, in order:

1. the bounded v5 profile settings (`settings.json`; see Profile settings
   below) and the private `control.token` (existing or created while the lease
   is held);
2. the three independent MCP route tokens in `mcp-routes.json` (existing or
   created once, `0600` on Unix and a regular non-reparse file on Windows,
   never logged);
3. the durable job store and runtime (`v5-jobs.sqlite3`, `Mode::OpenExisting`
   with startup recovery when present, `Mode::CreateNew` otherwise) with the
   `exec_command` job handler registered;
4. the host-approved roots and `FileEngine` through `NativeCoreBackend`,
   including the canonical roots loaded from `settings.json`;
5. the terminal process manager (`ExecManager`) bound to the shared lease and
   the job recorder;
6. the loopback `McpServer` on `127.0.0.1:0` serving the Core surface and the
   Gemini combined surface (the Desktop surface keeps the default
   `TOOL_UNAVAILABLE` seam unless a desktop backend is supplied);
7. the connection layer (`ConnectionManager`): the Gemini OAuth gateway, the
   Tailscale LocalAPI observer, the zrok2 reserved-route adapter and the
   OpenAI tunnel-client supervisor, each only when configured or enabled by
   `settings.json`;
8. the bounded, secret-free `core.log` lifecycle log.

Any startup failure unwinds the already started pieces in reverse order and
releases the lease. A connection component that is unconfigured or refused
does not fail the Core: it reports `NotConfigured` or `Refused` with a fixed
reason and leaves nothing running.

`CoreRuntime::start_shared(config, lease: Arc<ProfileLease>)` is the same
composition for an owner entry that keeps a weak handle to the same lease for
its own actions (the Windows Core entry). The runtime holds the only strong
reference; the lease is released when the runtime shuts down.

## Profile settings

`<profile>/settings.json` is the v5-owned settings source. It is bounded to
`MAX_SETTINGS_BYTES` (256 KiB), parsed as strict JSON (duplicate keys and
trailing bytes are refused), and validated with `deny_unknown_fields`
semantics: any unknown, missing, mistyped or out-of-range field refuses
startup with `RuntimeError::Settings`. A missing file is an unconfigured
profile (no approved roots, no connections, read-write); a present file must
be a regular, non-symlink file owned by the effective user (Unix) or a
non-reparse regular file (Windows). v4 settings are never read or imported.

```json
{
  "version": 1,
  "approved_roots": [
    { "alias": "project", "path": "/home/user/project" }
  ],
  "connections": {
    "gemini_gateway": false,
    "tailscale": false,
    "zrok2": false,
    "openai_tunnel": false
  },
  "read_only": false
}
```

- `version` must be the integer `1`.
- `approved_roots` is bounded to `MAX_APPROVED_ROOTS` (32) entries. Each
  entry has a lowercase `alias` (validated by `comgu_files::valid_alias`) and
  an absolute, existing directory `path` (at most `MAX_ROOT_PATH_BYTES`,
  4096 bytes, no control characters). Relative paths, UNC/`//` paths,
  filesystem roots, missing paths, non-directories, duplicate aliases,
  duplicate paths and overlapping (parent/child) roots are refused. Paths are
  canonicalized before use and stored canonically in the settings summary.
- `connections` holds the four boolean enablement flags only. No credential,
  token, key, route or endpoint is stored in this file.
- `read_only: true` clears the mutating effective capabilities (`create`,
  `edit`, `move_file`, `delete_file`, `command`, `control`,
  `clipboard_write`) while keeping read, browse, search, metadata and screen
  observation; `apply_patch`, `exec_command` and `write_stdin` are reported
  disabled and refused.

`Settings::load(profile)` returns the validated settings; `CoreRuntime::start`
loads it automatically when `CoreRuntimeConfig::with_settings` was not used.
Settings roots are added to any programmatic `with_roots` entries, and
settings connection flags are merged under any explicit `with_connections`
configuration.

## Connection layer

`ConnectionConfig` selects any subset of the four components; every component
config is optional and the default is empty. `ConnectionConfig::from_settings`
maps the settings enablement flags: `gemini_gateway: true` restores the saved
Gemini route and pairing state from `<profile>/gemini/` without re-pairing
(`GeminiGatewayConfig::restore(0)`), while enabled `tailscale`, `zrok2` and
`openai_tunnel` components have no credentials or route configuration in this
slice and report `Refused` with fixed reasons (`tailscale route is not
configured`, `zrok credentials are not configured`, `openai tunnel credentials
are not configured`) instead of `NotConfigured`. Disabled components stay
`NotConfigured`.

- **Gemini gateway** (`GeminiGatewayConfig`): `start(route, port)` binds the
  OAuth 2.1 loopback listener for an explicit route (restoring pairing state
  bound to the same issuer and kind); `restore(port)` restores the saved route
  and pairing state from `gemini/` without re-pairing. Port `0` binds an
  ephemeral loopback port. The gateway persists only SHA-256 token digests and
  expiries in `gemini/pairing.json`, rotates tokens on every refresh, and
  records fixed rejection reasons in the bounded `gemini/handshake-status.ndjson`.
  Its `/mcp` endpoint forwards authenticated requests to the Core MCP server's
  Gemini combined surface over loopback HTTP (`CoreMcpProxy`), stripping the
  bearer, cookies and the public `Host` header.
- **Tailscale** (`TailscaleConfig`): read-only LocalAPI observation of
  `/localapi/v0/status` and `/serve-config` for one guided route, classified
  with the existing `comgu-tunnel` rules. The observer re-checks on its watch
  interval; an exact Serve mapping reports `Running`, conflicts, offline nodes,
  disabled Funnel and missing mappings report `Refused` with a fixed reason.
  It never edits Serve or Funnel.
- **zrok2** (`ZrokConfig`): loopback-only API lifecycle `reserve` → `share` →
  one-time route proof (`verify_zrok_proof_loopback`) → `Running`. A failed
  proof stops the share and releases the reservation before reporting
  `Refused`. Stop performs `DELETE /v2/share/<token>` and
  `DELETE /v2/reserve/<name>`.
- **OpenAI tunnel** (`OpenAiConfig`): builds the launch plan with a health URL
  file under the profile (`openai-tunnel-health.url`), spawns the
  `tunnel-client` child, waits boundedly for `/readyz`, then supervises the
  child: drains and classifies stdout/stderr lines, reads `/readyz`, `/metrics`
  and `/api/status`, and updates the state (`Running` only after a fresh
  control-plane poll; `Refused` on offline, auth failure, exit or a failed
  readiness check). Auth failure or a dead child stops the child; shutdown
  kills and reaps the child and removes the health URL file.

`ConnectionManager::shutdown()` stops the started components in reverse
startup order (OpenAI child, zrok2 share, Tailscale observer, gateway
listener) and returns the recorded `ShutdownStep`s. `CoreRuntime::shutdown`
runs that step first, then stops the MCP listener, the process manager, the
job runtime and finally releases the profile lease.

## Connection state accessor

`CoreRuntime::connections()` returns a `ConnectionsState` snapshot with one
`ConnectionStatus { state, reason }` per component (`tailscale`, `zrok`,
`openai`, `gateway`). `state` is `Running`, `Stopped`, `Refused` or
`NotConfigured`; `reason` is a fixed, secret-free label. `ConnectionsHandle`
is a cheap cloneable reader for the live state, and `RuntimeDispatch` holds
one and exposes `RuntimeDispatch::connections()`.

The `connections.state` local-control wire method reads this handle directly:
`gemini_gateway` maps `Running` to `listening`, `oai_tunnel`, `tailscale` and
`zrok2` map `Running` to `running`, and `Stopped`, `Refused` and
`NotConfigured` map to `stopped`, `refused` and `not_configured` with the
fixed reason as the bounded detail. The accessor covers the four components
this crate owns; the ChatGPT Core/Desktop and Dotmai channels remain outside
it.

## Entry points

`comgu-cli` `start --profile <path>` (Unix) and the Linux Core entry
`comgu5-core --profile <path>` (`comgu-linux-core-entry`) both acquire the
profile lease, start `CoreRuntime`, bind the private control socket and serve
through `serve_control_unix` until an authenticated `shutdown`, then call
`shutdown()` and release the lease.

The Windows Core entry (`comgu-windows-core-entry`, `comgu-v5-core.exe`)
starts `CoreRuntime::start_shared` inside the installed own-local activation
flow for the fixed `%LOCALAPPDATA%\ComGu5NativeState` profile and serves the
local-control named pipe with `RuntimeDispatch` on a background thread; see
its README.

## Control dispatch

`CoreRuntime::dispatch()` returns a `comgu_local_control::host::Dispatch` with
the bounded read-only wire methods:

- `status` → the additive versioned health receipt
  (`lease held / storage not_opened / version <SERVER_VERSION>`) when every
  component is running and shutdown has not begun, refusal otherwise. Existing
  exact-reply decoders keep working;
- `shutdown` → the exact health receipt bytes and `stop()`;
- `tools.state` → the real per-surface MCP exposure projection from the
  running listener's `SurfaceProjectionHandle` (Core, Desktop, Gemini
  `serverInfo.name`, exposed tool names, live/disabled state and the live
  capability grants); `state unavailable` when the MCP listener is not
  running;
- `connections.state` → per-channel state for `chatgpt_core`,
  `chatgpt_desktop`, `dotmai`, `gemini_gateway`, `oai_tunnel`, `tailscale` and
  `zrok2`: `listening`/`stopped` for the MCP surfaces from the listener
  health, `not_configured` for Dotmai, and the live `ConnectionsHandle`
  snapshot for the gateway and tunnel components (`listening` for a running
  gateway, `running`/`stopped`/`refused`/`not_configured` with the fixed
  reason as detail); state only, with no secrets, tokens or internal
  addresses;
- `settings.summary` → bounded read-only summary of the real loaded runtime
  settings: profile path, admission, lease, approved roots (alias and
  canonical path), desktop backend presence, job/exec/log limits, the
  `read_only` flag and the four connection enablement flags; no secrets;
- `activity.list` / `activity.detail` → `comgu_activity::handle` over the
  profile job store;
- every other method → strict refusal.

`serve_control_unix(listener)` runs `ControlHost::serve_unix` with that
dispatch on an already bound private socket.

## Bounded shutdown

`CoreRuntime::shutdown()` stops, in reverse order, the connection layer, the
MCP listener, the process manager, the job runtime and finally releases the
profile lease. It returns a `ShutdownReport` with the recorded `ShutdownStep`
order and elapsed time. Dropping the runtime without calling `shutdown`
performs the same sequence.

## Persistent state

All state stays under the approved profile directory: `settings.json`
(bounded v5 settings; no secrets), `v5-jobs.sqlite3`, `control.token`,
`mcp-routes.json`, `core.log`, `gemini/` (gateway pairing digests, expiries,
saved route/resume records and the bounded handshake log) and
`openai-tunnel-health.url` while the tunnel child runs. No path, token,
credential or route secret is written to `core.log`; connection log details
use only fixed state and reason labels.

## Tests

Cross-platform integration tests (`tests/connections.rs`,
`tests/gateway_flow.rs`, `tests/settings.rs`) start the loopback MCP server
and the `ConnectionManager` on a disposable private profile, drive the real
adapters against `comgu-provider-mocks` (loopback Tailscale LocalAPI, zrok2
API and OpenAI control mocks plus the `mock-tunnel-client` child) with dummy
credentials, and exercise the gateway OAuth flow through the `/mcp` proxy to
the Core MCP server: pairing, access expiry, refresh rotation, restart restore
without re-pairing, rejection reasons and secret-free logs. `tests/settings.rs`
covers valid, malformed, unknown-field, oversized and unsafe settings files,
root canonicalization/duplicate/overlap refusal, connection config mapping and
the refused state for enabled connections without credentials. Unix-only
integration tests (`tests/loopback.rs`, `tests/shutdown.rs`,
`tests/connections_runtime.rs`, `tests/settings_loopback.rs`) start the full
`CoreRuntime` on a leased profile, call `tools/list`, `read` and
`exec_command` over the real MCP loopback, read `activity.list` /
`activity.detail`, `status` (with the Core version), `tools.state`,
`connections.state` and `settings.summary` over the authenticated control
socket, verify malformed/oversized frame refusal and secret-free replies,
verify the connection layer and bounded shutdown order, and verify lease
release. `tests/settings_loopback.rs` loads a real `settings.json`, proves a
read on a configured root succeeds and reads outside it are refused, proves
`read_only` disables mutating tools, and proves invalid settings refuse
startup before creating state. Unit tests cover route-token parsing/creation,
the bounded log, health, the control wire frames, the proxy framing, settings
parsing/validation and the connection state labels on every platform.
