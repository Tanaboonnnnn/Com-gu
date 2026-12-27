# comgu-exec — native `exec_command` / `write_stdin` over `comgu-terminal`

`comgu-exec` is the Core process manager behind the `exec_command` and
`write_stdin` MCP tools. It runs model-issued shell command strings in
`comgu-terminal` sessions (Windows ConPTY, Unix POSIX PTY), drains bounded
output, and records each `exec_command` session in the durable job runtime when
one is wired.

## Owner binding

- `ExecManager::from_profile_lease(roots, lease, config)` binds the manager to
  a live `comgu_profile::ProfileLease` through `comgu_terminal::OwnerProof`.
  The lease is retained for the process lifetime because the terminal engine
  borrows it for `'static`; the OS releases the profile lock at process exit.
- `ExecManager::from_owner_proof(roots, proof, config)` is the owner-proof
  seam. Tests pass a fixture lease proof (`comgu_terminal::OwnerProof::fixture`
  behind the `test-fixture` feature, enabled only by dev-dependencies).
- There is no constructor without an owner proof. `NativeCoreBackend` reports
  `TOOL_UNAVAILABLE` for both tools until an `ExecManager` is wired, and
  `TOOL_DISABLED` when the live `command` capability is off.

## Shell parity (v4 `src/main/mcp/tools-core.ts` + `src/main/codex/shell.ts`)

- `cmd` is a shell command string. The host shell is selected per call:
  PowerShell (`pwsh`, then `powershell.exe`) on Windows, the configured POSIX
  login shell (`$SHELL`, then `bash`/`zsh`, then `/bin/sh`) elsewhere. An
  explicit `shell` is resolved by name or path (relative paths resolve against
  the command workdir) and refused with `SHELL_NOT_FOUND` when it cannot be
  resolved — it is never silently replaced by another shell.
- `login` defaults to false on Windows (no profile) and true elsewhere
  (`-lc`); `login: true` on Windows omits `-NoProfile`. PowerShell scripts are
  prefixed with the UTF-8 console/module-path preamble before spawn.
- `cmds` (1–20 entries) is composed into one shell program (`command-batch`
  parity): every command runs sequentially in the same shell session so
  variables, environment changes and the working directory carry over; each
  section gets a random framing marker, `--- command i/n ---` banner and
  `--- exit code c ---` marker; ordinary non-zero exits do not stop the batch
  and the batch exits with the first non-zero code.
- PowerShell quoting repair: a bash-style `\"` inside a double-quoted argument
  is re-quoted to a single-quoted PowerShell argument when bash's rules read
  the line cleanly and PowerShell's do not (or the argument is provably
  ripgrep's pattern slot), with a note explaining the rewrite.
- PowerShell glob/brace normalization: unquoted `*`/`?` operands in ripgrep's
  path slots (first statement only) are expanded against the resolved workdir
  exactly as a POSIX shell would; bash brace groups are expanded textually;
  quoted globs, flag values, unknown flags and non-ripgrep commands are left
  untouched. Each rewrite adds a note.
- Bundled ripgrep binding: bare `rg`/`ripgrep` at a top-level statement or
  pipeline head is rewritten to the absolute bundled executable (`& '<path>'`
  on PowerShell, `'<path>'` on POSIX) and its directory is prepended to the
  child PATH. `cmd` is left alone.
- `apply_patch` interception: a single `cmd` that is an explicit
  `apply_patch <<'EOF' ... EOF` invocation (optionally `cd <path> &&`) is
  applied through `comgu_patch` against the resolved workdir without spawning
  a shell; relative hunk paths are rebased onto the workdir (or the `cd`
  directory). A script that is itself a patch without an explicit
  `apply_patch` call is refused with the implicit-invocation error. `cmds`
  batches are not intercepted.
- Benign non-zero exits: exit 1 from a path-qualified search program
  (`rg`, `ripgrep`, `grep`, `egrep`, `fgrep`, `findstr`) with no diagnostic
  line, or from a reporting git command cut short by `Select-Object -First`,
  is classified as a result rather than a failure and explained in a `Note:`
  line. Batches classify each section on its own command and output.
- Recovery hints: `fatal: not a git repository`, unexpanded PowerShell globs,
  missing search paths, PowerShell quote/parser refusals, PowerShell 5.1
  `&&`/`||`, `JAVA_HOME is not set` and `cannot find GOROOT` add actionable
  notes to the result.
- Toolchain discovery (Windows): when `JAVA_HOME`/`GOROOT` is unset and the
  tool is not reachable on PATH, the first verified toolchain (`javac.exe` for
  Java so a JRE is never chosen, `go.exe` for Go; version-descending directory
  order) is filled in and its `bin` prepended to PATH. Existing variables and
  reachable tools are never overridden.
- `workdir` is a virtual `/alias[/sub]` path or a native absolute path that
  canonicalizes inside one of the host-approved roots; `.`/`..` components and
  paths outside the roots are refused with path-free errors.
- The terminal engine receives a `CommandSpec` with a `CommandScope` over the
  approved roots, the allowlisted parent environment plus the deterministic
  v4 defaults, `CODEX_CI=1`, and the PATH/JAVA_HOME/GOROOT overrides described
  above.
- `tty` is accepted for schema compatibility; the native terminal engine always
  allocates a PTY, so `tty: false` does not switch to plain pipes.

## Tool behavior

- `exec_command`: `cmd` or `cmds`, `workdir`, `yield_time_ms` (clamped to
  250–30000 ms, default 10000), `max_output_tokens` (default 10000, ceiling
  262144), `tty`, `shell`, `login`. Output is drained into a 1 MiB head/tail
  buffer (half head, half rolling tail, explicit omission count) and truncated
  with the v4.1.7 token policy. A yield deadline returns `session_id`,
  `status_handle` and `terminal_handle` while the process is still running; a
  finished process returns its exit code and no session id.
- `write_stdin`: `session_id`, `chars`, `yield_time_ms`, `max_output_tokens`,
  `terminal_handle`, or `mode=status` with `status_handle`. Writes wait the
  yield window (250–30000 ms, default 250); empty polls wait 5000–300000 ms
  (default 5000) and return on first output. The Ctrl-C character (U+0003) as
  the sole input cancels the session's process tree. `mode=status` is a
  non-draining snapshot: `running`, `exited` (with exit code when known), or
  `unknown`. Unknown is never evidence of exit: a missing session, a closed
  session or a mismatched `status_handle` all answer `unknown`.
- `ExecManager::cancel`, `close`, `status` and `shutdown` expose the same
  lifecycle to the Core host. Exited sessions stay queryable until capacity
  pressure evicts the least-recently-used exited entry (64 sessions max).

## Job recording

When `ExecManager::with_jobs(runtime, recorder)` is wired:

- The host registers `ExecJobRecorder::handler()` under kind `exec_command`
  before opening the `JobRuntime` (`ExecJobRecorder::register`).
- Each `exec_command` session submits one job with kind `exec_command`,
  payload `{"command": "...", "cwd": "/alias/..."}` and effect class
  `SideEffecting` (one attempt, 24 h timeout). The handler waits for the
  session outcome and settles the job: `succeeded` for exit 0, `failed` with
  code `exit:<n>` for nonzero exits, `cancelled` when the session was
  cancelled. The outcome detail is `exit code: <n|unknown>` plus a bounded
  (2 KiB head/tail, 4 KiB detail) output summary.
- Cancelling the job through the runtime cancels the session's process tree.
- Without a wired runtime no job is submitted and `exec_command` works
  unchanged.

## Verification

- `cargo test -p comgu-exec --locked` (wrapped with the shared build-slot
  wrapper): unit tests for argument validation, shell detection and argv
  derivation, command batch composition/parsing, PowerShell quoting repair,
  glob/brace normalization, ripgrep binding, benign-exit classification,
  recovery hints, toolchain discovery, apply_patch interception parsing,
  head/tail buffer, truncation, response shapes, yield clamps and job
  completion mapping; loopback tests through the real Core MCP server and
  `NativeCoreBackend` covering initialize → tools/list → `exec_command`
  echo/exit code, shell syntax and one-session `cmds`, explicit shell,
  apply_patch interception, benign search exit, quoted args, cwd resolution,
  long-running session + `write_stdin` stdin round trip, `mode=status`
  running/exited/unknown, cancel, sequential `cmds`, cwd and shell refusals,
  argument validation, job recording and the live guard/unavailable paths;
  plus a measured echo latency print.
- `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D warnings`.

## NOT_RUN

- OS-enforced confinement is the default (`ExecConfig::confinement` is
  `ConfinementMode::Default`): each command gets a policy from
  `ConfinementPolicy::for_exec_session` (write roots from the approved scope,
  platform system read roots, network denied, default limits). Windows
  enforces write roots and process/memory/UI limits via a write-restricted
  token and Job Object (read roots and network denial are not enforced);
  Linux enforces Landlock + seccomp + rlimits; macOS fails closed. When the OS
  mechanism is unsupported the command is refused and Core logs a
  `confinement_unavailable` event. Other preparation or enforcement errors
  fail closed. `ExecConfig::with_confinement(policy)` pins an explicit policy
  and always fails closed; `ExecConfig::without_confinement()` disables
  confinement explicitly and reports `confinement = "disabled"`.
  `ExecConfig::with_confinement_scope(profile)` (set by the Core runtime to
  the profile directory) makes Windows reuse one stable per-profile capability
  SID and grant each approved root once instead of propagating and revoking
  ACLs per session; an explicit `with_confinement(policy)` keeps the
  per-session SID so a narrower policy is not widened by shared grants.
- `tty: false` plain-pipe mode (the terminal engine is PTY-only).
- Live Core/profile startup under a real `ProfileLease` (Windows path-based
  lease acquisition is unsupported by design; tests use the fixture proof).
- Real installed-app checks, v4 data, credentials or providers.
- Windows 10/ARM64 and non-Linux/macOS Unix variants.
