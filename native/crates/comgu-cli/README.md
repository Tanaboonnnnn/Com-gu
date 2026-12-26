# Native CLI: full-app commands and interactive dashboard

This is compiled from the main native workspace, not the developer diagnostics
fixture. Its build target is `comgu-v5-cli-foundation`; the native release
candidate packages it separately as `comgu`/`comgu.exe` in the platform CLI
archive. It does not replace v4 or require Node. `version` and `help` handle OS
arguments and stdout/stderr only; runtime commands require an explicit
`--profile <path>`, except the dashboard's profile selector. They never fall
back to a default or legacy v4 location. Only the explicit owner start admits
or creates a new v5 profile.

The plain commands cover the full app surface reachable through the
authenticated local-control wire: Core lifecycle (`start`, `stop`, `status`),
channel state (`channels`), tools (`tools`), activity
(`activity [list|show <id>]`) and profile/settings (`profile`, `settings`),
read-only diagnostics (`doctor`, `roots [list]`), and the interactive dashboard
(`tui` / `dashboard`). Inspection commands provide plain and `--json`
machine-readable output. v5 channels are
configured in `<profile>/settings.json` and started by Core at startup, exactly
as in the full desktop app; the Core dispatch refuses the legacy runtime
`connect`/`disconnect` wire methods, so the CLI and dashboard do not expose
commands that could only ever fail.

## Invocation contract

- `help`, `--help`, `-h`: successful plain stdout with exit 0, as in v4,
  including when `--json` is passed. Help lists native commands and
  limitations, requires no profile, and never creates or starts a Core.
  A help flag beside another command (for example `start --help`) requests
  help rather than dispatching the command. A malformed `--profile` option
  remains a usage error.
- `version`, `--version`, `-v`: off a terminal stdout is only the package
  version and one LF (currently `5.0.3`); on a terminal it is the short
  ComGu-CLI banner `ComGu-CLI 5.0.3`. Exits 0 and stderr is empty.
  `--json`, `--no-color` and `--profile VALUE` are consumed anywhere in argv
  but do not change version.
- `status --profile <path> [--json] [--no-color]`: admits the explicit
  v5-only profile, reads the private `control.token`, connects to the running
  Core's local control endpoint (Unix domain socket `control.sock`; Windows
  named pipe `\\.\pipe\comgu5-<hash>`), sends the authenticated `status` frame
  and decodes the bounded reply (including the additive Core version when the
  Core reports it). Plain (non-TTY) output is three lines:
  `ComGu Core: running`, `Lease: held`, `Storage: not_opened`. On a terminal it
  is the ComGu-CLI status card shown under Presentation. `--json` always
  prints `{"runtime":"running","lease":"held","storage":"not_opened"}` plus LF
  with no styling; the plain and `--json` bytes are unchanged by the additive
  version field.
- `start --profile <path> [--no-color]`: the explicit ordinary-user owner
  start. It admits the profile through `comgu-linux-location`'s shared
  `admit_profile_or_create` (a missing v5-only profile directory is created
  privately with mode 0700), acquires the per-profile lease, loads and
  validates the bounded v5 `<profile>/settings.json` before any state is
  created (approved roots, connection enablement flags and the read-only
  switch; a missing file is an unconfigured profile, an invalid file refuses
  with `ComGu settings refused.` and exit 78 without creating anything), then
  ensures the fresh profile state through `create_fresh_profile_state`: the
  private `native-state-v5` directory (0700) and, when absent, the default
  `settings.json` (0600). An existing `native-state-v5` directory is verified
  strictly and never repaired or replaced, refusing with `ComGu existing
  native state refused.` and exit 78 when invalid. It then ensures the private
  `control.token`, composes and runs the in-process Core
  (`comgu-core-runtime`: durable jobs, approved-root files, terminal process
  manager, loopback MCP listener and authenticated local control) and serves
  `status`/`shutdown`/`activity.*`/`tools.state`/`connections.state`/
  `settings.summary` until `stop`, then shuts down in reverse order and
  releases the lease. When the sibling `comgu-cua-driver` binary exists next
  to the CLI executable, `start` wires the CUA desktop backend
  (`desktop_capabilities()` + `cua_desktop_backend()`) so the Desktop surface
  tools are live; without the driver the Desktop surface stays unavailable
  (fail-closed). It is never started by install or Desktop launch. On Windows
  the path-based profile lease is unsupported and `start` fails closed
  (exit 78); the Windows Core entry remains the Home/Core activation flow.
- `stop --profile <path> [--no-color]`: sends the authenticated `shutdown`
  frame and prints `Stop requested.` (on a terminal `✓ Stop requested.`) after
  the Core accepts it.
- `channels --profile <path> [--json] [--no-color]`: reads the bounded
  `connections.state` reply. Plain output is one line per channel,
  `channel: state - detail` (or `channel: state` when detail is empty), in the
  wire order `chatgpt_core`, `chatgpt_desktop`, `dotmai`, `gemini_gateway`,
  `oai_tunnel`, `tailscale`, `zrok2`. `--json` prints the `ConnectionsStateData`
  JSON plus LF. Channel state is read-only here: connections are enabled in
  `<profile>/settings.json` and started by Core at startup, as in the full
  desktop app; the Core dispatch refuses the legacy runtime
  `connect`/`disconnect` wire methods; the Linux offline commands below
  save enablement only, not a live connection.
- `tools --profile <path> [--json] [--no-color]`: reads the bounded
  `tools.state` reply. Plain output lists each surface as
  `Surface: <surface> (<server_name>)`, each tool as `  <name>: live|disabled`
  (or `  no tools exposed yet`), and `  grants: ...` / `  not granted: ...`.
  `--json` prints the `ToolsStateData` JSON plus LF.
- `activity [list|show <id>] --profile <path> [--json] [--no-color]`: `list`
  (the default) reads `activity.list`; plain output is `Running:` / `History:`
  sections with `  <id>: <state> - <preview>` rows, `No jobs.` when empty and
  `... more jobs not shown` when truncated. `show <id>` (alias `detail <id>`)
  reads `activity.detail`; plain output is `Job:`, `Kind:`, `State:`,
  `Outcome:` (when present), `Command:` (with ` (truncated)` when truncated)
  and `Output:` followed by the job output. `--json` prints the
  `ActivityListData` / `ActivityJobDetail` JSON plus LF. Any other activity
  argument prints `Usage: comgu activity [list|show <id>] [--profile <path>]
  [--json]` on stderr and exits 2.
- `profile --profile <path> [--json] [--no-color]` / `settings --profile
  <path> [--json] [--no-color]`: read the bounded `settings.summary` reply
  (both commands print the same summary). Plain output is `Profile:`,
  `Admission:`, `Lease:`, `Read-only:`, `Desktop backend:`, `Max concurrent
  jobs:`, `Exec max sessions:`, `Exec output limit:`, `Log limit bytes:`,
  `Approved roots:` (or `Approved roots: none`) with `  <alias>: <path>` rows,
  and `Connections:` with `  <flag>: on|off` rows for `gemini_gateway`,
  `tailscale`, `zrok2` and `openai_tunnel`. `--json` prints the
  `SettingsSummaryData` JSON plus LF.
- `doctor --profile <path> [--json]`: reads one bounded authenticated
  `settings.summary` reply and requires a held lease. Reports the root count
  in the Core summary, the read-only switch and whether a desktop backend is
  configured. Machine identity, secure credential-store health and live
  desktop capability tests are `NOT_RUN`, not inferred healthy. The command
  does not report paths or secrets, start a Core or repair ownership.
- `roots [list] --profile <path> [--json]`: reads the same authenticated Core
  summary. Plain output lists the Core-approved aliases and paths separated by
  a tab, or `No approved roots.`; JSON uses v4's array of `{name,path}`
  objects. This is the live Core summary (not necessarily Gemini-only
  folders). Listing performs no direct settings-file access or mutation.
  Explicit Linux offline `add`/`remove` commands are documented below.
- `--no-color` is a global flag consumed anywhere in argv like `--json`. It
  forces the byte-stable plain output even on a terminal and does not change
  the command, exit code or `--json` bytes.
- `tui [--profile <path>] [--no-color]` (alias `dashboard`): the explicit interactive terminal
  dashboard (see Interactive dashboard below). It requires stdin and stdout to
  be terminals (otherwise a plain `comgu tui requires an interactive terminal.`
  error on stderr, exit 2) and refuses `--json` and `--no-tui` with the usage
  screen, exit 2. `--no-color`, `NO_COLOR` or `TERM=dumb` keep the dashboard
  interactive but render it with attributes and symbols only.
- Bare `comgu` with no arguments opens the same dashboard when stdin and stdout
  are terminals and neither `--no-color`, `NO_COLOR` nor `TERM=dumb` is in
  effect; otherwise it prints the usage screen and exits 2, exactly as before.
  Any other flag-only form (`--no-tui`, `--no-color`, `--json`, `--profile
  <path>` without a subcommand) keeps the unavailable/usage behavior.
- Like v4, the parser consumes `--json`, `--no-color`, `--no-tui` and
  `--profile VALUE` anywhere in argv, ignores other arguments after the first
  positional command for legacy no-operand commands. The native
  diagnostics and offline admin commands validate command operands. Explicit
  help flags are handled before dispatch; `--` is not an end-of-options marker.
  Missing, empty, or `--`-prefixed profile values produce `Usage: --profile
  <path>` (prefixed with a red `✗` on a terminal) plus LF on stderr, exit 1,
  and no command output. Runtime commands without `--profile` fail the same
  way. Unknown commands and the remaining no-command forms print the plain
  usage line on stderr off a terminal, the styled ComGu-CLI usage on a
  terminal, exit 2, and no argument echo.

### Remaining v4 administrative contracts

Native machine identity (including rename/prepare-clone) needs an authenticated identity
contract and, for mutations, explicit authorization and credential handling;
none is supplied by the current local-control methods. Native `logs` does
not export the runtime log file. The v4 logs command was an informational
notice, intentionally not an IPC log/data export; v5's bounded lifecycle
log does not make a direct filesystem reader authorized. `activity` is
bounded job history, not an operational log export.

Native OS service management and `doctor --repair-ownership` are not
shipped as CLI mutations. Linux offline administrative commands are described
below; Windows configuration still requires the installed Desktop owner.

## Presentation (ComGu-CLI)

Human-facing output on a TTY is coloured, textual and compact; script and
model output stays byte-stable. Styling is used only when all of these hold:

- the output stream (stdout for results, stderr for errors and usage) is a
  terminal (`std::io::IsTerminal`);
- `--no-color` is not passed;
- `NO_COLOR` is absent (any value, including empty, disables colour, matching
  the existing TypeScript CLI);
- `TERM` is not `dumb` (case-insensitive).

When styling is active the colour depth follows the environment:
`COLORTERM=truecolor` or `24bit` selects 24-bit SGR; otherwise a `TERM`
containing `256color` selects 256-colour SGR; otherwise 16-colour SGR
(`cyan`/`green`). Only hand-written SGR sequences are emitted, with no
background fills and no new dependencies.

Theme (dark terminals, foreground-first): accent teal `#1FC8A9`, near-white
text `#F4F5F5`, dim grey `#8B949E`, error red `#F2555A`; glyphs are limited to
`●`, `✓`, `✗`, `│` and `·`.

Rendered text on a TTY (ANSI colour omitted here; the real output paints the
wordmark teal, healthy states teal/green, secondary text dim and errors red):

```text
$ comgu version
ComGu-CLI 5.0.3

$ comgu status --profile <path>
ComGu-CLI · Core status
  ● Core    running
  ● Lease   held
  ● Storage not_opened (not opened yet)
  │ --json for scripts

$ comgu --no-tui
ComGu-CLI · Usage
  comgu <command> [--profile <path>] [--json] [--no-color]

Commands
  version     Print the CLI version
  status      Show Core status for a profile
  start       Start Core for a profile
  stop        Ask Core to stop
  channels    Show channel connection state
  tools       Show the MCP tool surface
  activity    List jobs or show one job (show <id>)
  profile     Show profile and settings summary
  settings    Show profile and settings summary
  tui         Open the interactive dashboard

Flags
  --profile <path>  Explicit v5 profile path (required for runtime commands)
  --json            Machine-readable output
  --no-color        Disable colour and symbols

$ comgu stop --profile <path>
✓ Stop requested.

$ comgu status --profile <path>
✗ No ComGu Core owns this profile.
```

Plain (non-TTY) output for the full-app commands is byte-stable and ASCII:

```text
$ comgu tools --profile <path>
Surface: core (chat-on-steroids-core)
  read: live
  grants: browse, search, read, metadata, create, edit, move_file, delete_file, command
  not granted: screen, control, clipboard_read, clipboard_write
Surface: desktop (chat-on-steroids-desktop)
  no tools exposed yet
  grants: browse, search, read, metadata, create, edit, move_file, delete_file, command
  not granted: screen, control, clipboard_read, clipboard_write
Surface: gemini (chat-on-steroids-gemini)
  read: live
  ...

$ comgu channels --profile <path>
chatgpt_core: listening - Loopback MCP listener is serving this surface.
chatgpt_desktop: listening - Loopback MCP listener is serving this surface.
dotmai: not_configured - No distinct Dotmai transport is shipped in v5.
gemini_gateway: stopped - ...
oai_tunnel: stopped - ...
tailscale: stopped - ...
zrok2: stopped - ...

$ comgu activity --profile <path>
Running:
  job-2: running - sleep 1
History:
  job-1: succeeded - echo hello

$ comgu activity show job-1 --profile <path>
Job: job-1
Kind: exec
State: succeeded
Outcome: succeeded
Command: echo hello
Output:
hello

$ comgu profile --profile <path>
Profile: /path/to/comgu5
Admission: admitted
Lease: held
Read-only: off
Desktop backend: off
Max concurrent jobs: 2
Exec max sessions: 64
Exec output limit: 1048576
Log limit bytes: 65536
Approved roots:
  project: /path/to/project
Connections:
  gemini_gateway: off
  tailscale: off
  zrok2: off
  openai_tunnel: off
```

`--json` prints the decoded reply data as one JSON line plus LF for `tools`,
`channels`, `activity [list|show <id>]`, `profile` and `settings`. The
original plain contract is unchanged: `5.0.3\n`, the three
status lines, the exact status `--json` line, `Stop requested.\n`, plain error
sentences on stderr and the single-line plain usage. Pure render functions in
`src/style.rs` take the colour depth explicitly so unit tests cover plain,
16-colour, 256-colour and 24-bit paths without a real terminal; integration
tests assert piped stdout/stderr bytes and `--no-color` parsing.

## Interactive dashboard (`comgu` / `comgu tui`)

The dashboard is the terminal front end of the same CLI: it adds no feature
that is unreachable from the plain commands. It reads the bounded read-only
local-control methods `status`, `activity.list`, `activity.detail`,
`tools.state`, `connections.state` and `settings.summary` (plus `shutdown` for
Stop Core) and never invents Core, connection or provider state. It is built
on `crossterm` (raw
mode, alternate screen, mouse capture, bracketed paste, cursor hiding) and
uses the same palette and colour depth decision as Presentation above.

Screens, all reachable from the main menu (keyboard or mouse):

- **Core / Status**: live Core reading from `status` (auto-refreshed every
  second), including the Core version when the Core reports it (otherwise
  "not reported by Core yet"), with Start Core and Stop Core actions. Start
  Core re-executes this same binary as `comgu start --profile <path>` (the
  ordinary owner start path, fail-closed exit 78 on Windows, whose stderr is
  shown in the message row); Stop Core sends the same `shutdown` request as
  `comgu stop`. Quitting or changing profile stops only the Core child started
  by this dashboard.
- **Jobs**: running and history lists from `activity.list`, a detail pane fed
  by `activity.detail` for the selected job (list auto-refreshed every 2.5
  seconds; detail loaded on selection). Two-column layout on wide terminals,
  stacked list-over-detail otherwise.
- **Tools**: the live per-surface tool state reported by Core through
  `tools.state` — Core, Desktop and Gemini combined `serverInfo.name`, exposed
  tool names with live/disabled state, and capability grants — refreshed while
  open. The documented surface stays as a static reference without hardcoded
  counts. Only when the wire has not reported tool state yet does the live
  section say "not reported by Core yet".
- **Channels**: ChatGPT (Core and Desktop), Dotmai, Gemini combined gateway,
  OpenAI tunnel (OAI), Tailscale and zrok2, reported by Core through
  `connections.state` (state only, no secrets or addresses), plus the live
  Core reading. The screen is read-only: v5 channels are configured in
  `<profile>/settings.json` and started with Core, as in the full desktop app,
  and the Core dispatch refuses the legacy runtime `connect`/`disconnect`
  methods. Only when the wire has not reported channel state yet does each row
  say "not reported by Core yet".
- **Profile**: current profile path, plain command equivalents (`version`,
  `status --profile <path>`, `start --profile <path>`, `stop --profile <path>`,
  `channels --profile <path>`, `tools --profile <path>`,
  `activity [list|show <id>] --profile <path>`, `profile --profile <path>`,
  `settings --profile <path>`, `tui --profile <path>`) and flags, admission
  from the last status reading, the bounded read-only `settings.summary` from
  Core (profile path, admission, lease, approved roots, desktop backend and
  runtime limits), and the wire methods the CLI uses today (`status`,
  `shutdown`, `activity.list`, `activity.detail`, `tools.state`,
  `connections.state`, `settings.summary`). `p` opens an editor
  to set, change or clear the profile path (Enter saves, Esc cancels, Ctrl+U
  clears, paste supported); it is passed verbatim to the existing profile
  admission, never resolved or invented by the dashboard.
- **Version**: the plain version line.
- **Help**: the same usage/help content as the plain CLI plus dashboard keys.
- **Quit**: exit the dashboard (terminal restored first).

Keys: `q` quits (outside the editor); `Esc` goes back, `Ctrl+C` quits from
anywhere; `p` edits the profile; `?` toggles Help; on the menu Up/Down or
`j`/`k` move (wrapping, Home/End) and Enter/Space activate; on Status `r`
refreshes; on Jobs `r` refreshes, Tab/BackTab switch list/detail focus,
arrows/`j`/`k`/PgUp/PgDn/Home/End move or scroll, Enter/Space/Right/`l` focus
detail and Left/`h`/Tab return; on Channels `r` refreshes; on
Tools/Channels/Profile/Help Up/Down or `j`/`k` scroll, PgUp/PgDn page, Home/End
jump. Mouse: left-click a menu item,
the Back link, the profile field or a job row; right-click returns to the
menu (cancels the editor); the wheel scrolls the info panels, the job list or
the job detail under the pointer.

Safety and terminal handling:

- Every Core-reported string is sanitized before rendering (control characters
  stripped, width-aware truncation and wrapping), so wire data cannot inject
  terminal escapes or break the layout; no Core or connection state is
  invented — capabilities the wire still lacks read "not reported by Core
  yet".
- Raw mode, alternate screen, mouse capture, bracketed paste and cursor state
  are owned by an RAII guard that restores them on return and on drop; a panic
  hook also restores the terminal before forwarding to the previous hook.
- Terminal events run on a 200 ms poll tick; state changes are pure and
  unit-tested, input/effects live separately from rendering.

`src/tui/model.rs`, `app.rs`, `layout.rs`, `render.rs` and `text.rs` hold the
pure state machine, geometry/hit-testing, buffer renderer and text utilities;
`tui/live.rs` is the only module that touches the terminal, clock, sockets or
child process. Verification: unit tests cover navigation, editor, mouse hit
targets, scrolling, refresh scheduling, sanitization, layout and rendering at
sizes from the 40×15 minimum upwards, and `tests/tui_cli.rs` asserts the
non-TTY entry/flag contracts (dashboard refusal off a terminal, `--json` and
`--no-tui` refusal, unchanged plain commands).

## Exit codes

- `0`: success.
- `1`: malformed or missing profile option, refused profile/token, no owner,
  or a refused or failed control exchange.
- `2`: unavailable command (help, unknown, no command), `comgu tui` off a
  terminal, `comgu tui` with `--json`/`--no-tui`, or malformed `comgu activity`
  arguments.
- `78`: owner start refused (location, lease, existing state, settings,
  token, socket).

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
- `start` loads `<profile>/settings.json` through `comgu-core-runtime`'s
  bounded strict settings loader before creating any state: regular
  non-symlink file owned by the effective user, at most 256 KiB, strict JSON
  with no unknown or duplicate fields, canonical absolute non-overlapping
  approved roots (at most 32) and boolean-only connection enablement flags.
  The file never carries secrets and v4 settings are never imported. A missing
  file means an unconfigured profile; any invalid file refuses startup before
  creating state, tokens, routes, jobs or logs.
- `start` creates a missing `native-state-v5` directory only after acquiring
  the profile lease and only inside the admitted 0700 profile, through
  `comgu-linux-location`'s shared `create_fresh_profile_state` (mode 0700,
  plus the default `settings.json` at mode 0600 when absent); it then
  re-verifies the directory through the lease (Linux `openat2`
  beneath/no-symlink admission; other Unix `symlink_metadata` owner/mode
  checks). An existing invalid directory is refused and never repaired,
  replaced or removed.
- The owner binds `control.sock` at mode 0600 in the 0700 profile directory,
  verifies socket type, owner, mode and link count, and replaces only an
  identical stale socket after acquiring the lease. On Linux each accepted
  peer is checked with `SO_PEERCRED` against the effective user; other Unix
  targets rely on the private directory/socket modes and the token.
- Every request is one bounded newline-delimited frame authenticated with the
  exact 64-hex token; every reply is bounded and decoded exactly. Unknown
  methods, wrong tokens, malformed replies, timeouts and missing owners fail
  closed. The CLI never retries a request whose outcome is unknown. The
  `tools.state`, `connections.state` and `settings.summary` replies are
  bounded to 16 KiB and carry no secrets, tokens, internal addresses or
  credentials.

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
fresh-profile bootstrap (including a missing profile directory and the
`native-state-v5` 0700 / `settings.json` 0600 defaults), invalid-state and
invalid-settings refusal without creating state, wrong tokens and permission
refusals, `stop`, lease release, stale-socket recovery, and the full-app
commands (`tools`, `channels`, `profile`, `settings`, `activity`) over the
real owner socket. The Windows integration tests serve the authenticated
protocol over a real named pipe and exercise `status`, `stop`, wrong-token
refusal, the full-app commands (`tools`, `channels`, `profile`, `settings`,
`activity`) and the fail-closed `start`.

## NOT_RUN

- A real TTY/console integration run of the styled output on Windows and
  Linux (styled rendering is covered by pure render tests for every colour
  depth; piped integration tests cover the byte-stable plain contract).
- A live interactive dashboard session on a real terminal (raw mode, mouse
  capture, alternate screen switching, resize, Start Core child lifecycle).
  State transitions, mouse hit-testing, sanitization and rendering are covered
  by pure tests, and the non-TTY entry/flag contract by integration tests; no
  PTY/ConPTY harness exists in this environment.
- Runtime channel connect/disconnect: v5 channels are configured in
  `<profile>/settings.json` and started by Core at startup; the Core dispatch
  refuses the legacy `connect`/`disconnect` wire methods, so the CLI and
  dashboard expose read-only channel state (`channels`) instead of commands
  that could only fail.
- Windows path-based owner `start` (unsupported by design; the Windows Core
  entry is the Home/Core activation flow) and Windows ACL ownership proof for
  the CLI profile admission.
- Non-Linux Unix peer credential verification (`SO_PEERCRED` is Linux-only in
  the workspace's safe API).
- Installed CLI, packaging, release, v4 profile import and any live provider
  or connector.

### Offline owner setup and administration (Linux)

`setup [--root <path>]` prepares private v5 state under the exclusive owner
lease; the optional root is a local approved-root grant. `roots add <path>`,
`roots remove <alias>`, `permissions <name|read-only> on|off`, and
`connect|disconnect <openai_tunnel|tailscale|zrok2>` use the same validated
settings mutation, only with no live owner. Explicit `--profile <path>` is
required. These commands never start Core; connect requires existing provider
configuration and saves only the next startup's enablement. Windows owner
setup/edits require installed Desktop. Existing read-only commands still
require authenticated local Core. `permissions` shows live effective grants;
`machine show` shows profile context and `service status` shows owner state,
without claiming machine identity or OS service management is implemented.
