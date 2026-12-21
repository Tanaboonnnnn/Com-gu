# Native status host reference (Phase 4/15, disposable Linux fixtures)

This historical package now re-exports the single workspace implementation
from `native/crates/comgu-runtime-owner`; consumers do not need to change
their fixture imports. Its previous in-crate join-order proof moves to the
workspace crate, which tests only private disposable profiles.

Composes the **actual** `ProfileLease` with a Rust owner thread and bounded status
mailbox. It takes the lease by value, does not open another path, and reports
`Held / NotOpened` as an internal point-in-time snapshot. It has no database or state
persistence, IPC endpoint, listener, credential reader, terminal, provider integration,
or external callback/runner. It is not a production host.

## Why storage is deliberately not integrated

Read-only inspection at ComGu commit `a19834765f743ba5d0288b8730485e4dd75db7f8`:

- `native/crates/comgu-profile/src/lib.rs`: `ProfileLease::try_acquire` holds a
  directory file descriptor and retains a checked lease-file handle acquired relative
  to it. It does not export a stable SQLite-open capability.
- `native/crates/comgu-storage/src/lib.rs` lines 38–85: `SqliteProjection::open`
  accepts a pathname, checks the profile and sidecar paths, optionally creates by
  path, and asks rusqlite to open that path with `SQLITE_OPEN_NOFOLLOW`. Opening
  existing v5 state can perform SQLite recovery; it isn't harmless discovery.
- An unshipped composition draft first acquires a lease and then calls
  `SqliteProjection::open(profile, mode)` using the independent pathname. Holding the
  former doesn't, by itself, bind the latter to the same directory. A before/after
  comparison of metadata would not provide the contract before SQLite has opened
  the database and may have touched recovery artifacts.
- [SQLite open API](https://www.sqlite.org/c3ref/open.html) takes a **filename and VFS
  name**, not the already-open directory descriptor. `NOFOLLOW` is still required
  for the existing pathname contract; it does not pin name resolution to the lease's
  directory inode. The pinned rusqlite 0.44.0 wrapper takes `AsRef<Path>` and
  forwards the path to SQLite. [SQLite VFS](https://a1.sqlite.org/c3ref/vfs.html)
  also has separate operations for main databases, rollback/WAL files and other
  artifacts; qualifying only the main filename would not be a durable same-authority
  contract. This follows from the checked APIs and pinned source, not from an
  exploit test or from a claim that every SQLite VFS lacks a solution.

A future database integration must separately document and prove either a stable,
protected namespace through the lifetime of all SQLite I/O or a reviewed
descriptor-anchored storage contract for both the primary file and its related
operations. Neither is established here. No procfd trick, permissions change,
no-follow bypass or live database was used.

## What the candidate really composes

- `StatusHost::start(ProfileLease, MailboxCapacity)` transfers the acquired authority
  into one real worker. It never sees the profile pathname. The already-existing
  profile selector/lease layer still determines whether acquisition was authorized.
- Nonblocking submission; 1–64 outstanding slots. A slot remains charged
  while a request is pending or an answered ticket has not been consumed/discarded.
  Credits are shared by worker and ticket, and admission does a bounded number
  of atomic attempts; callers may get conservative backpressure under contention.
  The worker has no arbitrary code execution or blocking reply API.
- Explicit shutdown and ordinary host drop close the last command sender and
  drain bounded status work. On success the worker returns its ProfileLease
  through the JoinHandle; close drops that lease **after successful join**.
  A panicking worker can unwind its lease earlier; panic-path ordering was
  not qualified. A completed ticket is a snapshot, not a persistent owner
  assertion. Wait/join operations are not UI-thread APIs.

## Verification

The facade depends on the existing workspace owner, whose only direct runtime
dependency is the existing profile crate. This reference's additional rustix
dependency is test-only. No SQLite, Tokio or legacy Node is linked by the owner.

From this directory on Linux, with the pinned dependencies already cached:

```sh
cargo fmt --check -p comgu-status-host-candidate
cargo test --locked --offline -p comgu-status-host-candidate
cargo clippy --locked --offline -p comgu-status-host-candidate --all-targets -- -D warnings
```

Debian x86-64, Rust/Cargo 1.100.1. RED: integration tests initially could not resolve
the absent host API. Review regression RED: an actual second acquire succeeded
while the first worker had finished but was not joined. Earlier GREEN evidence: 1 exact join-order
unit test (now qualified in the workspace crate) and 8 integration tests (plus one normally ignored child helper
deliberately invoked by the parent), fmt, and strict clippy passed. A child process contends on the actual fixture lease before and after
shutdown, and again on the same held fixture inode after a disposable rename. Tests
also verify over-capacity behavior including concurrent callers and unread tickets,
bounded timeout arguments, drop/join, and that a **directory mimicking the DB
filename** plus its synthetic marker remains untouched. They do not open a DB.
Fixture creation and cleanup are limited to seeded private test cases beneath
`fixture-cases/`; helper subprocesses validate the supplied fixture marker.
Integration fixture moves use Linux same-parent `RENAME_NOREPLACE`, and cleanup
rechecks recorded directory and artifact identity, verifies no unknown members,
and removes only specified fixture entries without recursive deletion. It refuses
a stale occupied move target or unexpected member; this is a test fixture
discipline, not a guarantee about noncooperative same-account writers. The
same rustix pin is a harness-only direct dev dependency; runtime tree unchanged.

Cross-platform support, authorized real-profile selection, durable same-authority DB
open and sidecar recovery, app IPC, real migration and provider interoperability:
**NOT_RUN**. No production code path or release gate uses this fixture.
