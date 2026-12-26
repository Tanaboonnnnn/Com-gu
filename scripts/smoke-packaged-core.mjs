import { spawn, spawnSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { existsSync, realpathSync } from 'node:fs';
import { promises as fs } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { RawMcpClient } from './mcp-http-client.mjs';

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

export function expectedCoreTools(command) {
  return command
    ? ['read', 'view_image', 'apply_patch', 'files_patch_v1', 'exec_command', 'write_stdin',
        'run_project_task', 'job_status', 'job_logs', 'cancel_job']
    : ['read', 'view_image', 'find'];
}

export function coreSmokeConfig(root, command) {
  // Match the Desktop folder picker: write a canonical approval, not the
  // potentially short Windows %TEMP% spelling. Never change the sandbox's
  // current-identity check to accommodate a synthetic profile.
  const approved = realpathSync.native(root);
  if (process.env.GITHUB_ACTIONS && approved !== root) {
    console.log('Native fixture used a canonical workspace instead of its temporary path alias');
  }
  return {
    roots: [{ name: 'fixture', path: approved }],
    capabilities: {
      browse: true,
      search: true,
      read: true,
      metadata: true,
      create: command,
      edit: command,
      move: command,
      deleteFile: command,
      command,
      screen: false,
      control: false,
      clipboardRead: false,
      clipboardWrite: false
    },
    readOnly: !command,
    browser: { preference: 'prime' },
    tunnel: { kind: 'manual', tunnelId: '', desktopTunnelId: '', binaryPath: '' },
    ui: { minimizeToTray: true, autoConnect: true, privacyScreenshots: false, theme: 'dark', locale: 'en' },
    sessions: { record: false, retainDays: 30, advisoryTokens: 400000, limitTokens: 533333 },
    compaction: { auto: false, autoTokens: 400000 },
    multiAgent: { enabled: false, maxWorkers: 2 },
    goal: {
      enabled: false,
      model: '~deepseek/deepseek-v4-flash-latest',
      reasoning: 'default',
      prompt: 'Packaged smoke placeholder that is never used.',
      objectivePrompt: 'Packaged smoke placeholder that is never used.'
    }
  };
}

function argValue(args, name, fallback) {
  const inline = args.find((arg) => arg.startsWith(`--${name}=`));
  if (inline) return inline.slice(name.length + 3);
  const index = args.indexOf(`--${name}`);
  return index >= 0 ? args[index + 1] : fallback;
}

function textOf(result) {
  return (result?.content ?? [])
    .filter((item) => item?.type === 'text' && typeof item.text === 'string')
    .map((item) => item.text)
    .join('\n');
}

function assertToolOk(result, label) {
  if (!result || result.isError) {
    // Report only known error classes, never MCP URLs, paths, or raw responses.
    const text = textOf(result);
    const category = text.includes('is not available or changed on disk') ? 'root unavailable or changed'
      : text.includes('WORKSPACE_SCOPE_REQUIRED') ? 'workspace scope required'
      : text.includes('TOOL_DISABLED') ? 'permission disabled'
      : text.includes('does not exist') ? 'missing fixture'
      : 'unclassified';
    throw new Error(`${label} failed (${category})`);
  }
  return result;
}

async function waitForJson(file, timeoutMs, child) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (child.exitCode !== null || child.signalCode !== null) throw new Error('Packaged app exited before startup');
    try {
      const parsed = JSON.parse(await fs.readFile(file, 'utf8'));
      await fs.rm(file, { force: true });
      return parsed;
    } catch (error) {
      if (error?.code !== 'ENOENT' && !(error instanceof SyntaxError)) throw error;
    }
    await delay(25);
  }
  throw new Error(`Timed out waiting for packaged Core endpoint marker ${file}`);
}

export function terminateTree(child) {
  const { pid } = child;
  if (!pid || child.exitCode !== null || child.signalCode !== null) return;
  if (process.platform === 'win32') {
    // Electron owns renderer/GPU children that can outlive the browser process briefly and
    // keep the isolated userData locked. The smoke already closes its MCP client first; force
    // the launched test tree only after that protocol shutdown so repeated runs never leak a
    // packaged ComGu process into the next run.
    spawnSync('taskkill.exe', ['/PID', String(pid), '/T', '/F'], { stdio: 'ignore', windowsHide: true });
    return;
  }
  try {
    process.kill(pid, 'SIGTERM');
  } catch {
    // Already exited.
  }
}

export async function waitForExit(child, timeoutMs = 8_000) {
  if (child.exitCode !== null || child.signalCode !== null) return true;
  return await new Promise((resolve) => {
    const onExit = () => { clearTimeout(timer); resolve(true); };
    const timer = setTimeout(() => { child.off('exit', onExit); resolve(false); }, timeoutMs);
    child.once('exit', onExit);
  });
}

async function removeRunRoot(root) {
  const deadline = Date.now() + 10_000;
  while (true) {
    try {
      await fs.rm(root, { recursive: true, force: true });
      return;
    } catch (error) {
      if (!['EBUSY', 'EPERM', 'ENOTEMPTY'].includes(error?.code) || Date.now() >= deadline) throw error;
      await delay(100);
    }
  }
}

async function createFixture(workspace) {
  await fs.mkdir(workspace, { recursive: true });
  await fs.writeFile(path.join(workspace, 'fixture.txt'), 'COMGU_PACKAGED_CORE_NEEDLE\noriginal line\n', 'utf8');
  // 1x1 transparent PNG. Keeping the fixture literal avoids pulling image tooling into the smoke driver.
  await fs.writeFile(
    path.join(workspace, 'pixel.png'),
    Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=', 'base64')
  );
}

async function withClient(url, fn) {
  // Never seed matching browser records. A fresh request ID per invocation is the
  // normal stateless path, not permission to reuse another call's terminal.
  const request = async (method, params) => {
    const client = new RawMcpClient(url, { 'x-request-id': 'wfr_smoke_' + randomUUID().replaceAll('-', '') + '/smoke' });
    try {
      return await client.request(method, params);
    } catch {
      // Raw MCP errors can contain arguments or a bearer path; neither belongs in CI logs.
      throw new Error('Packaged Core failed to serve ' + method);
    } finally {
      await client.close();
    }
  };
  return fn({ listTools: () => request('tools/list'), callTool: (params) => request('tools/call', params) });
}

export async function exerciseStatelessTerminal(client, platform = process.platform) {
  const windows = platform === 'win32';
  const live = assertToolOk(await client.callTool({
    name: 'exec_command',
    arguments: { cmd: windows ? 'cmd.exe /d /q' : '/bin/sh', workdir: '/fixture', login: false, tty: true, yield_time_ms: 100 }
  }), 'interactive exec_command').structuredContent;
  if (!Number.isInteger(live?.session_id) || typeof live.terminal_handle !== 'string' || !live.terminal_handle) {
    throw new Error('Interactive exec did not return a terminal continuation');
  }
  // Only an executing shell can expand this to the expected marker. An echoed
  // input line alone is not proof of write_stdin delivery or a successful exit.
  const chars = windows
    ? 'set "probe=verified"\r\necho ACK:%probe%\r\nexit 0\r\n'
    : 'probe=verified\necho ACK:$probe\nexit 0\n';
  let output = '';
  for (let attempt = 0; attempt < 3; attempt++) {
    const result = assertToolOk(await client.callTool({
      name: 'write_stdin',
      arguments: {
        session_id: live.session_id,
        terminal_handle: live.terminal_handle,
        chars: attempt === 0 ? chars : '',
        yield_time_ms: 2_000
      }
    }), 'write_stdin').structuredContent;
    output += result?.output ?? '';
    if (result?.exit_code === 0 && result.session_id === undefined && output.includes('ACK:verified')) return;
    if (result?.session_id !== live.session_id) break;
  }
  throw new Error('Expected a live shell acknowledgement and a clean exit');
}

export async function launchApp(exe, userData, endpointMarker, timeoutMs) {
  const child = spawn(exe, [`--user-data-dir=${userData}`], {
    env: { ...process.env, COMGU_PERF_MCP_ENDPOINT_FILE: endpointMarker },
    stdio: 'ignore',
    windowsHide: true
  });
  await once(child, 'spawn');
  try {
    const endpoint = await waitForJson(endpointMarker, timeoutMs, child);
    const { core } = JSON.parse(await fs.readFile(path.join(userData, 'mcp-credentials.json'), 'utf8'));
    if (!/^http:\/\/127\.0\.0\.1:\d+\/mcp\/core\/[A-Za-z0-9_-]{43}$/.test(endpoint?.url) ||
        !endpoint.url.endsWith('/' + core)) throw new Error('Invalid local Core endpoint for this test profile');
    return { child, url: endpoint.url };
  } catch (error) {
    terminateTree(child);
    await waitForExit(child);
    throw error;
  }
}

async function smokeExactSearch(exe, root, timeoutMs) {
  const userData = path.join(root, 'user-data-find');
  const workspace = path.join(root, 'workspace-find');
  const marker = path.join(root, 'endpoint-find.json');
  await fs.mkdir(userData, { recursive: true });
  await createFixture(workspace);
  await fs.writeFile(path.join(userData, 'config.json'), `${JSON.stringify(coreSmokeConfig(workspace, false), null, 2)}\n`, 'utf8');
  const { child, url } = await launchApp(exe, userData, marker, timeoutMs);
  try {
    await withClient(url, async (client) => {
      const listed = await client.listTools(undefined, { cacheMode: 'refresh' });
      const names = listed.tools.map((tool) => tool.name);
      if (JSON.stringify(names) !== JSON.stringify(expectedCoreTools(false))) {
        throw new Error(`Command-off Core tools were ${names.join(', ')}`);
      }
      const read = assertToolOk(await client.callTool({ name: 'read', arguments: { paths: ['/fixture/fixture.txt'] } }), 'read');
      if (!textOf(read).includes('COMGU_PACKAGED_CORE_NEEDLE')) throw new Error('read did not return fixture content');
      const found = assertToolOk(await client.callTool({ name: 'find', arguments: { query: 'COMGU_PACKAGED_CORE_NEEDLE', mode: 'content' } }), 'find');
      if (!textOf(found).includes('/fixture/fixture.txt')) throw new Error('find did not return the expected virtual path');
    });
  } finally {
    terminateTree(child);
    if (!(await waitForExit(child))) throw new Error('Command-off packaged app did not exit after smoke shutdown');
  }
}

async function smokeCommandSurface(exe, root, timeoutMs) {
  const userData = path.join(root, 'user-data-command');
  const workspace = path.join(root, 'workspace-command');
  const marker = path.join(root, 'endpoint-command.json');
  await fs.mkdir(userData, { recursive: true });
  await createFixture(workspace);
  await fs.writeFile(path.join(userData, 'config.json'), `${JSON.stringify(coreSmokeConfig(workspace, true), null, 2)}\n`, 'utf8');
  const { child, url } = await launchApp(exe, userData, marker, timeoutMs);
  try {
    await withClient(url, async (client) => {
      const listed = await client.listTools(undefined, { cacheMode: 'refresh' });
      const names = listed.tools.map((tool) => tool.name);
      if (JSON.stringify(names) !== JSON.stringify(expectedCoreTools(true))) {
        throw new Error(`Command-on Core tools were ${names.join(', ')}`);
      }

      const image = assertToolOk(await client.callTool({ name: 'view_image', arguments: { path: '/fixture/pixel.png' } }), 'view_image');
      if (!(image.content ?? []).some((item) => item?.type === 'image' && item?.mimeType === 'image/png')) {
        throw new Error('view_image did not return PNG image content');
      }

      const patch = [
        '*** Begin Patch',
        '*** Add File: /fixture/patched.txt',
        '+patched by packaged Core smoke',
        '*** End Patch'
      ].join('\n');
      assertToolOk(await client.callTool({ name: 'apply_patch', arguments: { patch } }), 'apply_patch');
      if ((await fs.readFile(path.join(workspace, 'patched.txt'), 'utf8')).trim() !== 'patched by packaged Core smoke') {
        throw new Error('apply_patch did not change the approved workspace');
      }

      const rg = assertToolOk(
        await client.callTool({
          name: 'exec_command',
          // Packaging smoke validates the result, not Codex's short-yield session behavior.
          // Under host load rg can legitimately outlive a 1s yield and return a live session.
          arguments: { cmd: 'rg COMGU_PACKAGED_CORE_NEEDLE fixture.txt', workdir: '/fixture', yield_time_ms: 30000 }
        }),
        'exec_command bundled rg'
      );
      if (rg.structuredContent?.exit_code !== 0 || !textOf(rg).includes('COMGU_PACKAGED_CORE_NEEDLE')) {
        throw new Error(`exec_command did not execute bundled rg`);
      }

      await exerciseStatelessTerminal(client);
    });

    const outside = path.join(root, 'outside-canary.txt');
    await fs.writeFile(outside, 'outside-canary', 'utf8');
    await withClient(url, async (client) => {
      const escaped = await client.callTool({ name: 'read', arguments: { paths: [outside] } });
      if (escaped?.isError !== true) {
        throw new Error('Packaged Core read escaped the approved root');
      }
    });
  } finally {
    terminateTree(child);
    if (!(await waitForExit(child))) throw new Error('Command-on packaged app did not exit after smoke shutdown');
  }

  // Model an upgrade using disposable data only. This is a package restart check,
  // not an installer rollback or proof that OS-encrypted credentials can be decrypted.
  const credentials = path.join(userData, 'mcp-credentials.json');
  const before = await fs.readFile(credentials);
  const sessionDir = path.join(userData, 'sessions');
  await fs.mkdir(sessionDir, { recursive: true });
  if ((await fs.readdir(sessionDir)).length !== 0) throw new Error('Unexpected session recording');
  const sentinel = path.join(sessionDir, 'rollback.txt');
  await fs.writeFile(sentinel, 'untouched', 'utf8');
  const old = coreSmokeConfig(workspace, true);
  old.sessions.record = old.compaction.auto = old.multiAgent.enabled = true;
  await fs.writeFile(path.join(userData, 'config.json'), JSON.stringify(old), 'utf8');
  const restarted = await launchApp(exe, userData, marker, timeoutMs);
  try {
    await withClient(restarted.url, async (client) => {
      const names = (await client.listTools()).tools.map((tool) => tool.name);
      if (JSON.stringify(names) !== JSON.stringify(expectedCoreTools(true))) throw new Error('Retired tools reappeared');
      const read = assertToolOk(await client.callTool({ name: 'read', arguments: { paths: ['/fixture/patched.txt'] } }), 'read after restart');
      if (!textOf(read).includes('patched by packaged Core smoke')) throw new Error('Previous workspace did not survive restart');
    });
  } finally {
    terminateTree(restarted.child);
    if (!(await waitForExit(restarted.child))) throw new Error('Restarted app did not exit after smoke shutdown');
  }
  if (!before.equals(await fs.readFile(credentials))) throw new Error('Restart changed MCP credentials');
  if ((await fs.readdir(sessionDir)).length !== 1 || (await fs.readFile(sentinel, 'utf8')) !== 'untouched') {
    throw new Error('Startup touched legacy session data');
  }
}

async function main() {
  const args = process.argv.slice(2);
  const exe = path.resolve(argValue(args, 'exe', path.join(repository, 'release', 'win-unpacked', 'ComGu.exe')));
  const timeoutMs = Number(argValue(args, 'timeout-ms', '20000'));
  const runs = Number(argValue(args, 'runs', '1'));
  if (!existsSync(exe)) throw new Error(`Packaged executable not found: ${exe}`);
  if (!Number.isInteger(runs) || runs < 1) throw new Error('runs must be a positive integer');
  const runRoot = await fs.mkdtemp(path.join(tmpdir(), 'comgu-packaged-core-smoke-'));
  try {
    for (let run = 0; run < runs; run += 1) {
      const root = path.join(runRoot, `run-${run + 1}`);
      await fs.mkdir(root, { recursive: true });
      await smokeExactSearch(exe, root, timeoutMs);
      await smokeCommandSurface(exe, root, timeoutMs);
      process.stdout.write(`packaged-core-smoke run=${run + 1}/${runs} PASS\n`);
    }
  } finally {
    await removeRunRoot(runRoot);
  }
}

const invoked = process.argv[1] ? path.resolve(process.argv[1]) : '';
if (invoked === path.resolve(fileURLToPath(import.meta.url))) {
  main().catch((error) => {
    console.error(error instanceof Error ? error.stack ?? error.message : String(error));
    process.exitCode = 1;
  });
}
