import { createHash } from 'node:crypto';
import { constants } from 'node:fs';
import type { FileHandle } from 'node:fs/promises';
import path from 'node:path';
import { z } from 'zod';
import { MAX_READ_BYTES } from '../fsops.js';
import { rawPromises as fs } from '../rawfs.js';
import { resolvePath } from '../sandbox.js';
import { adaptNewlines, preferredNewline } from '../text-match.js';
import { defaultMutationBase, effectiveRootsForCall, fail, guard, ok, type SurfaceRegistrar } from './kernel.js';
import { claimPatchPaths } from './patch-claims.js';
import { currentCall } from './call-context.js';
import { currentWorkspace } from '../workspace.js';

const tool = 'files_patch_v1';
const patchLimit = 32 * 1024;
const input = z.object({
  path: z.string().min(1).max(1024).describe('Relative to the approved workspace, e.g. src/main.ts.'),
  expected_sha256: z.string().regex(/^[a-fA-F0-9]{64}$/).describe('Raw file sha256 from the read header.'),
  patch: z.object({
    old_text: z.string().min(1).max(patchLimit).describe('One unique literal snippet, without displayed line numbers.'),
    new_text: z.string().max(patchLimit)
  }).strict()
}).strict();

const digest = (data: Buffer) => createHash('sha256').update(data).digest('hex');
const conflict = () => fail('PATCH_CONFLICT: the target changed or is busy. Read the file before editing again.');
const unsafe = () => fail('PATCH_REFUSED: use one existing unlinked UTF-8 text file up to 512 KiB in the approved workspace.');
const wellFormed = (s: string) => !/[\p{Cc}\p{Cs}]/u.test(s.replace(/[\t\n\r]/g, ''));

// Use a bounded positional read on the same descriptor that will receive the edit.
// Never create a missing file, truncate on open, or replace its permissions by rename.
async function snapshot(file: FileHandle): Promise<Buffer | null> {
  const stat = await file.stat();
  if (!stat.isFile() || stat.nlink !== 1 || stat.size > MAX_READ_BYTES) return null;
  const bytes = Buffer.alloc(stat.size + 1);
  let offset = 0;
  while (offset < bytes.length) {
    const read = await file.read(bytes, offset, bytes.length - offset, offset);
    if (!read.bytesRead) break;
    offset += read.bytesRead;
  }
  return offset === stat.size ? bytes.subarray(0, offset) : null;
}

async function write(file: FileHandle, data: Buffer) {
  const { bytesWritten } = await file.write(data, 0, data.length, 0);
  if (bytesWritten !== data.length) throw new Error('Incomplete write');
  await file.truncate(data.length);
  await file.sync();
}

// A failed positional write may leave a prefix of the new bytes over the original.
// Only restore a state consistent with this write, not unrelated external changes.
async function restore(file: FileHandle, before: Buffer, after: Buffer): Promise<boolean> {
  const current = await snapshot(file);
  if (!current) return false;
  if (current.equals(before)) return true;
  let prefix = 0;
  while (prefix < after.length && prefix < current.length && current[prefix] === after[prefix]) prefix++;
  if (current.length !== Math.max(prefix, before.length) || !current.subarray(prefix).equals(before.subarray(prefix))) {
    if (!current.equals(after)) return false;
  }
  await write(file, before);
  return (await snapshot(file))?.equals(before) === true;
}

export function registerWorkspaceEdit({ ctx, register }: SurfaceRegistrar): void {
  const grant = ctx.workspaceGrant;
  register(tool, {
    description: 'Replace one unique snippet in an existing UTF-8 text file (512 KiB max). Read first. Combined snippets up to 32 KiB. Re-read on conflict.',
    inputSchema: input,
    annotations: { readOnlyHint: false, destructiveHint: true, idempotentHint: false, openWorldHint: false }
  }, async args => guard(tool, async () => {
    const { path: relative, expected_sha256, patch: { old_text, new_text } } = args;
    if (!ctx.caps.edit || !ctx.caps.read || ctx.readOnly) return fail('TOOL_DISABLED: read and edit must both be enabled.');
    if (relative.trim() !== relative || /[:\\*?]/.test(relative) ||
        relative.split('/').some(part => !part || part === '.' || part === '..')) return unsafe();
    if (Buffer.byteLength(old_text) + Buffer.byteLength(new_text) > patchLimit || !wellFormed(old_text) || !wellFormed(new_text)) {
      return fail('PATCH_REFUSED: use valid text and at most 32 KiB of snippets.');
    }

    // The approved root, never a ChatGPT Desktop selection, owns relative edits.
    const roots = effectiveRootsForCall(ctx);
    const base = grant ? '/' + grant.root.name : (currentWorkspace()?.virtual ?? defaultMutationBase(roots));
    if (base === null) return fail('No folder is approved, so there is nowhere to apply the patch.');
    const { real } = await resolvePath(roots, relative, { base });
    if (grant && path.relative(real, path.join(grant.root.path, relative)) !== '') return unsafe();
    const release = claimPatchPaths([real]);
    if (!release) return conflict();
    let file: FileHandle | undefined;
    try {
      const entry = await fs.lstat(real, { bigint: true });
      if (!entry.isFile() || entry.nlink !== 1n || entry.ino === 0n || entry.size > MAX_READ_BYTES) return unsafe();
      file = await fs.open(real, constants.O_RDWR | (constants.O_NOFOLLOW ?? 0));
      const opened = await file.stat({ bigint: true });
      if (opened.dev !== entry.dev || opened.ino !== entry.ino) return conflict();
      const before = await snapshot(file);
      if (!before) return unsafe();
      if (digest(before) !== expected_sha256.toLowerCase()) return conflict();
      let text: string;
      try { text = new TextDecoder('utf-8', { fatal: true }).decode(before); }
      catch { return unsafe(); }
      if (!wellFormed(text)) return unsafe();
      const newline = preferredNewline(text);
      const needle = adaptNewlines(old_text, newline);
      const start = text.indexOf(needle);
      if (start < 0 || text.indexOf(needle, start + 1) !== -1) return fail('PATCH_MISMATCH: old_text must match exactly once.');
      const updated = text.slice(0, start) + adaptNewlines(new_text, newline) + text.slice(start + needle.length);
      const bom = before[0] === 0xef && before[1] === 0xbb && before[2] === 0xbf;
      const after = Buffer.from((bom ? '\ufeff' : '') + updated);
      if (after.equals(before) || after.length > MAX_READ_BYTES) return fail('PATCH_REFUSED: no change or result larger than 512 KiB.');

      const target = await resolvePath(roots, relative, { base });
      if (target.real !== real) return conflict();
      if (grant) {
        try { await grant.requireTool(tool); }
        catch { return fail('TOOL_DISABLED: workspace or permission is no longer available.'); }
      } else if (!ctx.caps.edit || !ctx.caps.read || ctx.readOnly) {
        return fail('TOOL_DISABLED: workspace or permission is no longer available.');
      }
      // The grant refresh itself awaits filesystem checks. An editor can save
      // during that wait even with our in-process patch claim. Compare bytes
      // afterwards and recheck live revocations synchronously at write dispatch.
      if (!(await snapshot(file))?.equals(before)) return conflict();
      const current = await fs.lstat(real, { bigint: true }).catch(() => null);
      if (!current || current.dev !== entry.dev || current.ino !== entry.ino || current.nlink !== 1n ||
          current.ctimeNs !== entry.ctimeNs || current.mtimeNs !== entry.mtimeNs) return conflict();
      if (grant) {
        try { grant.assertStillEnabled(tool); }
        catch { return fail('TOOL_DISABLED: workspace or permission is no longer available.'); }
      } else if (!ctx.caps.edit || !ctx.caps.read || ctx.readOnly) {
        return fail('TOOL_DISABLED: workspace or permission is no longer available.');
      }
      const receipt = currentCall()?.deviceActivity;
      receipt?.workStarted();
      try {
        await write(file, after);
      } catch {
        const recovered = await restore(file, before, after).catch(() => false);
        return fail(recovered ? 'PATCH_FAILED: original content verified.' : 'PATCH_FAILED: inspect the file and local backup before retrying.');
      }
      // An editor may have atomically replaced the pathname while this descriptor
      // remained open. Do not acknowledge or restore over somebody else's save.
      const verified = await snapshot(file).catch(() => null);
      const final = await fs.lstat(real, { bigint: true }).catch(() => null);
      if (!verified?.equals(after) || !final || final.dev !== opened.dev || final.ino !== opened.ino || final.nlink !== 1n) {
        return fail('PATCH_UNCONFIRMED: read the file before trying again.');
      }
      receipt?.confirmWrites(1);
      const result = { status: 'updated', path: relative, sha256: digest(after) };
      return { ...ok(JSON.stringify(result)), structuredContent: result };
    } finally {
      try { await file?.close(); } finally { release(); }
    }
  }));
}
