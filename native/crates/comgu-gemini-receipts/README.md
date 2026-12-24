# Gemini receipt and idempotency candidate: pure Rust

Separate from ComGu Durable Runs, the PTY/terminal subsystem, and the persistence
adapter. No processes, filesystem/runtime side effects, SQLite, MCP server, authorization
implementation, credentials or live provider. Dependency-free. These are pure
commands, storage plans, adjudication, and advisory effect labels.

## V4.1.7 source contract

Exact reference `11bcbf23d30b2332483e78bbcd29b3be6cebdbb6`:

- `extras/gemini-preview/job-registry.mjs` lines 9–18, 45–69, 77–109:
  bounds, active states, opaque owner/request keys, readiness/recovery, scoped
  records, actual wire view and terminal retention.
- Same file lines 140–221: cooperative stop, bounded approval, last run-grant
  check, Running before dispatch, actual runner settlement, and insert before
  effects. Lines 223–263: status/log scope checks, cancel and bounded owner Stop.
- `extras/gemini-preview/job-registry.test.mjs` lines 27–74, 102–146, 159–218:
  duplicate and conflict cases, scope, restart, local approvals, stop/cancellation
  races, and unconfirmed native exit.
- `src/main/gemini-unified-tools.ts` lines 15–47, 55–72, 100–132, 158–187:
  Gemini-only tool context, workspace-derived grant, trusted review and bounded
  runner. Desktop's v4 adapter **always supplies** the local approve callback.
  `NotConfigured` describes the generic registry seam only; a Desktop adapter
  must not use it to skip consent. The actual adapter/canonical spec processing are
  not ported here.

## Safety boundaries and integration obligations

- `WireState` contains exact v4 spellings, independent of preflight, local approval,
  owner stop, pending persistence and ephemeral runner possession. Exit codes are
  safe integers, and unavailable outcomes have no fabricated exit or success.
  Core/Dotmai durable job names or queue classes are not repurposed.
- Receipt identity is the scoped pair of the trusted bridge's opaque owner key
  (principal plus current grant) and request key, compared against the persisted
  spec fingerprint. This crate does not compute hashes, validate command specs,
  or define cryptographic behavior. An adapter must preserve the established byte
  mapping, verify current authorization, never construct `Access` from raw
  client input, and not persist plaintext spec, command, request ID or logs.
  The status view has no fingerprint, raw scope or secret; log lookup checks the
  same scope. A pure cursor planner is included; no log buffer, text,
  sanitizer, storage or transport is included.
- `start`, worker events, cancellation and shutdown produce an immutable
  compare-before-write plan. The adapter must apply the ordered changes atomically
  under the current exclusive owner, verify predecessor conditions, acknowledge
  the exact plan, and treat indeterminate storage as unavailable. The initial
  Queued commit occurs before grant checking, the Awaiting Approval commit
  before local approval, and Running commit before the runner-ready signal.
  A current, scope-bound, one-use `RunnerPermit` is then required: the real
  runner consumes it by value at dispatch. Its copyable work token correlates
  events only; it cannot authorize launch. Bind the runner/cancellation latch
  and all callbacks to the same owner epoch, job and runner generation. The
  adapter must use real revocable authorization, serialization through actual
  handoff and confinement, verify cancellation did not win before launch, and
  revalidate immediately at the action boundary. No outgoing effect may be
  replayed on recovery.
- The exact authenticated retransmit of a pending insert yields internal
  `JoinPending`: fan it in to the same write, acknowledge only once, then
  recheck authorization before giving the same durable job ID back. Other
  requests that hit in-flight persistence yield internal `WritePending`; do
  not report a wire-level `JOB_BUSY` for that state. `Busy` is actual capacity.
  A mismatched spec waiting on a pending insert is re-evaluated for Conflict
  after the insert is known committed.
- Before a runner claim, cancellation can confirm that no runner was handed
  work. After claim, cancellation/revocation stays `cancelling` until actual
  settlement. A real normal exit can win a cancel race; canceled state requires
  stop plus runner acknowledgment. If a claimed runner's outcome **and**
  termination are uncertain, report Interrupted but quarantine its live slot,
  exclude it from pruning, and latch abort once. A repeated uncertainty or an
  already latched cancel/owner stop cannot emit a second per-job abort. The
  adapter must also coalesce emergency owner-wide cancellation into that
  same latch. A matching trusted quiescence observation releases capacity
  only after confirmation, without replacing the previously unknown verdict,
  adding an exit code, or authorizing replay. `Settled` requires real termination
  evidence for the exact native runner generation; callback loss or abort
  delivery is not evidence. `QuiescedWithoutVerdict` is explicit proof of
  no remaining owned work with no exit verdict.
- Owner Stop stores interruption for dispatched work, emits stop targets only
  for unlatched jobs, allows real results during the external bounded wait, then
  seals. Seal is not proof of termination. `Recovery::prepare` requires a
  bounded coherent snapshot, never-reused epoch, and trusted proof that the
  old owner and every old runner are quiescent. A new lock, PID guess, or writer
  exit alone isn't enough. Recovered active receipts become interrupted, with
  no live work token, approval, or late old-epoch settlement. Recovery is not
  open until atomic changes are confirmed. The exported fixture projection
  isn't a durable snapshot or a way to recover after unknown commit.
- V4 retains terminal receipts for exactly seven days and then allows a new
  explicit request using the key; active receipts never age out. A bridge that
  internally knows a submission is a retry must use `KnownRetry`, which never
  creates replacement work when the old receipt is missing. There is no proof
  of durable deduplication outside v4's retained horizon across external clients.
  A quarantined slot is an exception to pruning: the public Interrupted receipt's
  retention value is a minimum during quarantine, and confirmed quiescence
  records new settlement time without altering the verdict.
- Intentional conservative boundaries: a rejected or ambiguous journal write
  quarantines this in-memory owner; prune and insertion may be batched, so a
  rejected submission need not sweep unrelated rows. A cancellation in the
  new durable/post-write preclaim gap is confirmed no-launch. Internal check
  failures without a v4 wire label must not be assigned new MCP wire codes.

## Log cursor planning (metadata only)

Pinned v4.1.7 [readLogs](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/extras/gemini-preview/job-registry.mjs#L220-L228)
checks the current logs grant and exact scoped receipt before interpreting
the cursor. The planner takes a lazy cursor interpretation and a separate
lazy log-window observation; it does neither for denied/missing receipts,
a pending write, or a stopped/unavailable owner. It takes no log content.

An omitted cursor means zero. Negative, other, or unsafe integer (>2^53−1)
values fail with `JOB_BAD_CURSOR`; a future cursor fails the same way only
for a verified retained window. If an owned cache is authoritatively absent,
the cursor is echoed as the next cursor and both loss/truncation flags are
true, matching legacy. An empty **retained** window is different from an
absent one. A valid retained window can return only a bounded slice within
128 entries; a cursor below its oldest entry is truncated, not a process
restart. A stale/foreign observation binding or malformed/unknown metadata
must never become fabricated history loss. The binding correlates observations
from the intended owner, receipt key/ID and committed receipt generation.
Reusing an ID or rolling back the clock cannot preserve that binding; it is
not authorization, buffer freshness proof, or a permission capability on its own.

Future adapter work: provide authoritative matched-range metadata, preserve the
v4 whole-input sanitizer-before-truncation/withheld policy and byte ceilings
[at output retention](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/extras/gemini-preview/job-registry.mjs#L108-L125),
bind the selection to the same observed buffer generation, and recheck
the live grant immediately before returning text. Never let a planner offset
select a different generation. No real log bytes, process launch, storage,
schema change, live credential, or public MCP route was introduced.

## Reproduce and verification

```sh
cargo fmt --check
cargo test --locked --offline
cargo clippy --locked --offline --all-targets -- -D warnings
```

Debian x86_64, Rust/Cargo 1.100.1. RED: tests could not resolve the not-yet-present
API. Additional RED: the two max_active=1 uncertainty regressions reproduced
creation of a new receipt while prior work could still exist. GREEN: 25
deterministic tests, locked offline, strict lint and formatting.
Actual native job execution, live consent/provider, log transport,
persistence/restart recovery, process termination, CLI/MCP wiring, and
other OS platform behavior: **NOT_RUN**. This slice creates no additional release
gate and should not be shipped alone.
