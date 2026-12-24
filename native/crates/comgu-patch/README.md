# comgu-patch: Codex V4A `apply_patch` engine over approved roots

**Status:** native workspace crate, library only. It implements the patch
engine behind the Core `apply_patch` tool and is wired into
`comgu-core-backend`. It opens no listener, reads no profile and performs no
network I/O. Shell interception of `apply_patch` inside `exec_command` is out
of scope for this crate.

## What it does

`apply_patch(engine, patch, capabilities)` ports the v4.1.7
`src/main/codex/apply-patch/*` implementation and the tool-layer gates from
`src/main/mcp/tools-core.ts`:

- **Parser** (`parser.rs`, `hunk.rs`): the streaming V4A parser with lenient
  boundaries (heredoc wrapper), optional `*** Environment ID:` preamble,
  `Add File`, `Delete File`, `Update File`, `*** Move to:`, `@@` context
  anchors and `*** End of File`. Error strings and line numbers match the v4
  parser.
- **Matcher** (`seek.rs`, `update.rs`, `text_file.rs`): exact, rstrip, trim and
  Unicode-punctuation-normalized line matching; `normalize_to_lf` and
  `preserve_line_endings` update modes; EOF insertion; repeated update hunks
  for one path; delete-then-add rewrites.
- **Runtime** (`runtime.rs`): resolves every spelled path through
  `comgu_files::FileEngine` (virtual `/alias/...`, native absolute paths inside
  an approved root, or relative paths against the single approved root), runs a
  dry-run verification against a simulated pending state before any write, then
  applies hunks sequentially with `read_bytes`, `write`, `create`, `delete` and
  `move_path`. A pure move (destination missing, content unchanged) uses the
  engine's atomic `move_path`; a move that rewrites content or replaces an
  existing destination writes the destination and removes the source, restoring
  the destination if source removal fails.
- **Result text**: parse, capability, path and verification refusals return the
  v4 plain error text (`apply_patch verification failed: ...`,
  `TOOL_DISABLED: ...`, friendly path-free messages). Execution results use the
  v4 exec-style shape (`Exit code: 0|1`, `Wall time: N seconds`, `Output:`,
  `Success. Updated the following files:` with `A`/`M`/`D` virtual paths) with
  the v4 token-budget middle truncation.

## Capability checks

Per-hunk syntax checks (before any filesystem access):

| Hunk | Required capability | Refusal |
| --- | --- | --- |
| `Add File` | `create` | `TOOL_DISABLED: this patch adds a file but Create files and folders is disabled.` |
| `Delete File` | `delete_file` | `TOOL_DISABLED: this patch deletes a file but Delete files is disabled.` |
| `Update File` content change | `edit` | `TOOL_DISABLED: this patch updates a file but Edit files is disabled.` |
| `Update File` with `Move to` | `move_file` | `TOOL_DISABLED: this patch moves a file but Move / rename is disabled.` |

Effect checks after path resolution:

- `Add File` replacing an existing path requires `edit`:
  `TOOL_DISABLED: this patch replaces an existing file but Edit files is disabled.`
- `Move to` replacing an existing destination requires `edit`:
  `TOOL_DISABLED: this patch replaces an existing move destination but Edit files is disabled.`

A move-only patch (context-only chunks) with `edit` off uses
`preserve_line_endings`, so a CRLF file is not rewritten under Move alone.
With every mutation capability off the engine returns the v4 all-off refusal;
the MCP server's live guard answers first in the wired Core.

## Sandbox resolution and bounds

- Every path is resolved through `FileEngine::resolve_path`; the engine's
  segment, containment, symlink-escape and root-identity checks are reused, not
  duplicated. `..` traversal, glob characters, unknown roots and native paths
  outside approved roots are refused path-free.
- Relative paths resolve against the single enabled approved root; multiple
  enabled roots refuse with `WORKSPACE_SCOPE_REQUIRED: multiple folders are
  enabled. Supply an absolute workdir or absolute patch paths.`; no approved
  root refuses with `No folder is approved, so there is nowhere to apply the patch.`
- Patch text is bounded at 8 MiB (`MAX_PATCH_BYTES`, matching the MCP server
  body limit); patch source files are bounded at 16 MiB
  (`MAX_PATCH_SOURCE_BYTES`, matching the File engine write cap).
- Errors and summaries name only virtual paths or static reasons; the physical
  approved-root path never appears.

## Deliberate differences from v4

- **No rollback snapshots across runtime failures.** Deterministic failures
  (missing target, stale context, directory target, oversized file, same-file
  move) are caught by the dry-run verifier before any write. A runtime failure
  after verification (for example an OS permission error on a later hunk) can
  leave earlier hunks applied; the failing move restores its destination when
  source removal fails. v4's 64 MiB rollback snapshot layer is not ported.
- **Summary paths are virtual.** v4 prints the patch spelling and rewrites
  native paths to virtual ones; this engine always prints the resolved virtual
  path, which is path-free for every input spelling.
- **Pure moves use `move_path`.** v4 always writes the destination and removes
  the source; this engine uses the engine's atomic rename when the destination
  is missing and the content is unchanged.
- **UTF-8 text subset.** Patch sources must be valid UTF-8 (one leading BOM is
  stripped); control characters other than `\n`/`\r`/`\t` are refused by the
  File engine's write validation.
- **No shell interception.** `exec_command` interception of `apply_patch` is
  out of scope for this lane.

## Verification

Local Windows x64 (gnu toolchain, build output and test temp on `D:`):

```sh
export PATH="/c/Users/teant/mingw64/bin:$PATH"
export CARGO_TARGET_DIR="D:/comgu_v5/.capy-build/COMG-23"
export COMGU_TEST_TMP="D:/comgu_v5/.capy-build/COMG-23/test-tmp"
cargo +1.97.1-x86_64-pc-windows-gnu fmt --manifest-path native/Cargo.toml --all -- --check
cargo +1.97.1-x86_64-pc-windows-gnu test --manifest-path native/Cargo.toml --locked -p comgu-patch
cargo +1.97.1-x86_64-pc-windows-gnu clippy --manifest-path native/Cargo.toml --locked -p comgu-patch --all-targets -- -D warnings
```

`tests/parity.rs` covers parser acceptance (environment ID, heredoc, malformed,
empty update), add/update/delete/move hunks on a temp approved root, relative
path resolution and multi-root refusal, every capability refusal, traversal and
outside-root refusals with no physical leak, fuzzy Unicode punctuation,
preserve-line-endings move-only behavior, EOF insertion, repeated update hunks,
delete-then-add rewrites, stale/removed-target verification failures, same-file
move refusal, preflight directory-target refusal, malformed/empty/oversized
patches.

## NOT_RUN

- macOS/Linux local runs (the hosted native probe runs the workspace tests on
  Linux x64, Windows x64 and macOS arm64).
- Live Core/profile startup and real connector patch delivery.
- Shell interception of `apply_patch` inside `exec_command`.
