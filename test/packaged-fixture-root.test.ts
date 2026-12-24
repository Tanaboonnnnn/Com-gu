import { promises as fs } from 'node:fs';
import path from 'node:path';
import { expect, it } from 'vitest';
import { effectiveCapabilities, getConfig, initConfigPath, loadConfig } from '../src/main/config.js';
import { startMcpServer, type McpEndpoint } from '../src/main/mcp/server.js';
import { DIR_LINK, makeTempDir, removeTempDir, writeTree } from './helpers.js';
// @ts-ignore This is the plain Node harness used by the installed Windows checks.
import { coreSmokeConfig, expectedCoreTools } from '../scripts/smoke-packaged-core.mjs';
// @ts-ignore Same local HTTP client as the packaged application checks.
import { RawMcpClient } from '../scripts/mcp-http-client.mjs';

it.each([false, true])('reads a packaged fixture under a temporary directory alias: %s', async alias => {
  const dir = await makeTempDir('comgu-approved-fixture-');
  let endpoint: McpEndpoint | undefined;
  try {
    const parent = path.join(dir, 'actual user directory');
    await writeTree(path.join(parent, 'workspace-find'), { 'fixture.txt': 'COMGU_PACKAGED_CORE_NEEDLE\noriginal line\n' });
    const temp = alias ? path.join(dir, 'short-temp') : parent;
    if (alias) await fs.symlink(parent, temp, DIR_LINK);
    const workspace = path.join(temp, 'workspace-find');
    const profile = path.join(temp, 'user-data-find');
    await fs.mkdir(profile);
    await fs.writeFile(path.join(profile, 'config.json'), JSON.stringify(coreSmokeConfig(workspace, false)), 'utf8');
    initConfigPath(profile);
    const config = await loadConfig();
    expect(config.roots.map(x => x.name)).toEqual(['fixture']);
    expect(config.readOnly).toBe(true);
    endpoint = await startMcpServer(() => {
      const live = getConfig();
      return { roots: live.roots, caps: effectiveCapabilities(live), readOnly: live.readOnly, sessionTools: false, agentTools: false };
    });
    const client = new RawMcpClient(endpoint.urls.core, { 'x-request-id': 'wfr_smoke_12345/smoke' });
    try {
      const listed = await client.listTools();
      expect(listed.tools.map((tool: { name: string }) => tool.name)).toEqual(expectedCoreTools(false));
      const read = await client.callTool({ name: 'read', arguments: { paths: ['/fixture/fixture.txt'] } });
      const text = read.content.map((part: { text: string }) => part.text).join(' ');
      expect(text).toContain('COMGU_PACKAGED_CORE_NEEDLE');
      expect(read.isError).not.toBe(true);
      expect(config.roots[0]?.path).toBe(await fs.realpath(workspace));
    } finally {
      await client.close();
    }
  } finally {
    await endpoint?.stop();
    await removeTempDir(dir);
  }
});
