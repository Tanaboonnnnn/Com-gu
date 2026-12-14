/** Structural layout guarantees for the extension-free desktop window. */

import { promises as fs } from 'node:fs';
import path from 'node:path';
import { JSDOM } from 'jsdom';
import { beforeAll, describe, expect, it } from 'vitest';

let document: Document;
let css = '';

beforeAll(async () => {
  const [html, styles] = await Promise.all([
    fs.readFile(path.join(process.cwd(), 'src', 'renderer', 'index.html'), 'utf8'),
    fs.readFile(path.join(process.cwd(), 'src', 'renderer', 'styles.css'), 'utf8'),
  ]);
  document = new JSDOM(html).window.document;
  css = styles;
});

/** The declarations of one selector, whitespace-normalised. */
function rule(selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const match = new RegExp(`(?:^|\\n)${escaped}\\s*\\{([^}]*)\\}`).exec(css);
  return match ? match[1]!.replace(/\s+/g, ' ').trim() : '';
}

describe('extension-free navigation', () => {
  it('keeps the command sandbox in Setup without any retired activity controls', () => {
    const setup = document.querySelector('[data-panel="setup"]')!;
    expect(setup.querySelector('#commandSandboxState')).not.toBeNull();
    expect(rule('.command-sandbox .setting-text em')).toContain('white-space: normal');
    expect(setup.querySelector('#commandSandboxPrepare')).not.toBeNull();
    for (const id of [
      'chatTitle', 'chatSettingsBtn', 'chatView', 'resumeBtn', 'compactBtn', 'cancelCompact',
      'goalKey', 'goalModel', 'runPrimaryRoot', 'runSharedRoots', 'runWorkspace', 'homeMaEnabled'
    ]) {
      expect(document.getElementById(id), 'retired #' + id).toBeNull();
    }
    expect(document.querySelector('[data-panel="chat"], [data-tab="chat"]')).toBeNull();
  });

  it('does not expose the retired chat-bound workspace selection controls', () => {
    for (const id of [
      'chatWorkspaceFallback',
      'pendingWorkspaceChat',
      'pendingWorkspacePrimary',
      'pendingWorkspaceShared',
      'pendingWorkspaceSave'
    ]) {
      expect(document.getElementById(id), `retired #${id} must stay absent`).toBeNull();
    }
  });
});

describe('the window as a whole', () => {
  it('orders update, language, theme, status and power in the header', () => {
    const version = document.getElementById('versionBtn');
    const locale = document.querySelector('.locale-picker');
    const theme = document.getElementById('themeBtn');
    const live = document.getElementById('live');
    const power = document.getElementById('connectBtn');
    expect(version).not.toBeNull();
    expect(locale).not.toBeNull();
    expect(theme).not.toBeNull();
    expect(live).not.toBeNull();
    expect(power).not.toBeNull();
    expect(version!.nextElementSibling).toBe(locale);
    expect(locale!.nextElementSibling).toBe(theme);
    expect(theme!.nextElementSibling).toBe(live);
    expect(live!.nextElementSibling).toBe(power);
  });

  it('has an initially hidden update confirmation panel with an explicit install action', () => {
    const panel = document.getElementById('updatePanel');
    expect(panel).not.toBeNull();
    expect(panel!.hasAttribute('hidden')).toBe(true);
    expect(panel!.querySelector('#updateInstall')).not.toBeNull();
    expect(panel!.querySelector('#updateCancel')).not.toBeNull();
  });

  it('keeps the Home activity strip shorter than the three setup/status cards', () => {
    expect(rule("[data-panel='home']")).toContain('grid-template-rows: 300px minmax(0, 1fr)');
  });

  /**
   * Two panels each had a `#agentFilter`. `getElementById` only ever returns the first, so
   * the Activity panel's filter was unreachable and two modules bound handlers to the same
   * node. Ids are the app's only wiring between markup and script; duplicates are a bug.
   */
  it('has no duplicate element ids', () => {
    const seen = new Map<string, number>();
    for (const node of document.querySelectorAll('[id]')) {
      seen.set(node.id, (seen.get(node.id) ?? 0) + 1);
    }
    const duplicates = [...seen].filter(([, count]) => count > 1).map(([id]) => id);
    expect(duplicates).toEqual([]);
  });

  it('never scrolls sideways', () => {
    expect(css).not.toMatch(/overflow-x:\s*(auto|scroll)/);
    expect(css).not.toMatch(/overflow:\s*(auto|scroll)\s+/);
    // The one scrolling surface in the app is vertical only.
    expect(rule('.scroll')).toContain('overflow: hidden auto');
  });

  it('keeps setup and settings vertically reachable when the window is short', () => {
    // The page itself stays fixed so header/nav remain put; long forms own the vertical scroll.
    expect(rule("[data-panel='setup'].is-active")).toContain('overflow: hidden auto');
  });
});
