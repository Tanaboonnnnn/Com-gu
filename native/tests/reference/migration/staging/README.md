# Synthetic staging / rollback acceptance harness

This is a test specification and a **disposable filesystem oracle**, not a migration
implementation. It exercises one possible transactional shape for the future native
importer. No credential fixtures, user files, account, OS vault, tunnel, GUI, external
process pairing, or network are used. The baseline source pin is v4.1.7
`11bcbf23d30b2332483e78bbcd29b3be6cebdbb6`; test work began at v5 development checkpoint
`ccff945323e1774b2289dde540de5cd1732ae081`. The scripts do not compile or call either release.

## Run

Use Python 3.12 on POSIX from this directory, preserving the adjacent
`../fixtures/v4-settings.json` synthetic input:

```sh
python3 -B test_acceptance.py
```

Every test creates a private, random temporary directory next to this suite and removes
only its own directory on completion. The oracle refuses arbitrary roots and checks the
fixture-only marker and private directories/files. These records model synthetic
test-visible sides of the transaction, not actual ComGu files: the marker is **not**
a v4 profile version file, the one-row activity fixture is **not** a real SQLite/WAL
snapshot, and raw backup copies are **not** any credential transfer.

Optional future conformance adapter, not yet implemented:

```sh
COMGU_STAGING_TRUST_TEST_DRIVER=1 \
COMGU_STAGING_TEST_DRIVER='/absolute/path/to/disposable-adapter --test-only' \
python3 -B test_acceptance.py
```

The opt-in is only for a **trusted, test-only adapter already reviewed by the developer**.
It is not a sandbox or a way to run untrusted programs. An absolute executable and the
separate trust variable are required. The harness invokes argv without a shell, discards
stderr, and allows only a small known-status envelope on stdout. It appends absolute new fixture
directory, operation (`migrate` or `rollback`) and fault selector. Driver exits 0 for a
normal status, 3 for a blocked path, 28 for the short-write failure and 75 for the
deliberate immediate process exit. Normal and blocked statuses are single JSON objects
with a `status` label. The process-exit fault produces no stdout. Tests are authoritative
for the exact status/fault strings. Each attempt is an independent process.

The adapter must route only to its assigned disposable profile, expose observed real
on-disk staging/backup/current/retired state in the shape below, and implement deliberate
fault hooks at matching barriers. Do **not** script expected outputs based on fault name.
These file names form a **test adapter interface**, not mandated native layout:

- `legacy/`: immutable source. Byte, inode, type, mode, link, mtime and ctime comparisons
  occur after every invocation; read-induced atime is not part of the invariant.
- `state/backup/`: separate physical files, byte-identical known fixture subset,
  exclusive private directory/file modes (0700/0600); incomplete backup is not claimed
  complete. No attempt here to copy arbitrary entries or recover inaccessible contents.
- `state/staging/` and `state/journal.json`: inspect incomplete bytes and transitions
  `backup-ready` / `staged` / `committed` / `rolling-back` / `rolled-back`.
- `state/current/`: the atomic visibility boundary tested at adjacent fault barriers.
  Must include settings, the exact synthetic event once, and inert route evidence only.
  Nothing in this directory turns a saved route into an active session.
- `state/retired/`: a retired generation keeps post-import v5 edits on rollback.
  No automatic rerun is inferred from the rollback journal.

The verifier reopens case-private directories and checks same ownership and exact 0700
mode along the FD-relative chain, rejecting symlink directory components. It checks source,
backup and visible artifact reads with no-follow, single-link, same-owner regular 0600 file
descriptors and a 512 KiB per-file cap; inventory also bounds aggregate bytes, depth and
entry count. These are verifier constraints for controlled fixtures, not platform security
claims about the oracle or the eventual native implementation.

## Evidence

| Checks | Debian POSIX oracle |
|---|---|
| Actual seven-byte partial settings file; write stops and no current generation; retry reuses untouched full backup | PASS |
| Actual child process exit after backup, after staged journal, after atomic rename but before journal finalization | PASS |
| Byte-identical complete promoted state, retry no-op, and verification rather than finalization of an inconsistent visible generation | PASS |
| Route copied only halfway before exit; no current generation until complete, prior Stop stays inert, no endpoint URL in current route evidence | PASS |
| Missing optional route vs unreadable artifact (a directory at the file pathname), missing settings in existing profile, wrong reference | PASS |
| Rerun and rollback avoid mutation of old source or backup; v5 edits retained in retired generation; interrupted rollback reconciles; changed source cannot promote from stale backup | PASS |
| Observer rejects links, non-private dirs and oversized artifacts; external driver requires explicit trust, suppresses arbitrary stderr, and cannot claim success without real output | PASS |

Original 13/13 transaction checks still pass, plus 4/4 verifier/driver hardening checks.
The missing-driver control initially failed 10/10 as expected before the first model was introduced. Status labels alone never satisfy tests because
they also compare file content, identity, permissions, existence and promotion markers.
Every test reports actual file behavior of the model only. There is no guarantee of
power-cut persistence, arbitrary concurrent readers/writers, true OS I/O failures,
root/ACL preservation, protected credential migration, SQLite backup, installed upgrade,
native Rust implementation, or live reconnect. Windows/macOS and Linux native migration
are **NOT_RUN**. No additional mandatory release gate is introduced.
