# Linux Core entry (`comgu5-core`)

`comgu-linux-core-entry` builds the packaged Linux x86_64 Core executable
`comgu5-core`. It is the explicit ordinary-user entry point that admits one
v5-only profile, acquires the single-instance profile lease and runs the
in-process Core runtime (`comgu-core-runtime`) for that profile.

## Invocation

`comgu5-core --profile <path>`

- Exactly one `--profile <path>` argument is accepted; any other argument
  shape exits `2` without touching the filesystem.
- The profile is admitted with
  `comgu-linux-location::admit_profile_or_create`: an explicit, absolute,
  canonical, effective-user-owned mode-0700 directory with a literal `comgu5`
  component and no legacy `comgu` component. A missing profile directory is
  created privately (0700) for a valid v5-only path; an existing directory
  must pass the same strict admission. There is no default, XDG or legacy
  fallback.
- The entry acquires the per-profile `ProfileLease` (single instance; a busy
  or unsafe profile exits `78`). When `native-state-v5` is absent under that
  lease, it bootstraps fresh v5 state for a new user: the `native-state-v5`
  directory (0700) and, when absent, the default `settings.json` (0600:
  version 1, no approved roots, all connections disabled, read-write). An
  existing `native-state-v5` directory is admitted as before; unsafe or
  malformed state (symlink, non-directory, wrong owner or wrong mode) exits
  `78` without creating or replacing anything.
- The entry loads and validates the bounded v5 `<profile>/settings.json`
  (approved roots, connection enablement flags and the read-only switch; a
  missing file is an unconfigured profile, an invalid file exits `78` before
  creating any state) and passes it to `CoreRuntime::start` through
  `CoreRuntimeConfig::with_settings`.
- `CoreRuntime::start` then composes the real runtime: the private
  `control.token` (existing, or created `0600` while the lease is held), the
  three MCP route tokens in `mcp-routes.json` (`0600`), the durable job store
  `v5-jobs.sqlite3` (existing store recovered on startup, created otherwise),
  the approved-root File engine with the canonical roots from `settings.json`,
  the terminal process manager, the loopback MCP listener on
  `127.0.0.1:0` (Core and Gemini combined surfaces), the connection layer
  (Gemini gateway restore when enabled; other enabled connections report
  `refused` until credentials are configured) and the bounded, secret-free
  `core.log`.
- The entry binds `<profile>/control.sock` at mode `0600` (refusing any
  existing path and verifying socket type, effective-user ownership, mode and
  single link), announces
  `COMGU5_CORE_READY profile=admitted state=existing lease=held` (or
  `state=fresh` after a fresh bootstrap) and serves
  authenticated local control through `CoreRuntime::serve_control_unix`
  (`RuntimeDispatch`: `status`, `shutdown`, `activity.list`,
  `activity.detail`, and any later runtime methods; every other method is
  refused).
- On an authenticated `shutdown` the control loop stops, the socket is
  removed only if it still has the entry's own identity, and
  `CoreRuntime::shutdown` stops the MCP listener, the process manager, the job
  runtime and finally releases the profile lease in bounded reverse order.
  The entry announces `COMGU5_CORE_STOPPED lease=released` and exits `0` only
  when the loop was stopped by `shutdown` and the shutdown report is complete;
  otherwise it exits `1`.

## Exit codes

| Code | Meaning |
|---|---|
| `0` | Authenticated shutdown stopped the control loop and the runtime shut down in order, releasing the lease. |
| `1` | The control loop failed or shutdown did not complete in order. |
| `2` | Invalid arguments. |
| `78` | Refused: profile admission, lease, state bootstrap, settings validation, runtime start or private socket binding failed. |

## Behavior changes from the status-only entry

The previous entry served only `status`, `shutdown` and `activity.*` over a
status-only host and did not open the job store, MCP listener or runtime log.
It now runs the real in-process runtime:

- `status` reports the runtime's health (lease held, jobs open, exec ready,
  MCP running, shutdown not begun) with the same wire frames
  (`lease held / storage not_opened` or refusal).
- A missing `control.token` is created privately while the lease is held
  instead of refusing startup; an existing unsafe token still refuses with
  exit `78`.
- The entry creates and recovers `v5-jobs.sqlite3`, `mcp-routes.json` and
  `core.log` under the admitted profile, and starts the loopback MCP listener.
- `shutdown` performs the runtime's bounded reverse-order shutdown instead of
  only releasing the status host.
- The `native-state-v5` requirement now bootstraps fresh state for a new user
  (creating the profile directory when missing, the `native-state-v5`
  directory and the default `settings.json`) instead of refusing with exit
  `78`; unsafe or malformed existing state still refuses. Profile admission,
  socket identity checks, announcements and exit codes are unchanged apart
  from the `state=fresh` announcement on a fresh bootstrap.

## Verification

- Hosted `v5_native_probe` runs `cargo test --workspace` on Linux x64, which
  executes the Linux-only entry tests in `src/main.rs` (argument parsing,
  admission refusals, fresh-state bootstrap and missing-profile creation,
  unsafe-state refusal, socket identity, token creation/refusal,
  invalid-settings refusal, settings-root reporting, and an end-to-end
  `run_profile` status/activity/shutdown round trip).
- Cross-target `cargo check --locked --target x86_64-unknown-linux-gnu -p
  comgu-linux-core-entry --all-targets` and `cargo clippy --locked --target
  x86_64-unknown-linux-gnu -p comgu-linux-core-entry --all-targets -- -D
  warnings` compile the Linux-only code on a non-Linux host.
- The entry is not built or run on Windows or non-x86_64 Linux; those targets
  return exit `1` from `main`.
