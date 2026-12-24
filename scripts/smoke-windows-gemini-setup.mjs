// Native QA only. Inspect the installed renderer and real preload/IPC, never a
// dev server or a modified application. Only two pre-pair, disposable profiles
// produce screenshots. Never log renderer responses, DevTools URLs or secrets.
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdir, mkdtemp, realpath, writeFile } from 'node:fs/promises';
import { createServer } from 'node:net';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';
import { coreSmokeConfig, terminateTree, waitForExit } from './smoke-packaged-core.mjs';

function requireQa(exe, profile) {
  const env = process.env;
  const temp = env.RUNNER_TEMP;
  const isolated = file => path.isAbsolute(file) && path.resolve(file).toLowerCase()
    .startsWith(path.resolve(temp).toLowerCase() + path.sep);
  if (process.platform !== 'win32' || env.GITHUB_ACTIONS !== 'true' ||
      env.RUNNER_ENVIRONMENT !== 'github-hosted' || env.GITHUB_REPOSITORY !== 'Tanaboonnnnn/Com-gu' ||
      env.GITHUB_EVENT_NAME !== 'push' ||
      !['refs/heads/candidate/gemini-setup-windows-qa', 'refs/heads/candidate/gemini-combined-windows-qa'].includes(env.GITHUB_REF) ||
      !temp || !path.isAbsolute(temp) || !isolated(exe) || !isolated(profile) ||
      path.basename(exe) !== 'ComGu.exe' || env.ELECTRON_RENDERER_URL || env.ELECTRON_RUN_AS_NODE) {
    throw new Error('Gemini Setup QA requires the isolated Windows candidate runner');
  }
}

async function eventually(label, check) {
  const end = Date.now() + 30_000;
  do {
    const result = await check();
    if (result) return result;
    await delay(100);
  } while (Date.now() < end);
  throw new Error('Timed out: ' + label);
}

async function testPort() {
  const server = createServer().listen(0, '127.0.0.1');
  await once(server, 'listening');
  const { port } = server.address();
  await new Promise(resolve => server.close(resolve));
  return port;
}

async function attach(exe, child, port) {
  const expected = pathToFileURL(path.join(path.dirname(exe), 'resources', 'app.asar', 'out', 'renderer', 'index.html'));
  const address = await eventually('installed ComGu renderer', async () => {
    if (child.exitCode !== null) throw new Error('Installed app exited before UI checks');
    let targets;
    try {
      const res = await fetch('http://127.0.0.1:' + port + '/json/list', {
        redirect: 'error', signal: AbortSignal.timeout(1000)
      });
      targets = await res.json();
    } catch { return false; }
    const page = targets.find(t => t.type === 'page' && t.url.toLowerCase() === expected.href.toLowerCase());
    const ws = page?.webSocketDebuggerUrl;
    return ws?.startsWith('ws://127.0.0.1:' + port + '/devtools/page/') && ws;
  });
  const socket = new WebSocket(address);
  await once(socket, 'open', { signal: AbortSignal.timeout(5000) });
  return socket;
}

function pageCommands(socket) {
  let sequence = 0;
  function send(method, params) {
    return new Promise((resolve, reject) => {
      const id = ++sequence;
      const stop = new AbortController();
      const timeout = setTimeout(() => finish(false), 20_000);
      function finish(ok, value) {
        clearTimeout(timeout);
        stop.abort();
        if (ok) resolve(value);
        else reject(new Error('Packaged renderer failed ' + method));
      }
      socket.addEventListener('message', event => {
        const reply = JSON.parse(event.data);
        if (reply.id === id) finish(!reply.error && !reply.result?.exceptionDetails, reply.result);
      }, { signal: stop.signal });
      socket.addEventListener('close', () => finish(false), { signal: stop.signal });
      socket.send(JSON.stringify({ id, method, params }));
    });
  }
  const evaluate = async expression => (await send('Runtime.evaluate', {
    expression, awaitPromise: true, returnByValue: true, userGesture: true
  })).result.value;
  return { evaluate, send };
}

async function withInstalledSetup(exe, profile, exercise) {
  requireQa(exe, profile);
  const port = await testPort();
  const child = spawn(exe, [
    '--user-data-dir=' + profile, '--remote-debugging-address=127.0.0.1', '--remote-debugging-port=' + port
  ], { stdio: 'ignore' });
  let socket;
  try {
    socket = await attach(exe, child, port);
    const { evaluate, send } = pageCommands(socket);
    await eventually('Setup navigation', () => evaluate(`
      document.readyState === 'complete' && !!document.querySelector('button[data-tab="setup"]')`));
    await evaluate(`document.querySelector('button[data-tab="setup"]').click()`);
    await eventually('visible Gemini card in Setup', () => evaluate(`(() => {
      const card = document.getElementById('geminiCandidateSetup');
      const status = document.getElementById('geminiStatus');
      return !!card?.checkVisibility() && !!status?.dataset.state && status.dataset.state !== 'checking';
    })()`));
    await exercise(evaluate, child.pid, send);
  } finally {
    socket?.close();
    terminateTree(child);
    if (!await waitForExit(child, 15_000)) throw new Error('Installed Setup fixture did not exit');
  }
}

async function expectCard(evaluate, active, state) {
  const ready = state === 'ready';
  const shown = await eventually('visible ' + state + ' guidance', () => evaluate(`(() => {
    const byId = id => document.getElementById(id);
    const info = byId('geminiStatus'), pair = byId('geminiPair'), check = byId('geminiCheck');
    const file = byId('geminiConfigPath');
    if (info.dataset.state !== '${state}' || !info.textContent.trim() || !info.checkVisibility() ||
        pair.disabled === ${ready} || !pair.checkVisibility() || check.disabled || !check.checkVisibility() ||
        !file.readOnly || !file.checkVisibility() || !byId('geminiCandidateDetails').hidden) return false;
    return file.value;
  })()`));
  const expected = path.join(active, 'gemini-route.json');
  if (path.normalize(shown).toLowerCase() !== expected.toLowerCase()) {
    throw new Error('Setup pointed at the wrong profile');
  }
}

async function screenshot(evaluate, send, name) {
  const clip = await evaluate(`(async () => {
    const card = document.getElementById('geminiCandidateSetup');
    card.scrollIntoView({ block: 'start', behavior: 'instant' });
    await document.fonts.ready;
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    if (!document.getElementById('geminiCandidateDetails').hidden ||
        document.querySelector('#geminiClientId, #geminiClientSecret, #geminiMcpUrl, #geminiPin') ||
        [...document.querySelectorAll('input[type=password], #apiKey')].some(input => input.value)) return null;
    const box = card.getBoundingClientRect(), button = document.getElementById('geminiPair').getBoundingClientRect();
    const hit = document.elementFromPoint(button.x + button.width / 2, button.y + button.height / 2);
    if (box.width < 1 || box.height < 1 || !hit?.closest('#geminiPair')) return null;
    return { x: box.x, y: box.y, width: box.width, height: box.height, scale: 1 };
  })()`);
  if (!clip) throw new Error('Refusing screenshot with private details or obscured controls');
  const { data } = await send('Page.captureScreenshot', { format: 'png', clip });
  await writeFile(path.join('release', 'gemini-setup-' + name + '.png'), Buffer.from(data, 'base64'), { flag: 'wx' });
}

async function checkInstalledCards({ exe, profile }, guided) {
  requireQa(exe, profile);
  const fixture = await mkdtemp(path.join(process.env.RUNNER_TEMP, 'comgu-gemini-setup-'));
  const fresh = path.join(fixture, 'fresh', 'ComGu');
  await mkdir(fresh, { recursive: true });
  await withInstalledSetup(exe, fresh, async (evaluate, _pid, send) => {
    await expectCard(evaluate, fresh, 'missing');
    if (guided) {
      await eventually('visible clean-profile route editor without credentials', () => evaluate(`(() => {
        const byId = id => document.getElementById(id);
        return byId('geminiRouteEditor')?.open &&
          ['geminiFolder', 'geminiIssuer', 'geminiPort', 'geminiRouteCheck', 'geminiRouteSave']
            .every(id => byId(id)?.checkVisibility()) &&
          !byId('geminiIssuer').value && !byId('geminiFolder').value &&
          byId('geminiRouteSave').disabled && byId('geminiDisconnect').hidden &&
          byId('geminiOAuthStage')?.dataset.complete === 'false' &&
          byId('geminiReadStage')?.dataset.complete === 'false';
      })()`));
    }
    await screenshot(evaluate, send, 'fresh');
  });
  // The original stable profile has a working Core connector. It must not hide
  // the new card, even if the ChatGPT wizard is already complete.
  await withInstalledSetup(exe, profile, async evaluate => {
    await expectCard(evaluate, profile, 'missing');
    if (await evaluate("document.getElementById('wizExpand').checkVisibility()")) {
      await evaluate("document.getElementById('wizExpand').click()");
      await expectCard(evaluate, profile, 'missing');
    }
  });
  console.log('PASS installed Windows Setup: fresh and retained profiles without route');

  const current = path.join(fixture, 'compatibility', 'ComGu');
  const legacy = path.join(path.dirname(current), 'chat-on-steroids');
  const workspace = path.join(fixture, 'workspace');
  for (const dir of [current, legacy, workspace]) await mkdir(dir, { recursive: true });
  const config = coreSmokeConfig(await realpath(workspace), false);
  config.ui.autoConnect = false;
  config.ui.locale = 'th';
  config.roots.push({ name: 'off', path: path.join(fixture, 'off'), enabled: false });
  await mkdir(config.roots[1].path);
  await writeFile(path.join(legacy, 'config.json'), JSON.stringify(config));
  const route = { issuer: 'https://sample.preview.ts.net:8443', port: 56001, selectedRoot: 'fixture' };
  const put = (dir, value) => writeFile(path.join(dir, 'gemini-route.json'), JSON.stringify(value));
  await put(current, route); // A valid file in the inactive profile must be ignored.
  await withInstalledSetup(exe, current, async (evaluate, _pid, send) => {
    await expectCard(evaluate, legacy, 'missing');
    for (const [value, state] of [
      [{ ...route, issuer: route.issuer + '/mcp' }, 'invalid'],
      [{ ...route, selectedRoot: 'off' }, 'workspace'],
      [route, 'ready']
    ]) {
      await put(legacy, value);
      await evaluate("document.getElementById('geminiCheck').click()");
      await expectCard(evaluate, legacy, state);
    }
    await screenshot(evaluate, send, 'ready');
  });
  console.log('PASS installed Windows Setup: legacy path, invalid, disabled folder, ready after recheck');
}

export async function checkGeminiPrePair({ exe, profile }) {
  await checkInstalledCards({ exe, profile }, true);
  console.log('MANUAL PENDING: installed native consent, OAuth, readback, reuse and revoke. No Gemini Web test.');
}

export async function checkGeminiSetup({ exe, profile }) {
  await checkInstalledCards({ exe, profile }, false);
  const { runGeminiPair } = await import('./smoke-windows-gemini-pair.mjs');
  await runGeminiPair({ exe, withInstalledSetup });
}
