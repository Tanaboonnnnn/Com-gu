# comgu-exec — native `exec_command` / `write_stdin` over `comgu-terminal`

`comgu-exec` is the Core process manager behind the `exec_command` and
`write_stdin` MCP tools. It runs structured commands in `comgu-terminal`
sessions (Windows ConPTY, Unix POSIX PTY), drains bounded output, and records
each `exec_command` session in the durable job runtime when one is wired.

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

## Scoped-command contract

- `cmd` is split into an absolute program path plus bounded argv tokens. Single
  and double quotes group whitespace; there are no escape sequences, variable
  expansions, globs, pipes or redirections. Unquoted shell control operators
  (`| & ; < > \` newline`) are refused. A non-absolute program is refused.
- `workdir` is a virtual `/alias[/sub]` path or a native absolute path that
  canonicalizes inside one of the host-approved roots; `.`/`..` components and
  paths outside the roots are refused with path-free errors.
- The terminal engine receives a `CommandSpec` with a `CommandScope` over the
  approved roots, the allowlisted parent environment plus the deterministic
  v4 defaults, and `CODEX_CI=1`.
- `tty` and `login` are accepted for schema compatibility. The native terminal
  engine always allocates a PTY and never launches a shell, so `login` has no
  effect. `shell` is refused with an explicit message.

## Tool behavior

- `exec_command`: `cmd` or `cmds` (1–20 sequential commands in one numeric
  session), `workdir`, `yield_time_ms` (clamped to 250–30000 ms, default
  10000), `max_output_tokens` (default 10000, ceiling 262144), `tty`, `login`.
  Output is drained into a 1 MiB head/tail buffer (half head, half rolling
  tail, explicit omission count) and truncated with the v4.1.7 token policy.
  A yield deadline returns `session_id`, `status_handle` and `terminal_handle`
  while the process is still running; a finished process returns its exit code
  and no session id. `cmds` labels each section (`--- command i/n ---`), keeps
  going after ordinary nonzero exits, and reports the first nonzero exit code.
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
  wrapper): unit tests for argument validation, tokenizer, head/tail buffer,
  truncation, response shapes, yield clamps and job completion mapping;
  loopback tests through the real Core MCP server and `NativeCoreBackend`
  covering initialize → tools/list → `exec_command` echo/exit code, quoted
  args, cwd resolution, long-running session + `write_stdin` stdin round trip,
  `mode=status` running/exited/unknown, cancel, sequential `cmds`, cwd and
  non-absolute program refusals, argument validation, job recording and the
  live guard/unavailable paths; plus a measured echo latency print.
- `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D warnings`.

## NOT_RUN

- OS-enforced confinement is the default (`ExecConfig::confinement` is
  `ConfinementMode::Default`): each command gets a policy from
  `ConfinementPolicy::for_exec_session` (write roots from the approved scope,
  platform system read roots, network denied, default limits). Windows
  enforces write roots and process/memory/UI limits via a write-restricted
  token and Job Object (read roots and network denial are not enforced);
  Linux enforces Landlock + seccomp + rlimits; macOS fails closed. When the OS
  mechanism is unsupported the command runs unconfined, the response carries
  `structured.confinement = "unavailable"` with a warning, and Core logs a
  `confinement_unavailable` event. Other preparation or enforcement errors
  fail closed. `ExecConfig::with_confinement(policy)` pins an explicit policy
  and always fails closed; `ExecConfig::without_confinement()` disables
  confinement explicitly and reports `confinement = "disabled"`.
- Live Core/profile startup under a real `ProfileLease` (Windows path-based
  lease acquisition is unsupported by design; tests use the fixture proof).
- Real installed-app checks, v4 data, credentials or providers.
- Windows 10/ARM64 and non-Linux/macOS Unix variants.
