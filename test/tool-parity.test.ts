import { mkdtemp, mkdir, readFile, realpath, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { afterEach, beforeEach, expect, test } from 'vitest';
import { defaultConfig, getConfig, initConfigPath, saveConfig } from '../src/main/config.js';
import { startMcpServer, type McpEndpoint } from '../src/main/mcp/server.js';
import { createGeminiWorkspaceCore } from '../src/main/gemini-connection.js';
import { createGeminiUnifiedTools } from '../src/main/gemini-unified-tools.js';
import type { DesktopDriver } from '../src/main/desktop/driver.js';
// @ts-expect-error Standalone JavaScript MCP client.
import { createLocalSession } from '../extras/gemini-preview/local-session.mjs';

let dir: string;
let endpoint: McpEndpoint;
let inner: Awaited<ReturnType<typeof createGeminiWorkspaceCore>>;
let extensions: ReturnType<typeof createGeminiUnifiedTools>;
let driver: DesktopDriver;

beforeEach(async () => {
  dir = await realpath(await mkdtemp(path.join(tmpdir(), 'comgu-parity-')));
  const root = { name: 'repo', path: path.join(dir, 'repo') };
  await mkdir(root.path);
  await writeFile(path.join(root.path, 'note.txt'), 'hello\n');
  initConfigPath(dir);
  await saveConfig({ ...defaultConfig(), roots: [root], readOnly: false, capabilities: { ...defaultConfig().capabilities, screen: true, control: true, clipboardRead: true, clipboardWrite: true } });
  const window = { id: 7, identity: '123:638090000000000000:456', state: 'foreground', title: 'Demo', process: 'app', x: 0, y: 0, width: 100, height: 100 };
  const screen = { x: 0, y: 0, width: 100, height: 100 };
  driver = {
    capabilities: async () => ({ available: true, capture: true, pointer: true, keyboard: true, clipboardRead: true, clipboardWrite: true, windows: true, uiElements: true, focus: true }),
    observe: async (request: { kind: string }) => request.kind === 'active'
      ? { kind: 'active', window, screen }
      : request.kind === 'windows'
        ? { kind: 'windows', windows: [window], screen }
        : { kind: 'state', window, snapshotId: 1, elements: [], screenshot: null },
    act: async () => ({ completedCount: 1, cursor: null, clipboard: [], routes: ['local'], verification: null, screenshot: null }),
    dispose: async () => {}
  } as unknown as DesktopDriver;
  endpoint = await startMcpServer(
    () => ({ roots: getConfig().roots, caps: getConfig().capabilities, readOnly: false, sessionTools: false, agentTools: false }),
    null, 'desktop-app', driver
  );
  inner = await createGeminiWorkspaceCore('repo');
  extensions = createGeminiUnifiedTools({
    driver: () => driver,
    confirm: async () => true,
    workspaceNames: () => inner.workspaceNames,
    workspaceKey: inner.workspaceGrant.storageKey,
    workspace: inner.requireExtensionWorkspace,
    caps: () => getConfig().capabilities,
    privacyScreenshots: () => false,
    journal: path.join(dir, 'jobs.sqlite'),
    writable: () => true,
    principalCurrent: () => true,
    runner: async () => ({ exitCode: 0 })
  });
});

afterEach(async () => {
  await extensions?.close();
  await inner?.close();
  await endpoint?.stop();
  await rm(dir, { recursive: true, force: true });
});

const names = (tools: { name: string }[]) => tools.map(tool => tool.name);


async function surfaceTools(url: string): Promise<Array<{ name: string; description?: string; inputSchema?: unknown }>> {
  const response = await fetch(url, {
    method: 'POST',
    headers: { 'content-type': 'application/json', accept: 'application/json, text/event-stream' },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/list', params: {} })
  });
  const text = await response.text();
  const messages = text.startsWith('{')
    ? [JSON.parse(text)]
    : text.split(/\r?\n\r?\n/).map(event => event.split(/\r?\n/).filter(line => line.startsWith('data:'))
        .map(line => line.slice(5).trimStart()).join('\n')).filter(Boolean).map(line => JSON.parse(line));
  const message = messages.find(entry => entry?.jsonrpc === '2.0' && entry.id === 1);
  if (!message?.result) throw new Error('tools/list failed');
  return message.result.tools;
}

test('GPT Core and Gemini expose exactly the same tools', async () => {
  const chat = createLocalSession({ resolveEndpoint: async () => endpoint.urls.core });
  const gptCore = names(await chat.listTools());
  const gptDesktop = names(await surfaceTools(endpoint.urls.desktop));
  const geminiCore = names(await inner.workspaceCore.listTools());
  const geminiExtended = names(await extensions.listTools());
  expect(gptCore).toEqual([
    'read', 'view_image', 'apply_patch', 'files_patch_v1', 'exec_command', 'write_stdin',
    'run_project_task', 'job_status', 'job_logs', 'cancel_job'
  ]);
  expect(geminiCore).toEqual(['read', 'view_image', 'apply_patch', 'files_patch_v1', 'exec_command', 'write_stdin']);
  expect(geminiExtended).toEqual(['observe', 'computer', 'run_project_task', 'job_status', 'job_logs', 'cancel_job']);
  expect(gptDesktop).toEqual(['observe', 'computer']);
  expect(gptCore).toEqual([...geminiCore, ...geminiExtended.filter(name => name !== 'observe' && name !== 'computer')]);
  expect(gptDesktop).toEqual(geminiExtended.filter(name => name === 'observe' || name === 'computer'));
});

test('GPT Desktop and Gemini observe/computer publish the same schemas', async () => {
  const gpt = await surfaceTools(endpoint.urls.desktop);
  const gemini = await extensions.listTools();
  for (const name of ['observe', 'computer']) {
    const left = gpt.find(tool => tool.name === name);
    const right = gemini.find(tool => tool.name === name);
    expect(left?.description).toBe(right?.description);
    expect(left?.inputSchema).toEqual(right?.inputSchema);
  }
});

test('both sides can apply both edit formats', async () => {
  const chat = createLocalSession({ resolveEndpoint: async () => endpoint.urls.core });
  const file = path.join(dir, 'repo', 'note.txt');
  const digest = (text: string) => createHash('sha256').update(text).digest('hex');
  const gptPatch = await chat.callTool('files_patch_v1', {
    path: 'note.txt', expected_sha256: digest('hello\n'), patch: { old_text: 'hello', new_text: 'gpt' }
  });
  expect(gptPatch.isError ?? false).toBe(false);
  expect(await readFile(file, 'utf8')).toBe('gpt\n');
  const geminiPatch = await inner.workspaceCore.callTool('apply_patch', {
    patch: ['*** Begin Patch', '*** Update File: note.txt', '@@', '-gpt', '+gemini', '*** End Patch'].join('\n')
  });
  expect(geminiPatch.isError ?? false).toBe(false);
  expect(await readFile(file, 'utf8')).toBe('gemini\n');
});
