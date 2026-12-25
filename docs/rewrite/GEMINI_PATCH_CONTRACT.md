# Gemini files_patch_v1: v4 contract and native dispatch boundary

Status: **candidate planner and Windows held-endpoint qualification only; not registered in production**.
Reference: v4.1.7, commit `11bcbf23d30b2332483e78bbcd29b3be6cebdbb6`,
`src/main/mcp/workspace-edit.ts`, `src/main/text-match.ts`,
`src/main/mcp/patch-claims.ts`, `src/main/gemini-connection.ts`.

The v4 command accepts a strict object: `path` (relative, 1–1024 UTF-16
units), `expected_sha256` (64 hexadecimal characters, case-insensitive),
and `patch:{old_text,new_text}`. The combined snippet UTF-8 byte budget
is 32 KiB. The source and resulting file may be at most 512 KiB. The
selected folder must be edit-granted, both host read and edit must be
live, and read-only mode must be off. Multiple folders require the outer
`workspace` selector and never share one file authority. The command
never creates, deletes, renames, uses wildcards or runs a shell. It
adapts snippet line endings to the target's predominant newline, requires
one **literal, unique** match (including overlapping matches), preserves
the UTF-8 BOM and untouched bytes, and refuses unchanged output. UTF-16
text is readable by the separate Gemini read tool but not editable through
this v4 command. A successful verified update returns one identical JSON
text and structured result: `{"status":"updated","path":relative,"sha256":raw_after_digest}`.

## Why the ordinary native write is not a suitable adapter

`comgu-files/src/engine.rs::write` opens for write after separate
metadata and read operations, does not take the client's expected digest
at write dispatch, and unconditionally attempts an original-byte restore
by reopening the target path after an error. Its non-Unix
`is_single_link` returns true instead of obtaining the OS link count.
Delegating to that API or the V4A `apply_patch` cannot reproduce the
v4 same-handle capability, conflict and conditional recovery contract.
The new planner never calls either. No MCP registration should happen
merely because the pure contract unit suite passes.

## Additional integration before enabling

- Bind the OAuth pairing to the exact workspace grant + edit-generation
  ceiling. Increment the persisted binding version and rotate on relevant
  folder and host read/edit/read-only changes. No raw-token fallback.
- Derive the grant only from trusted host state, require explicit folder
  selector, and hold the exact locally approved root identity. Revalidate live
  permission and identity during admission and immediately before dispatch.
- Use one common process mutation claim for the same file across Gemini and
  ChatGPT (v4 shares `claimPatchPaths`); do not mistake an advisory
  lock for universal OS write exclusion.
- Use a checked descriptor-based primitive: no symlink/reparse/mount
  traversal, single-link regular file, bounded read and exact file identity;
  preserve same descriptor through compare, positional write, truncate,
  sync and readback. Re-pin lexical target to verify final identity, not to
  reopen it for writes.
- On an ambiguous failure, do not retry. Restore only on positively
  attributable unchanged original/partial state, using the still-owned
  descriptor. If unable to prove this, report inspect-before-retry. Never
  overwrite somebody else's editor save.
- Expose the v4 description/schema/annotations and exact per-folder
  edit eligibility in discovery, without advertising unavailable tools.
  Record actual confirmed writes/uncertain failures in Activity.
- Windows needs a reviewed safe native root-relative/no-reparse open,
  volume/file identifier and true link-count checks, descriptor I/O and
  appropriate write sharing/locking. Existing Windows owner ACL utilities
  and ordinary write do not provide that contract. Windows support stays
  NOT_RUN/blocked until implemented and tested on GitHub CI.
- Linux support must independently qualify the guarded handle path and
  rollback behavior on its actual filesystem/kernel, including concurrent
  claims, changed grant/identity, malformed input and failure recovery.
  A Linux-only candidate is not Windows or live Gemini integration evidence.

## Hosted Windows endpoint candidate

The Windows held native opener retains verified no-delete-share directory
ancestry and opens the identical ordinary single-link NTFS file by native ID.
The private Windows unit fixture uses the actual held editor, existing
OAuth gateway, scoped MCP descriptor and exact grant-bound raw route.
It requires the real native editor to qualify; on failure it fails the
fixture rather than claiming a read-only result is a write pass. The
fixture uses a uniquely owned temporary profile with a fixture-only lock,
not a claimed production Windows ProfileLease. Same-process mutation
claim covers the test Gemini edit, ordinary ChatGPT V4A patch transaction
and trusted Settings::edit save. Actual hosted Windows endpoint execution
and independent integration review remain required before any activation.
No Linux mutation primitive or endpoint is enabled here; ordinary Linux
open handles cannot prevent an uncooperative external rename.
