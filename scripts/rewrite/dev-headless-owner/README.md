# Actual developer-only Linux owner — pair handoff isolation

Executable Phase 4 fixture. It uses the approved joined `StatusHost`,
`ProfileLease`, and one-frame local authentication transport by path from
`../local-status-socket-birth`. It does not edit or copy those implementations.
No public CLI or IPC contract, database, terminal, external listener, live
profile, real credential, provider, or OS secret store.

## Authority and lifecycle

- `COMGU_DEV_HEADLESS_FIXTURE=1` is required. `configure` creates a private
  synthetic directory, fresh opaque ID and exact marker below the compiled
  fixture path. Only the generated ID shape and private marker/path identity
  are accepted, not a path or user-supplied config. IDs are not credentials.
- `start-pair <id>` and the fixed synthetic denial case acquire the same
  accepted single-owner profile lease and transfer it to the joined status
  worker. The trusted launcher owns its input end of an anonymous control
  pipe and provides `probe\n` then `stop\n`. Named FIFOs do not qualify.
- **Pair authentication is fileless**. Only upon the trusted probe the
  actual owner generates a new challenge using the OS. It launches the same
  executable on a fixed private helper branch with two distinct descriptor
  roles: fd 0 reads one bounded 64-byte lowercase-hex value plus EOF through
  a dedicated anonymous pipe created by the owner for the exchange; fd 1 is a
  private connected AF_UNIX stream, not diagnostic stdout. The owner verifies
  the writer is a write-only anonymous pipe and closes it before serving. The
  child verifies read-only access, FIFO type plus Linux PIPEFS_MAGIC, and EOF;
  the status socket is verified AF_UNIX/STREAM and current UID. No challenge is
  carried in argv, env, diagnostics, or a pathname. The private helper accepts
  **no profile ID or path** and cannot load the owner's challenge from disk.
  Bare or invalid invocation emits no diagnostics or status frame. Passing
  an independently supplied value does not confer the actual owner's fresh
  challenge. The real worker is contacted only after authenticated status.
- Named runs are separately gated by `COMGU_DEV_NAMED_STATUS_FIXTURE=1`.
  This hosted-only path still uses its distinct synthetic `challenge.once`
  identity contract. A named owner binds directly at mode 0600 in the verified
  private fixture, checks actual UID, mode, inode and peer UID, and allows
  only one separate `status <id>` process and one exchange. That process
  confirms the current worker's exact `Held / NotOpened` response independently.
  The owner reports `exchange:closed`, not guaranteed status verification.
  The name is never a route to production, and a stale named artifact fails
  rather than letting the owner silently remove unknown evidence.
- The status wire has no shutdown or other mutation. Synthetic denial
  leaves the lease held until trusted local stop. Closing launcher control
  before the probe stops setup and releases the lease. Successful pair
  exchange reaps the exact helper before reporting completion; failure cancels
  and reaps only an actual fixture child spawned by the owner, not a PID by
  lookup. Local stop joins before the returned lease is dropped.
- Test cases intentionally retain the lock and marker in each disposable
  synthetic directory; no teardown guesses ownership or unlinks a lease
  lock. Use disposable runner/worktree teardown; don't run this in a product
  profile. This is not protection from arbitrary control by the same account
  (e.g. changing the executable, inspecting process memory, or replacing the
  environment), and there is no production crash-cleanup claim.

## Verification

With accepted sibling dependencies and pinned Cargo inputs cached:

```sh
cargo fmt --check
cargo test --locked --offline
cargo clippy --locked --offline --all-targets -- -D warnings
```

Dot Debian Linux x64, Rust/Cargo 1.100.1. RED: the original helper accepted the
old profile-argument branch rather than returning unsupported (expected 2,
observed 3 with no valid descriptors). GREEN: helper refuses that argument,
zero bytes are sent for absent/partial/extra/non-hex inherited handoff,
ordinary pair works across two owned processes, restart works with no challenge
file, second owner blocked, wire mutation refused, owner control close releases
lease, and named scope cannot be reached without the named opt-in. Restart uses
a new OS random request in source; tests do not expose private values to measure
their difference. No named bind attempt on Dot for this revision.

The separate raw hosted test intentionally stays ignored by default:
```sh
cargo test --locked --offline --test lifecycle separate_named_status_process_then_owned_pipe_stop -- --ignored --test-threads=1
```

The hosted test explicitly opts into named mode in both child processes and
requires a real pathname bind, real status response, owned cleanup and lease
reacquisition; environment errors are not turned into passes. Actual named
owner, production IPC/security parity, persistence, migration, packaging and
non-Linux operation are **NOT_RUN**. No production or release gate changes.
