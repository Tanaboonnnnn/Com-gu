# ComGu v5 durable job runtime

Production durable job runtime for the native Core. It is separate from app
Durable Run projections (`comgu-core`), terminal/PTY handles and Gemini job
receipts (`comgu-gemini-receipts`): it has its own crate, its own SQLite file
(`v5-jobs.sqlite3`, application id `CGJ5`, format 1) and no dependency on
those subsystems.

## Lifecycle

| State | Meaning | Allowed next states |
| --- | --- | --- |
| `QUEUED` | Persisted, waiting for a worker slot | `RUNNING`, `CANCELLED` |
| `RUNNING` | Claimed by one worker with a lease and deadline | `SUCCEEDED`, `FAILED`, `CANCELLED`, `TIMED_OUT`, `INTERRUPTED` |
| `SUCCEEDED` | Handler returned success (or reconciliation proved applied) | terminal |
| `FAILED` | Handler returned failure (or reconciliation proved not applied) | terminal |
| `CANCELLED` | Cancelled before start, acknowledged by the handler, or cancelled before recovery | terminal |
| `TIMED_OUT` | Deadline passed while running | terminal |
| `INTERRUPTED` | Previous attempt outcome is unknown | `SUCCEEDED`/`FAILED` only through reconciliation evidence |

`INTERRUPTED` is never dispatched, never re-queued and never replayed. There is
no transition from `INTERRUPTED` back to `QUEUED` or `RUNNING`.

## Guarantees

- **Stable job ids.** `job-<seq>` where `seq` is a persisted monotonic counter.
  Ids survive reopen and are never reused.
- **Idempotency keys.** `submit` is deduplicated by key. An identical duplicate
  (same kind, payload bytes, effect class, timeout and max attempts) returns the
  existing job with `created == false`; any difference is `Conflict`. The unique
  key constraint also protects concurrent submitters.
- **Persistent state.** SQLite with `journal_mode=DELETE`, `synchronous=EXTRA`,
  `trusted_schema=false`, a strict canonical schema and a bounded row size. The
  database is opened only from an already-authorized private profile directory
  under the caller's exclusive owner lease; unknown files, symlinks, stale
  sidecars and tampered schemas fail closed.
- **Atomic transitions.** Every transition is one `BEGIN IMMEDIATE` transaction
  with a compare-and-set on the predecessor row. Nothing is returned or
  published before `COMMIT` succeeds. A proven rollback returns `NotWritten`
  and leaves the store usable; an ambiguous commit returns `UnknownCommit` and
  poisons the store (`Unavailable`) until it is reopened.
- **Bounded concurrency.** A fixed pool of `max_concurrent` worker threads
  (1–64) claims the oldest queued job whose kind has a registered handler.
  `claim_next` increments the attempt and sets the lease and deadline.
- **Cancellation.** Queued jobs cancel immediately. Running jobs persist
  `cancel_requested` and signal the in-process handler; a real completion wins
  the race, and a handler that acknowledges cancellation settles `CANCELLED`.
  External cancel requests are observed by the next heartbeat.
- **Timeout.** Each job has a bounded timeout (1 ms–24 h). The supervisor (or
  an explicit `tick`) moves running jobs past their deadline to `TIMED_OUT`,
  signals the handler and rejects its late result as a stale attempt.
- **Heartbeat.** The supervisor extends the lease of locally running jobs every
  `heartbeat_interval_ms` and reports `CancelRequested` or `Lost`. A lost
  attempt cannot settle.
- **Crash/restart recovery.** `JobStore::recover` consumes a freshly opened
  store before any worker starts. Running side-effecting jobs become
  `INTERRUPTED` regardless of remaining attempts. Running read-only jobs with
  attempts left are re-queued; a pending cancel request cancels them instead;
  exhausted read-only jobs become `INTERRUPTED`. Queued and terminal rows are
  unchanged.
- **Reconciliation, never replay.** `reconcile` accepts external evidence for an
  `INTERRUPTED` job: `Applied` resolves it to `SUCCEEDED`, `NotApplied` to
  `FAILED`, and `Unknown` is refused with `InconclusiveEvidence`. Identical
  duplicate reconciliation is idempotent; contradictory evidence is rejected.
- **Handler panics.** A panicking handler settles a read-only job as `FAILED`
  (`handler_panicked`) and a side-effecting job as `INTERRUPTED` because its
  effect may be unknown.
- **Shutdown.** `shutdown` stops admission, cancels handlers and waits up to the
  grace period. Jobs still running afterwards are settled as `INTERRUPTED`
  (side-effecting) or re-queued (read-only with attempts left); stuck worker
  threads are detached and their late results rejected.

## Bounds

Ids ≤ 64 bytes, idempotency keys ≤ 512 bytes, kinds ≤ 128 bytes, payloads ≤ 64
KiB, outcome details ≤ 4096 bytes (truncated on a UTF-8 boundary), outcome codes
≤ 64 bytes (invalid handler codes fall back to `failed`), timeouts 1 ms–24 h,
attempts 1–8, at most 100,000 jobs, list limit 1–1000.

## Verification

Local Windows x64, Rust 1.97.1 (`x86_64-pc-windows-gnu`), `CARGO_TARGET_DIR` on
`D:`:

```sh
cargo +1.97.1-x86_64-pc-windows-gnu fmt --manifest-path native/Cargo.toml --all -- --check
cargo +1.97.1-x86_64-pc-windows-gnu clippy --manifest-path native/Cargo.toml --locked --workspace --all-targets -- -D warnings
cargo +1.97.1-x86_64-pc-windows-gnu test --manifest-path native/Cargo.toml --locked --workspace
```

The crate's 38 unit tests cover lifecycle transitions, idempotent dedupe and
conflicts, stable ids across reopen, atomic publish-after-commit (proven
rollback and a real `SQLITE_BUSY` commit failure that poisons the store),
cancellation (queued, running, external, completion-wins-race), timeout,
heartbeat, bounded concurrency/FIFO, handler panics, shutdown, crash recovery
on a disposable SQLite database, and unknown-outcome reconciliation that
refuses replay.

**NOT_RUN:** wiring into a live Core/profile startup under `ProfileLease`,
installed-app restart or power-loss durability, real OS process termination,
other operating systems, and live connector/provider handlers. The tests use
disposable SQLite databases and synthetic handlers only.
