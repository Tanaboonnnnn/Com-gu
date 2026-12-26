import type { Root } from './types.js';

/**
 * A legacy route is itself the single explicit selection. Never treat every old
 * GPT folder as a Gemini grant. New roots always get an explicit provider mode.
 *
 * Gemini has one unified capability tier: any enabled Gemini folder gets the full
 * Gemini tool set (read/find/patch plus separately consented project tasks and
 * window-scoped computer use), bounded by host permissions. A stored legacy
 * `read` value migrates to `edit` and never creates a read-only Gemini profile.
 */
export function geminiMode(root: Root, selectedRoot?: string): 'off' | 'edit' {
  if (root.gemini !== undefined) return root.gemini === 'off' ? 'off' : 'edit';
  return root.name === selectedRoot && root.enabled !== false ? 'edit' : 'off';
}

/** Keep the primary first; stable additional ordering preserves connection identity. */
export function geminiRoots(roots: readonly Root[], selectedRoot: string): Root[] {
  if (new Set(roots.map(r => r.name)).size !== roots.length) return [];
  const primary = roots.find(root => root.name === selectedRoot);
  if (!primary || geminiMode(primary, selectedRoot) === 'off') return [];
  const others = roots.filter(r => r !== primary && geminiMode(r, selectedRoot) !== 'off')
    .sort((a, b) => a.name < b.name ? -1 : a.name > b.name ? 1 : 0);
  return [primary, ...others];
}
