# Nonsecret Linux snapshot candidate; disposable fixtures only

**Standalone reference fixture; not part of ComGu or its installer.** One fixed-size synthetic v5 generation under one
held directory descriptor. No legacy scan, ProfileLease implementation change,
SQLite, external endpoint, credentials, or product job replay.

## Boundary

Only direct, same-owner mode 0700 fixture directories of the form
`snap-<pid>-<nonce>` beneath this build's `fixture-cases/`, with the exact
expected private synthetic marker, are accepted. The executable takes a
nonblocking kernel flock on the opened directory descriptor after shape/owner
checks. It uses that **same descriptor** for fixed-leaf metadata, read, stage,
atomic publication, and directory fsync. This is a cooperative **fixture-only**
ownership contract, not the product `ProfileLease` or a defense against
hostile same-account directory changes. The product lease intentionally
does not expose a directory capability; no second product path or symlink/FD
workaround is used.

Schema is exactly 32 bytes, all data invented and inert:

| Bytes | Field |
|---|---|
| 0..8 | Magic `CGSNAP01` |
| 8..10 | Big-endian unsigned schema revision 1 |
| 10..12 | Big-endian unsigned declared byte length 32 |
| 12..20 | Big-endian nonzero generation (u64) |
| 20..28 | Big-endian fixture counter 0–1,000,000 |
| 28 | Inert variant label 0 or 1 |
| 29..32 | Reserved, zero |

Reads use non-follow, owner/private single-link regular file validation and
a one-extra-byte read cap. Invalid format/version/size is not absence. A write
requires explicitly `Absent` for the first generation, or the exact current
generation for an update. The fixed stage is created exclusively and private,
written in full and synced. The prior witnessed generation/inode is rechecked
before publishing. First publication uses `RENAME_NOREPLACE`; owned exact-value
update replaces inside the same directory FD. After rename, the visible target
must be the staged inode and exact new snapshot. Only a successful directory
fsync yields `committed:<generation>`. Publish/persistence uncertainty instead
yields `durability-unconfirmed:<proposed-generation>`, not success or permission
to replay. Reopen reconciles what is visible; rereading old bytes is not itself
proof that an earlier operation never happened. Abandoned stage files are
never promoted, removed, or overwritten by this candidate.

## Verify

From this directory on the qualified disposable Linux environment, with pinned
rustix 1.1.6 and its lockfile dependencies already cached:

```sh
cargo fmt --check
cargo test --locked --offline
cargo clippy --locked --offline --all-targets -- -D warnings
```

Debian Linux x86-64, overlayfs fixture filesystem, Rust/Cargo 1.100.1.
RED: exact schema/CAS test failed against stub exit 79. GREEN: 8 integration
tests, formatting and strict clippy. The deterministic parent harness waits
for a flushed barrier, verifies the child still owns the same fixture through
a rejected second acquire, and then terminates **only** the process it spawned.
It independently reopens and reads through a fresh process:

- After staged file sync but before rename: complete G1 (or absence for first
  create), no recovery or implicit promotion of the staged G2.
- After rename before directory fsync: complete G2 observable on the same
  still-mounted kernel after child termination; no mixed state or duplicate
  generation on stale expected-generation retry.
- After directory fsync before reply: complete G2 on reopen; no duplicate
  write from resend with the original expected generation.
- Missing successful directory fsync injected explicitly: `Unconfirmed`
  returned even though G2 is visible. This is not an actual storage-device error.
- Wrong version, oversize data, absent/wrong fixture marker, repeated create,
  and stale generation are refused without overwriting input.
  
This is process interruption on the same live mount, **not** a power-cut,
ENOSPC, filesystem cache durability, hostile writer, signed installer, actual
state import, or cross-platform qualification. Product wiring/ownership,
adoption and power-loss recovery remain **NOT_RUN**. No release gate changed.
