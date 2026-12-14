import { existsSync, readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { assertLeanChunk } from '../scripts/lean-runtime-boundary.mjs';
import { runtimeProfile } from '../src/main/runtime/profile.js';
import { defaultConfig } from '../src/main/config.js';
import { browserExtensionRequired } from '../src/shared/types.js';

const text = (file: string) => readFileSync(file, 'utf8');

describe('extension-free desktop delivery', () => {
  it('does not package a browser extension, regenerate its icons, or publish a separate archive', () => {
    expect(existsSync('extension/manifest.json')).toBe(false);
    expect(text('electron-builder.yml')).not.toMatch(/(?:from|to): extension/);
    expect(text('scripts/make-icon.mjs')).not.toContain("'extension'");
    for (const file of ['.github/workflows/release.yml', '.github/workflows/publish.yml']) {
      expect(text(file)).not.toMatch(/ComGu-Extension\.zip|extension\/manifest\.json/);
    }
    expect(text('scripts/smoke-packaged-runtime.mjs')).toContain("existsSync(path.join(resourcesDir, 'extension'))");
  });
  it('does not restore, prune or mirror legacy history, open bridge ports or offer recovery backdoors', () => {
    const runtime = ['src/main/index.ts', 'src/main/ipc.ts', 'src/main/recovery.ts'].map(text).join('\n');
    expect(runtime).not.toMatch(/['"]\.\/bridge\.js['"]|\bstartBridge\(|extensionDir\(|initSessionStore\(|pruneSessions\(|restoreRequestCorrelations\(|restoreSwarm\(/);
    const renderer = ['src/preload/index.ts', 'src/renderer/index.html', 'src/renderer/main.ts'].map(text).join('\n');
    expect(renderer).not.toMatch(/['"](?:bridge:|sessions:|swarm:|goal:|handoff:)|bridgeDownload|data-tab="chat"/);
  });
  it('keeps an old opt-in from switching the recorder, bridge, workers or Goal on', () => {
    const config = defaultConfig();
    config.sessions.record = true;
    config.multiAgent.enabled = true;
    config.goal.enabled = true;
    expect(browserExtensionRequired(config)).toBe(false);
    for (const name of ['desktop-app', 'cli'] as const) {
      expect(runtimeProfile(name)).toMatchObject({ browser: false, sessions: false, goal: false, agents: false, durableRuns: true });
    }
  });
});

describe('lean build boundary', () => {
  it('checks desktop, preload, renderer and CLI outputs', () => {
    expect(text('electron.vite.config.ts').match(/leanRuntimeBoundary\(\)/g)).toHaveLength(3);
    expect(text('scripts/build-cli.mjs')).toContain('leanRuntimeBoundary()');
  });
  it('rejects even a lazy or Windows-path retired module, not the rollback and ownership types', () => {
    const chunk = { fileName: 'chunks/lazy.js', code: '', moduleIds: ['/build/src/shared/goal.ts', '/build/src/main/codex/ownership.ts'] };
    expect(() => assertLeanChunk(chunk)).not.toThrow();
    for (const id of ['C:\\build\\src\\main\\goal.ts?foo', '/root/src/main/bridge.ts', '/root/src/main/session/recorder.ts']) {
      expect(() => assertLeanChunk({ ...chunk, moduleIds: [id] })).toThrow('Retired browser/Goal runtime');
    }
    for (const code of ['fetch("https://openrouter.ai/api/v1")', 'origin.startsWith("chrome-extension://")', 'post("/goal/draft")']) {
      expect(() => assertLeanChunk({ ...chunk, code })).toThrow('Retired browser/Goal endpoint');
    }
  });
});
