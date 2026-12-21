# Internal app Durable Run history status

`RunStore::observe_historical_status` is for an in-process consumer that
already owns the proper loaded store and independently verified the actor.
It compares both identities exactly. Missing, wrong-owner, empty, or
unpersistable selectors yield the same empty result. Any uncertain save
makes the store unavailable, including this lookup. A matching string by
itself is not authentication or authorization, and this is not a network
operation or a cross-profile selector.

Only a finite status is returned, never IDs, the owner, clock values,
storage details, command information, or raw errors. Recorded Running and
Waiting become **ActiveUnverified**, not a surviving worker or process. The
other recorded outcomes stay distinguishable as RecordedSuspended,
RecordedNeedsReconciliation, RecordedCompleted, or RecordedCancelled.
None is permission to recover a lease or resume/replay a job. No I/O, scan
of a profile directory, raw SQL, write, or clock read occurs on lookup.
The shared 16,000-byte bound is the **existing** native storage constraint,
not a new credential format, trimming rule, or change to the database schema.

## What is already real, and what's blocked

The existing native `SqliteProjection` genuinely stores and reloads these
app Durable Run records. The existing SQLite commit/close/reopen regression
now reads redacted status both before and after reopen, checks ordinary
owner-mismatch and missing records, and checks that a recorded Waiting after
reopen is still unverified. This is not the Gemini Job ID receipt store or
legacy app database, and is not a native job executor.

Do **not** expose this as owner or IPC status yet. The current
`ProfileLease` is opaque, while the existing `SqliteProjection::open` takes
an independent trusted path and uses read/write for SQLite recovery even
when opening existing data. Possessing a separate lease or matching a
display path is not proof that the projection belongs to the same profile.
There is intentionally no new opener or startup attachment, no claim that
SQLite reopen cannot write its hot journal, and no change to status-only
worker defaults. The next connection requires one verified owner authority
that binds the existing store to its *same* approved profile and supplies
an already authenticated actor; only then attach historical status to that
owner's bounded in-process lifecycle. Keep profile and per-operation
authorization independent from any persisted observation.

## Verified proof

Baseline: [8446343a](https://github.com/Tanaboonnnnn/Com-gu/commit/8446343a187b1704118b6f5cea701a2366a4b796);
relevant committed native source is unchanged from [269e00d6](https://github.com/Tanaboonnnnn/Com-gu/commit/269e00d64bb451783f708c06ac1e010d64bd38f3).
The GitHub branch, intervening file lists and exact input Git blobs were
verified with GitHub All. The existing store and model are source of truth:
[`SqliteProjection::open`](https://github.com/Tanaboonnnnn/Com-gu/blob/8446343a187b1704118b6f5cea701a2366a4b796/native/crates/comgu-storage/src/lib.rs#L38-L95),
[`RunStore`](https://github.com/Tanaboonnnnn/Com-gu/blob/8446343a187b1704118b6f5cea701a2366a4b796/native/crates/comgu-core/src/run_store.rs#L43-L135),
and [app Durable Run states](https://github.com/Tanaboonnnnn/Com-gu/blob/8446343a187b1704118b6f5cea701a2366a4b796/native/crates/comgu-core/src/durable_run.rs#L1-L11).

- RED: two new unit cases and the new assertions in the existing
  uncertain-save and SQLite reopen tests failed against a lookup stub.
- GREEN: Linux x64, Rust 1.100.1, focused 21 PASS / 0 FAIL / 1 existing
  ignored. Default locked native workspace 131 PASS / 0 FAIL / 12 existing
  ignored; formatting and strict workspace Clippy passed. New checks share
  the existing suite; no new CI or release gate and no lockfile changes.
- NOT_RUN: real user profiles, production profile binding, UI/IPC, deployed
  endpoints, live/surviving processes, Windows/macOS SQLite runtime here,
  app restart integration, Gemini receipts and v4 migration. A real DB
  close/reopen in the unit process is not an installed-app restart.
