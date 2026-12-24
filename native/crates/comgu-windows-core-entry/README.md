# Windows Core entry (`comgu-v5-core`)

`comgu-windows-core-entry` builds the packaged Windows x64 Core executable
`comgu-v5-core.exe` (MSVC only, feature `internal-core-entry`, Windows GUI
subsystem). It is the installed owner entry that runs the own-local Core
activation flow and the in-process Core runtime (`comgu-core-runtime`) for the
fixed v5 profile, and serves the authenticated local-control named pipe that
the Windows desktop shell and CLI connect to.

## Invocation

`ComGu5Core.exe` takes no arguments. It is opened by the same ordinary
Windows user from `%LOCALAPPDATA%\ComGu5NativeProgram` (see
`native/packaging/windows-v5/README.md`); the installer does not start it.

- The entry runs `comgu_windows_owner_fs::run_own_local_core_with_preview`:
  the fixed own-v5 profile `%LOCALAPPDATA%\ComGu5NativeState` is qualified
  under the current account and console, an existing verified v5 setup is
  reopened or a genuinely absent first root offers the explicit native Setup
  prompt, and the single-instance `ProfileLease` is acquired from those
  defaults (`from_windows_existing_local_defaults` /
  `from_windows_committed_fresh`).
- The fixed profile path is observed with
  `comgu_windows_owner_fs::installed_profile_path()` (the same known-folder
  observation the lease uses); it grants no access or authority by itself.
- The lease is shared with `CoreRuntime::start_shared`: the runtime holds the
  only strong `Arc<ProfileLease>` and the Home actions hold a `Weak` handle,
  so the lease is released exactly when the runtime shuts down and every Home
  action fails closed afterwards.

## Runtime composition

`CoreRuntime::start_shared(CoreRuntimeConfig::new(profile), lease)` starts,
in order:

1. the bounded v5 `<profile>/settings.json` (missing = unconfigured profile:
   no approved roots, no connections, read-write; an invalid file refuses
   startup);
2. the private `control.token` (existing, or created while the lease is held);
3. the three MCP route tokens in `mcp-routes.json` (existing, or created once);
4. the durable job store `v5-jobs.sqlite3` (existing store recovered on
   startup, created otherwise);
5. the approved-root File engine with the canonical roots from `settings.json`
   (empty for an unconfigured profile);
6. the terminal process manager (`ExecManager`) bound to the shared lease;
7. the loopback MCP listener on `127.0.0.1:0` (Core and Gemini combined
   surfaces);
8. the connection layer from `settings.json` (disabled by default; enabled
   components without credentials report `refused`);
9. the bounded, secret-free `core.log`.

A startup failure unwinds the already started pieces in reverse order and
releases the lease; the entry exits `1`.

## Local-control pipe

A background thread (`comgu-local-control`) reads the profile's
`control.token`, builds the `Challenge` and serves
`ControlHost::serve_windows` with `CoreRuntime::dispatch()` (`RuntimeDispatch`)
over the deterministic local named pipe `\\.\pipe\comgu5-<24 hex>` derived
from the canonical profile path (`first_pipe_instance`, remote clients
rejected, bounded I/O deadlines). The served methods are `status` (additive
versioned health receipt), `shutdown`, `activity.list`, `activity.detail`,
`tools.state`, `connections.state` and `settings.summary`; every other method
is refused. The pipe name is not a credential; the 64-hex token authenticates
every frame.

## Home actions

While the Core window is open, the Home actions use the shared lease and fail
closed when the runtime has shut down:

- **Open Home** observes `HomeCoreObservation::LeaseHeldStorageNotOpened` only
  while the runtime still holds the lease.
- **Save disabled connection settings** calls
  `ProfileLease::save_disabled_connector_defaults` and retains the verified
  record for the lifetime of the Home loop.
- **Prepare / Verify local Core MCP** call
  `ProfileLease::prepare_local_core_mcp` (once per owner) and
  `ProfileLease::verify_local_core_mcp` followed by its completion check.
- **Workspace preview** calls `ProfileLease::inspect_local_workspace` and
  parks the returned qualification (refusing a second inspect while one is
  parked and expiring it at its absolute deadline), then
  `ProfileLease::preview_local_workspace` for the matching read permit and
  `matches_offer` for the discard.

## Shutdown and exit codes

- An authenticated `shutdown` request stops the pipe loop and performs
  `CoreRuntime::shutdown()`: the connection layer, the MCP listener, the
  process manager, the job runtime and finally the profile lease, in bounded
  reverse order. The Core window stays open until the user closes it; the
  Home actions then fail closed because the lease is gone.
- Closing the Core window shuts down the runtime if it is still running,
  finishes the Home attempt (`finish_after_close`) and exits.
- The process exits `0` only when the runtime shutdown completed in order,
  the Home attempt finished and the control pipe did not fail; otherwise it
  exits `1`.

| Code | Meaning |
|---|---|
| `0` | Runtime shutdown completed in order, the Home attempt finished and the control pipe did not fail. |
| `1` | Owner activation refused, profile path unavailable, runtime start failed, control pipe failed, shutdown did not complete in order, or Home cleanup was unconfirmed. |

## Behavior changes from the status-only entry

The previous entry ran `StatusHost` over the lease and served only the
pre-WebView status pipe; it did not run the in-process runtime or serve the
local-control pipe. It now:

- starts `CoreRuntime` inside the same owner-start flow (control token, route
  tokens, job store recovery, approved roots from settings, `ExecManager`,
  loopback MCP listener, connection layer, `core.log`);
- serves the local-control named pipe with `RuntimeDispatch`, so the Windows
  desktop shell's Status, Stop, Activity, Tools, Connections and Profile
  pages and the CLI can reach the Core;
- creates a missing `control.token` and `mcp-routes.json` privately while the
  lease is held instead of refusing startup; an existing unsafe token or route
  file still refuses startup;
- performs the runtime's bounded reverse-order shutdown on `shutdown` or
  window close instead of only releasing the status host;
- keeps the existing owner-start flow, Home observations/notices, workspace
  preview and exit codes (`0`/`1`).

## Verification

- `cargo check --locked --target x86_64-pc-windows-msvc -p
  comgu-windows-core-entry --features internal-core-entry --all-targets`
  type-checks the MSVC-only entry and its tests. A real MSVC link, build or
  run is NOT_RUN on this device (no MSVC `link.exe`); the hosted Windows
  probe and the product link-only/MSI jobs own the linked binary.
- Host-compiled tests (`cargo test -p comgu-windows-core-entry --features
  internal-core-entry` on Windows gnu) run the exit-code decision test; the
  MSVC-only `shutdown_runtime` test is type-checked by the MSVC check.
- The Windows token creation, route-token creation and fixed profile path are
  covered by host tests in `comgu-local-control`, `comgu-core-runtime` and
  `comgu-windows-owner-fs`.
- The entry is not built or run on non-MSVC targets; `main` returns exit `1`
  there.
