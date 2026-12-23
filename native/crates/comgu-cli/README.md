# Native CLI: version, status, start, stop

This is compiled from the main native workspace, not the developer diagnostics
fixture. Its private build target is `comgu-v5-cli-foundation`: it is not
installed as `comgu`, does not replace v4, and is not a release artifact. It
does not load Core, a desktop library or Node. `version` handles OS arguments
and stdout/stderr only; runtime commands require an explicit `--profile <path>`
and never discover, create or fall back to a default or legacy v4 location.

## Invocation contract

- `version`, `--version`, `-v`: writes only the package version and one LF to
  stdout (currently `5.0.0-dev.0`) and exits 0. Stderr is empty. `--json` and
  `--profile VALUE` are consumed anywhere in argv but do not change version.
- `status --profile <path> [--json]`: admits the explicit v5-only profile,
  reads the private `control.token`, connects to the running Core's local
  control endpoint (Unix domain socket `control.sock`; Windows named pipe
  `\\.\pipe\comgu5-<hash>`), sends the authenticated `status` frame and decodes
  the bounded reply. Plain output is three lines; `--json` prints
  `{"runtime":"running","lease":"held","storage":"not_opened"}`.
- `start --profile <path>`: the explicit ordinary-user owner start. It admits
  the profile, acquires the per-profile lease, requires the existing
  `native-state-v5` directory, ensures the private `control.token`, starts the
  status host and serves authenticated `status`/`shutdown` until `stop`. It is
  never started by install or Desktop launch. On Windows the path-based
  profile lease is unsupported and `start` fails closed (exit 78); the Windows
  Core entry remains the Home/Core activation flow.
- `stop --profile <path>`: sends the authenticated `shutdown` frame and prints
  `Stop requested.` after the Core accepts it.
- Like v4, the parser consumes `--json` and `--profile VALUE` anywhere in argv,
  ignores other arguments after the first positional command, and does not
  treat `--` as an end-of-options marker. Missing, empty, or `--`-prefixed
  profile values produce `Usage: --profile <path>` plus LF on stderr, exit 1,
  and no command output. Runtime commands without `--profile` fail the same
  way. Help, no-argument behavior and unknown commands are unavailable: a
  constant usage line on stderr, exit 2, and no argument echo.

## Exit codes

- `0`: success.
- `1`: malformed or missing profile option, refused profile/token, no owner,
  refused or failed control exchange.
- `2`: unavailable command (help, unknown, no command).
- `78`: owner start refused (location, lease, existing state, token, socket).

## Security posture

- Profile admission is the existing v5-only location admission on Unix
  (canonical absolute path containing a literal `comgu5` component, no legacy
  `comgu` component, owned by the effective user, mode 0700). On Windows the
  CLI admits only a canonical, non-reparse directory whose path contains a
  `comgu5` component and no legacy component; Windows ACL ownership proof for
  this path-based entry is NOT_RUN (the installed Windows profile uses the
  fixed-folder owner-fs admission).
- The token file must be a private regular file owned by the effective user
  with mode 0600 (Unix) or a regular non-reparse file (Windows) containing
  exactly 64 ASCII hex characters plus an optional LF. Reading never follows a
  symlink. `start` creates a missing token only after acquiring the profile
  lease; an existing invalid token is refused, never overwritten.
- The owner binds `control.sock` at mode 0600 in the 0700 profile directory,
  verifies socket type, owner, mode and link count, and replaces only an
  identical stale socket after acquiring the lease. On Linux each accepted
  peer is checked with `SO_PEERCRED` against the effective user; other Unix
  targets rely on the private directory/socket modes and the token.
- Every request is one bounded newline-delimited frame authenticated with the
  exact 64-hex token; every reply is bounded and decoded exactly. Unknown
  methods, wrong tokens, malformed replies, timeouts and missing owners fail
  closed. The CLI never retries a request whose outcome is unknown.

## Verification

Local Windows x64 (Rust 1.97.1 `x86_64-pc-windows-gnu`, mingw64 gcc on PATH,
`CARGO_TARGET_DIR` and `TMP`/`TEMP` on `D:`, every cargo command wrapped with
`node D:/comgu_v5/.capy-build/build-slot.mjs --`):

```sh
cargo +1.97.1-x86_64-pc-windows-gnu fmt --manifest-path native/Cargo.toml --all -- --check
cargo +1.97.1-x86_64-pc-windows-gnu test --manifest-path native/Cargo.toml --locked --workspace
cargo +1.97.1-x86_64-pc-windows-gnu clippy --manifest-path native/Cargo.toml --locked --workspace --all-targets -- -D warnings
```

Hosted `v5_native_probe` runs the same format, locked workspace tests and
Clippy on Linux x64, Windows x64 and macOS arm64. The Unix integration tests
spawn the real CLI binary as the owner, poll authenticated `status`, exercise
wrong tokens and permission refusals, `stop`, lease release and stale-socket
recovery. The Windows integration test serves the authenticated protocol over
a real named pipe and exercises `status`, `stop`, wrong-token refusal and the
fail-closed `start`.

## NOT_RUN

- Windows path-based owner `start` (unsupported by design; the Windows Core
  entry is the Home/Core activation flow) and Windows ACL ownership proof for
  the CLI profile admission.
- Non-Linux Unix peer credential verification (`SO_PEERCRED` is Linux-only in
  the workspace's safe API).
- Installed CLI, packaging, release, v4 profile import and any live provider
  or connector.
