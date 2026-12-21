# Phase 6: Linux approved-root read-only candidate

**Status:** x86_64 Linux fixture evidence only. Native workspace crate, not wired
to a running owner/file tool. No file-write/list/search API, launching programs,
provider activation, profile read, or network. Not a replacement for the v4 file
engine or a claim of feature parity.

The [`text` module](src/text.rs) is the single implementation of the reviewed
full/range UTF-8 projection over the same `ApprovedRoot` capability. The
[independent comparison fixtures](../../tests/reference/approved-read-text/README.md)
re-export the implementation and still compare seven full and eleven range
results against pinned v4.1.7 synthetic evidence. Native Linux x64 locked/offline
verification exercised 12 ordinary tests, one compile-fail doctest, three
explicitly opted-in synthetic metadata tests, nine text-fixture tests, and
four scoped read-composition tests (the last suite uses a private socketpair,
not a listener). None proves the production MCP adapter or Windows/macOS support.

## Proposed internal API and boundaries

- `ApprovedRoot::from_trusted_directory(OwnedFd)` takes ownership of an already vetted directory descriptor. Later production integration should obtain it from the trusted local root registry, with authorization for the current client/root/operation checked separately before obtaining the capability. Never expose the constructor, native descriptors, or an arbitrary OS path in MCP or IPC. A directory FD can survive rename/unlink; this is pinned-object, not current pathname identity or revocation.
- `root.read_bounded(relative: &str, limit: usize) -> Result<Vec<u8>, ReadError>` accepts one slash-separated, nonempty UTF-8 relative name and a limit of 0..=1 MiB. Rejects absolute names, empty/dot/parent components and NUL/backslash, bounds depth/length, returns stable path-free errors and no partial payload on overflow. On Linux, non-UTF-8 filenames are not covered by this candidate.
- The production caller should run this synchronous method off its event/UI loop with bounded in-flight worker slots, a queue with finite admission, a shared memory/output budget, and cancellation checks at admission and delivery. A 1 MiB read cap is not an aggregate memory cap. Apply external deadlines without claiming they interrupt a blocking kernel I/O immediately. Paginated/streaming response contracts, RPC encoding/amplification, authorization epoch revocation, visibility and audit history need separate integration and tests.

## Linux object checks

1. `openat2` resolves the supplied path once relative to the approved descriptor using `O_PATH` and `RESOLVE_BENEATH | NO_SYMLINKS | NO_MAGICLINKS | NO_XDEV`. No pathname canonicalize/re-open fallback. No content or device open has happened at this point.
2. `fstat` requires a regular file with a single link and size no larger than the requested cap. Special files never reach the read-open step. Directories and multiply linked file contents are not delivered.
3. Internally, the process obtains and pins `/proc/self/fd` under kernel procfs in a trusted Linux mount namespace. It opens the numeric entry for the still-owned, previously validated O_PATH descriptor, not another name from the requester. This deliberate procfd dereference is internal only (untrusted-input path resolution still forbids every link). It checks device/inode, regular-file type, link count and size again. No alternative `/dev/fd`, permission relaxing, or user-chosen proc root on failure.
4. Buffer at most the output cap with a fixed 8 KiB scratch buffer plus one sentinel byte **read**, never returned. The read guard is independent of either metadata check and returns `TooLarge` without partial bytes if more data is encountered after either stat.

This is a candidate for ordinary local filesystem roots selected by trusted host code. Do not admit procfs/sysfs, an untrusted FUSE provider, a remote mount, or arbitrary user-supplied namespace/roots as if they were ordinary local directories. Symlinks and mount transitions from an admitted root are refused. Same-link-count checks are not historical provenance, immutable contents, or revocation; there is no consistent snapshot for concurrent writes and no defense against a trusted host replacing its own mount-namespace policy. No claims for Windows reparse points, macOS, Linux ARM64, restricted/no-proc environments or older kernels; the implementation does not fall back when necessary operations are unsupported. The openat2 and procfd behaviors are documented in the Linux manuals [openat2(2)](https://man7.org/linux/man-pages/man2/openat2.2.html) and [proc_pid_fd(5)](https://man7.org/linux/man-pages/man5/proc_pid_fd.5.html).

## Provenance / verification

- Candidate code uses no unsafe Rust. Safe fs wrappers are from crates.io `rustix = 1.1.6` (only `fs` plus its default `std` feature), lockfile pins dependency source/versions/checksums. Used pre-existing crates.io index/cache; no download during this work. Independently hashed the 3 crate archives used by the Linux x64 build and matched all to Cargo.lock: `rustix 1.1.6`, `bitflags 2.13.2`, `linux-raw-sys 0.12.1`. rustix/linux-raw-sys package metadata declares Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT; bitflags declares MIT OR Apache-2.0. Other conditional entries in the lockfile are not evidence of OS support or used by this tested Linux build. No full supply-chain/advisory or distribution signoff claimed.
- PASS: `cargo check --locked --offline`, `cargo fmt --check`, `cargo clippy --locked --offline --all-targets -- -D warnings`, and 9 Rust tests. Host: Rust 1.100.1, Linux kernel 6.18.64 x86_64, overlayfs scratch. Tests use only owned synthetic directories: nested ordinary file and size boundary, missing/malformed paths, symlinks, FIFO, directory, hard links, ordinary file FD rejected as a root, pinned directory rename, zero/maximum bounds, deterministic growth after stat and sentinel/error mapping.
- NOT_RUN: privileged mount-crossing fixtures, device creation/open (the special-file test uses a FIFO), fork/namespace or continuous race stress tests, other OS/architecture/filesystems, MCP and v4 contract comparison, feature parity, app installation/release or runtime resource benchmarks. No canonical project modifications.

Reproduce from this standalone candidate with the trusted Rust toolchain and crates.io cache prepared, using owned scratch:

```sh
mkdir -p tmp
export TMPDIR="$PWD/tmp"
cargo fmt --check
cargo check --locked --offline
cargo test --locked --offline
cargo clippy --locked --offline --all-targets -- -D warnings
cargo tree --locked --offline --target x86_64-unknown-linux-gnu
```
