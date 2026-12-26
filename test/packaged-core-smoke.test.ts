import { describe, expect, it } from 'vitest';
import { readFileSync, realpathSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
// @ts-ignore packaged smoke scripts are intentionally plain ESM JavaScript.
import { coreSmokeConfig, expectedCoreTools, exerciseStatelessTerminal } from '../scripts/smoke-packaged-core.mjs';

describe('packaged Core smoke configuration', () => {
  it('uses find when commands are off and the command pair when commands are on', () => {
    expect(expectedCoreTools(false)).toEqual(['read', 'view_image', 'find']);
    expect(expectedCoreTools(true)).toEqual([
      'read',
      'view_image',
      'apply_patch',
      'files_patch_v1',
      'exec_command',
      'write_stdin',
      'run_project_task',
      'job_status',
      'job_logs',
      'cancel_job'
    ]);
  });

  it('never enables Desktop or agent authority in the packaged Core smoke', () => {
    const folder = fileURLToPath(new URL('.', import.meta.url));
    const config = coreSmokeConfig(folder, true);
    expect(config.roots).toEqual([{ name: 'fixture', path: realpathSync.native(folder) }]);
    expect(config.capabilities.command).toBe(true);
    expect(config.capabilities.screen).toBe(false);
    expect(config.capabilities.control).toBe(false);
    expect(config.multiAgent.enabled).toBe(false);
    expect(config.sessions.record).toBe(false);
    expect(config.compaction.auto).toBe(false);
    expect(config.tunnel.kind).toBe('manual');
  });

  it.each(['win32', 'linux'])('passes the terminal continuation and never resends input on %s', async (platform) => {
    const writes: string[] = [];
    const client = {
      async callTool(request: { name: string; arguments: Record<string, unknown> }) {
        if (request.name === 'exec_command') {
          expect(request.arguments.tty).toBe(true);
          return { structuredContent: { session_id: 99, terminal_handle: 'synthetic' } };
        }
        expect(request.name).toBe('write_stdin');
        expect(request.arguments).toMatchObject({ session_id: 99, terminal_handle: 'synthetic' });
        writes.push(String(request.arguments.chars));
        return { structuredContent: writes.length === 1
          ? { session_id: 99, output: 'ACK:' }
          : { exit_code: 0, output: 'verified' } };
      }
    };
    await exerciseStatelessTerminal(client, platform);
    expect(writes).toHaveLength(2);
    expect(writes[0]).not.toContain('ACK:verified');
    expect(writes[0]).toContain(platform === 'win32' ? '%probe%' : '$probe');
    expect(writes[1]).toBe('');
  });

  it('rejects a bare terminal ID and input echo without command output', async () => {
    await expect(exerciseStatelessTerminal({
      async callTool() { return { structuredContent: { session_id: 99 } }; }
    })).rejects.toThrow('terminal continuation');
    await expect(exerciseStatelessTerminal({
      async callTool(request: { name: string; arguments: Record<string, unknown> }) {
        return { structuredContent: request.name === 'exec_command'
          ? { session_id: 99, terminal_handle: 'synthetic' }
          : { exit_code: 0, output: request.arguments.chars } };
      }
    })).rejects.toThrow('acknowledgement');
  });

  it('gives the bundled rg smoke enough time to finish instead of mistaking a live session for failure', () => {
    const source = readFileSync(fileURLToPath(new URL('../scripts/smoke-packaged-core.mjs', import.meta.url)), 'utf8');
    expect(source).toContain("arguments: { cmd: 'rg COMGU_PACKAGED_CORE_NEEDLE fixture.txt', workdir: '/fixture', yield_time_ms: 30000 }");
  });
});
