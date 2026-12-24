# Phase 6: public File engine adapter over approved roots

**Status:** native workspace crate, cross-platform library adapter. It is not
wired to a Core MCP tool, authenticated IPC, CLI or live profile yet. It does
not open a listener, discover profiles, launch processes or contact a network.

The adapter exposes the v4 file operations over a host-owned approved-root
authority:

- `read` — bounded UTF-8 text with inclusive 1-based line ranges and metadata
  (`file_bytes`, `charged_text_bytes`, `first_line`, `last_line`, `total_lines`,
  `has_more`, `modified_ms`, `created_ms`).
- `read_bytes` — bounded raw bytes for one single-link regular file (1..=16 MiB
  caller budget, enforced on the opened handle), with the same resolution,
  root recheck and path-free errors as `read`. Used by the image and patch
  engines, which need the exact bytes rather than the UTF-8 text projection.
- `resolve_path` — resolve one virtual or native spelling to its virtual path
  and report presence and kind without reading or mutating, for callers that
  must validate missing targets (patch add/move destinations) through the same
  authority and sandbox rules.
- `metadata` — kind, byte size and timestamps for one path.
- `list` — one-level or recursive directory listing, directories first then
  names, bounded entries and scan budget.
- `search` — literal name or content search with include glob, folder excludes,
  case sensitivity, result limit and stop reason. Regex search is refused
  explicitly.
- `write` — overwrite an existing single-link regular UTF-8 text file,
  preserving one leading UTF-8 BOM, with a bounded read-back verification and
  best-effort restore on failure.
- `create` — create a new file (and missing parent directories) with
  create-new semantics; never overwrites.
- `rename` — rename an entry within its current directory.
- `move_path` — move/rename an entry to another path (same or another approved
  root on the same volume), creating missing destination parents.
- `delete` — delete a single-link regular file or an empty directory.

## Approved-root authority

`ApprovedRoots` is the host-side registry. `add_root(alias, folder)` validates
the lowercase alias (`[a-z0-9._-]`, 1..=32 bytes, not reserved `skills`),
canonicalizes the folder, rejects relative, UNC, non-directory, filesystem-root
and overlapping folders, and records a root identity (device/inode on Unix,
creation time on Windows). Requests never supply a root path.

`RootAuthority::snapshot()` returns the currently enabled roots. Disabling or
removing a root removes it from the next snapshot, so an OFF root disappears
immediately. Every operation takes a snapshot at admission and a fresh snapshot
before delivery; mutations also re-resolve the target and compare the canonical
physical path and file stamp immediately before writing, renaming, moving or
deleting. A root whose path was replaced by a link or a different directory is
refused with `RootUnavailable`.

## Virtual and native path parity

Virtual paths (`/project/src/main.ts`) and native absolute paths inside an
approved root (`C:\work\project\src\main.ts`, `/home/me/project/src/main.ts`)
converge on the same canonical target and the same authorization checks. Native
paths are mapped lexically to the virtual spelling only after segment
validation; they never bypass containment. Alias lookup is ASCII
case-insensitive and results use the configured alias spelling.

Resolution follows v4 `sandbox.ts`: validate segments before normalization,
canonicalize the deepest existing ancestor, require the canonical existing part
and final target to stay inside the canonical root, and reject links that
escape. In-root links resolve to their canonical target (the returned virtual
path is the target's path). Missing targets are validated through their deepest
existing ancestor, so a create under an escaping link is refused before any
directory or file is created.

Path segments reject empty/`.`/`..`, NUL, control characters, separators, glob
characters (`*`, `?`), overlong components and paths, and on Windows `:`,
`<>"|`, trailing dot/space and reserved device names. The engine does not expand
globs; callers expand globs before calling it. Relative paths are refused.

## Bounds and refusals

- Read: default 256 KiB, maximum 512 KiB for raw input, charged decoded
  selection and numbered output. No partial page, offset guessing or streaming
  beyond the cap. UTF-8 only; one leading BOM is stripped; a second BOM,
  invalid UTF-8, control bytes other than `\n`/`\r`/`\t`, and known image
  extensions are refused. The formatter matches `comgu-approved-read::text`
  exactly (seven full and eleven range fixtures, three legacy-limit refusals).
- Read bytes: caller budget 1..=16 MiB (`MAX_READ_BYTES`); the file's metadata
  size and the bytes read from the opened handle are both checked against the
  budget, and the buffer grows with the file instead of reserving the ceiling.
- Write/create: 16 MiB content cap; existing file for `write` must be at most
  16 MiB. Content rejects control characters other than `\t`/`\n`/`\r` and
  U+FEFF.
- List: default 200 entries, maximum 1,000, scan cap 10,000, recursion depth 64.
  Non-UTF-8 names are skipped and mark the listing truncated.
- Search: 1..=1,000-byte non-whitespace query, 50 default / 500 maximum results,
  40,000 files, 10,000 directories, 2 MiB content file cap, 300-character hit
  text, 10-second budget. Binary files are skipped; UTF-8 and UTF-16 with BOM
  are decoded for content search.
- Errors are path-free with respect to physical roots: messages name only
  virtual aliases/paths or static reasons. Result `Debug` output redacts content
  and names.

## Deliberate differences from v4

- No glob expansion, image/binary decoding, batch edits, `apply_patch` hunks,
  streaming beyond the read cap, or regex content search in this crate; image
  decoding and patch hunks live in `comgu-image` and `comgu-patch` over
  `read_bytes` / `resolve_path`, and each unsupported shape here is refused
  rather than silently broadened.
- The read/write text subset is UTF-8 (with one optional UTF-8 BOM). UTF-16
  files are refused for read/write; content search still decodes UTF-16 BOMs.
- The single-link regular-file check is enforced on Unix. Stable Rust does not
  expose a Windows link count without unsafe platform calls, so Windows relies
  on canonical containment and regular-file checks.
- Directory listing order is deterministic (directories first, then UTF-8 byte
  order) rather than locale collation.
- Mutations address the canonical target of an in-root link, matching v4
  `resolvePath`; deleting through an in-root link deletes the target.
- `create` and `move_path` create missing parent directories inside the root;
  `write` requires an existing file.

## Verification

Local Windows x64 (gnu toolchain, build output on `D:`):

```sh
export PATH="/c/Users/teant/mingw64/bin:$PATH"
export CARGO_TARGET_DIR="D:/comgu_v5/.capy-build/COMG-15"
export COMGU_TEST_TMP="D:/comgu_v5/.capy-build/COMG-15/test-tmp"
cargo +1.97.1-x86_64-pc-windows-gnu fmt --manifest-path native/Cargo.toml --all -- --check
cargo +1.97.1-x86_64-pc-windows-gnu test --manifest-path native/Cargo.toml --locked --workspace
cargo +1.97.1-x86_64-pc-windows-gnu clippy --manifest-path native/Cargo.toml --locked --workspace --all-targets -- -D warnings
```

On Linux the fixture suite also compares every full/range row against
`comgu-approved-read::text::BoundTextRoot` directly. Windows file symlink
creation needs a privilege the test device lacks; directory junctions are
created through PowerShell and cover reparse handling there. macOS, live
MCP/IPC wiring, real profiles and performance budgets remain **NOT_RUN**.
