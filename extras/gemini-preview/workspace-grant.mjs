import { realpath, stat } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import path from 'node:path';

const supported = ['read', 'view_image', 'find', 'apply_patch', 'files_patch_v1', 'exec_command', 'write_stdin'];
const denied = () => new Error('Gemini workspace or tool is not approved');

function selectedRoot(state, selection) {
  if (typeof selection !== 'string' || !selection || !Array.isArray(state?.roots)) throw denied();
  const matches = state.roots.filter(root => root?.name === selection);
  const root = matches[0];
  if (matches.length !== 1 || root.enabled === false ||
      typeof root.path !== 'string' || !path.isAbsolute(root.path)) throw denied();
  return root.path;
}

function permissions(state) {
  const allowed = Array.isArray(state?.allowedTools) ? state.allowedTools : [];
  return supported.filter(name => allowed.includes(name));
}

async function directoryIdentity(location) {
  try {
    const canonical = await realpath(location);
    const info = await stat(canonical, { bigint: true });
    if (!info.isDirectory() || info.ino === 0n) throw denied();
    if (await realpath(location) !== canonical) throw denied();
    return { canonical, id: [info.dev, info.ino, info.birthtimeNs] };
  } catch {
    throw denied();
  }
}

// Only local trusted UI can create a grant. getState must report current app-approved
// roots and effective tool permissions, not any values supplied by an MCP client.
export async function approveWorkspace({ selection, getState }) {
  const before = getState();
  const configured = selectedRoot(before, selection);
  const initial = await directoryIdentity(configured);
  const after = getState();
  if (selectedRoot(after, selection) !== configured) throw denied();
  const allowedAtApproval = permissions(before).filter(name => permissions(after).includes(name));
  const root = Object.freeze({ name: selection, path: initial.canonical });
  let invalidated = false;

  function enabledNow() {
    try {
      const live = getState();
      if (invalidated || selectedRoot(live, selection) !== configured) throw denied();
      const liveTools = permissions(live);
      return allowedAtApproval.filter(name => liveTools.includes(name));
    } catch {
      invalidated = true;
      throw denied();
    }
  }

  async function currentTools() {
    if (invalidated) throw denied();
    try {
      if (selectedRoot(getState(), selection) !== configured) throw denied();
      const current = await directoryIdentity(configured);
      if (current.canonical !== initial.canonical ||
          current.id.some((value, index) => value !== initial.id[index])) throw denied();
      return enabledNow();
    } catch {
      invalidated = true;
      throw denied();
    }
  }

  return Object.freeze({
    root,
    configuredPath: configured,
    storageKey: createHash('sha256').update(JSON.stringify([selection, initial.canonical, ...initial.id.map(String)])).digest('hex'),
    async allowedTools() {
      try { return await currentTools(); }
      catch { return []; }
    },
    async requireTool(name) {
      if (!(await currentTools()).includes(name)) throw denied();
      return root;
    },
    async requireWorkspace() {
      await currentTools();
      return root;
    },
    // Additional synchronous revocation check after bounded descriptor I/O.
    // Never substitutes for requireTool's directory-identity validation.
    assertStillEnabled(name) {
      if (!enabledNow().includes(name)) throw denied();
    },
    invalidate() { invalidated = true; }
  });
}
