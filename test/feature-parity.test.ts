import { existsSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { defaultConfig } from '../src/main/config.js';
import { surfaceDefinition, surfaceIsUseful } from '../src/main/mcp/surfaces.js';
import { browserExtensionRequired } from '../src/shared/types.js';

describe('extension-free Core parity', () => {
  it.each(['win32', 'darwin', 'linux'] as const)(
    'keeps portable terminal access without browser features on %s',
    (platform) => {
      const config = defaultConfig(platform);
      expect(surfaceIsUseful('core', config.capabilities, platform)).toBe(true);
      expect(config.capabilities.command).toBe(true);
      expect(config.sessions.record).toBe(false);
      expect(config.compaction.auto).toBe(false);
      expect(config.compaction.autoTokens).toBe(config.sessions.advisoryTokens);
      expect(config.goal.enabled).toBe(false);
      expect(config.multiAgent.enabled).toBe(false);
      expect(browserExtensionRequired(config)).toBe(false);
    }
  );

  it('never reactivates the browser bridge from previously saved settings', () => {
    const config = defaultConfig();
    for (const enabled of [false, true]) {
      for (const record of [false, true]) {
        expect(browserExtensionRequired({
          sessions: { ...config.sessions, record },
          multiAgent: { ...config.multiAgent, enabled }
        })).toBe(false);
      }
    }
    expect(existsSync(new URL('../extension/manifest.json', import.meta.url))).toBe(false);
  });

  it('keeps portable Core on macOS without browser tools or Desktop automation', () => {
    const config = defaultConfig('darwin');
    expect(surfaceDefinition('core').tools).toEqual([
      'read', 'view_image', 'find', 'apply_patch', 'files_patch_v1', 'exec_command', 'write_stdin',
      'run_project_task', 'job_status', 'job_logs', 'cancel_job'
    ]);
    expect(surfaceIsUseful('core', config.capabilities, 'darwin')).toBe(true);
    expect(surfaceIsUseful('desktop', config.capabilities, 'darwin')).toBe(false);
  });
});
