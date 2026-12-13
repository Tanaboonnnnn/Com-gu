// Claim all canonical targets synchronously, across both in-process MCP clients.
// This does not lock the user's editor, arbitrary shell commands or other processes.
const active = new Set<string>();

export function claimPatchPaths(paths: Iterable<string>): (() => void) | null {
  const targets = [...paths].map(real =>
    process.platform === 'win32' || process.platform === 'darwin' ? real.toLowerCase() : real
  );
  if (targets.some(target => active.has(target))) return null;
  for (const target of targets) active.add(target);
  return () => { for (const target of targets) active.delete(target); };
}
