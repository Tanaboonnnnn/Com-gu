# Native CLI: version, status, start, stop

This is compiled from the main native workspace, not the developer diagnostics
fixture. Its private build target is `comgu-v5-cli-foundation`: it is not
installed as `comgu`, does not replace v4, and is not a release artifact. It
does not load Core, a desktop library or Node. `version` handles OS arguments
and stdout/stderr only; runtime commands require an explicit `--profile <path>`
and never discover, create or fall back to a default or legacy v4 location.

## Invocation contract

- `version`, `--version`, `-v`: off a terminal stdout is only the package
  version and one LF (currently `5.0.0-dev.0`); on a terminal it is the short
  ComGu-CLI banner `ComGu-CLI 5.0.0-dev.0`. Exits 0 and stderr is empty.
  `--json`, `--no-color` and `--profile VALUE` are consumed anywhere in argv
  but do not change version.
- `status --profile <path> [--json] [--no-color]`: admits the explicit
  v5-only profile, reads the private `control.token`, connects to the running
  Core's local control endpoint (Unix domain socket `control.sock`; Windows
  named pipe `\\.\pipe\comgu5-<hash>`), sends the authenticated `status` frame
  and decodes the bounded reply. Plain (non-TTY) output is three lines:
  `ComGu Core: running`, `Lease: held`, `Storage: not_opened`. On a terminal it
  is the ComGu-CLI status card shown under Presentation. `--json` always
  prints `{"runtime":"running","lease":"held","storage":"not_opened"}` plus LF
  with no styling.
- `start --profile <path> [--no-color]`: the explicit ordinary-user owner
  start. It admits the profile, acquires the per-profile lease, requires the
  existing `native-state-v5` directory, ensures the private `control.token`,
  starts the status host and serves authenticated `status`/`shutdown` until
  `stop`. It is never started by install or Desktop launch. On Windows the
  path-based profile lease is unsupported and `start` fails closed (exit 78);
  the Windows Core entry remains the Home/Core activation flow.
- `stop --profile <path> [--no-color]`: sends the authenticated `shutdown`
  frame and prints `Stop requested.` (on a terminal `✓ Stop requested.`) after
  the Core accepts it.
- `--no-color` is a global flag consumed anywhere in argv like `--json`. It
  forces the byte-stable plain output even on a terminal and does not change
  the command, exit code or `--json` bytes.
- Like v4, the parser consumes `--json`, `--no-color` and `--profile VALUE`
  anywhere in argv, ignores other arguments after the first positional command,
  and does not treat `--` as an end-of-options marker. Missing, empty, or
  `--`-prefixed profile values produce `Usage: --profile <path>` (prefixed
  with a red `✗` on a terminal) plus LF on stderr, exit 1, and no command
  output. Runtime commands without `--profile` fail the same way. Help,
  no-argument behavior and unknown commands are unavailable: the plain usage
  line on stderr off a terminal, the styled ComGu-CLI help on a terminal, exit
  2, and no argument echo.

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
ComGu-CLI 5.0.0-dev.0

$ comgu status --profile <path>
ComGu-CLI · Core status
  ● Core    running
  ● Lease   held
  ● Storage not_opened (not opened yet)
  │ --json for scripts

$ comgu help
ComGu-CLI · Usage
  comgu <command> [--profile <path>] [--json] [--no-color]

Commands
  version  Print the CLI version
  status   Show Core status for a profile
  start    Start Core for a profile
  stop     Ask Core to stop

Flags
  --profile <path>  Explicit v5 profile path (required for status, start, stop)
  --json            Machine-readable status output
  --no-color        Disable colour and symbols

$ comgu stop --profile <path>
✓ Stop requested.

$ comgu status --profile <path>
✗ No ComGu Core owns this profile.
```

Non-TTY output is unchanged from the original plain contract: `5.0.0-dev.0\n`,
the three status lines, the exact `--json` line, `Stop requested.\n`, plain
error sentences on stderr and the single-line plain usage. Exit codes are
unchanged. Pure render functions in `src/style.rs` take the colour depth
explicitly so unit tests cover plain, 16-colour, 256-colour and 24-bit paths
without a real terminal; integration tests assert piped stdout/stderr bytes
and `--no-color` parsing.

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

- A real TTY/console integration run of the styled output on Windows and
  Linux (styled rendering is covered by pure render tests for every colour
  depth; piped integration tests cover the byte-stable plain contract).
- Windows path-based owner `start` (unsupported by design; the Windows Core
  entry is the Home/Core activation flow) and Windows ACL ownership proof for
  the CLI profile admission.
- Non-Linux Unix peer credential verification (`SO_PEERCRED` is Linux-only in
  the workspace's safe API).
- Installed CLI, packaging, release, v4 profile import and any live provider
  or connector.
