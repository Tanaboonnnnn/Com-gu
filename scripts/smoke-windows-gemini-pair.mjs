/**
 * Disposable GitHub-hosted Windows QA only. Drive the packaged Setup button
 * and native dialog, then act as a synthetic OAuth client on loopback. There
 * is no public route, Google request, app instrumentation or release action.
 * Never take a screenshot or emit a raw error after pairing has started.
 */
import { execFile } from 'node:child_process';
import { createHash, randomBytes, randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { mkdir, mkdtemp, realpath, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:net';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { promisify } from 'node:util';
import { coreSmokeConfig } from './smoke-packaged-core.mjs';

const required = (ok, stage) => {
  if (!ok) throw new Error('Packaged Gemini QA failed: ' + stage);
};

async function unusedPort(port = 0) {
  const srv = createServer().listen({ host: '127.0.0.1', port, exclusive: true });
  await once(srv, 'listening');
  const assigned = srv.address().port;
  await new Promise((resolve, reject) => srv.close(e => e ? reject(e) : resolve()));
  return assigned;
}

// Native UI Automation invokes a single button only after all identifiers
// match. No global keystrokes, focus assumptions or fallback approval.
const invokeConsent = String.raw`
$ErrorActionPreference = 'Stop'
# No titles, control text, paths, exceptions or output from the app are logged.
$seen = '0000000000'
$phase = 10
try {
  Add-Type -AssemblyName UIAutomationClient
  Add-Type -AssemblyName UIAutomationTypes
  # Read-only discovery only. No messages, key injection or focus changes.
  $phase = 19
  Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class FixtureChildren {
  private delegate bool Visit(IntPtr hwnd, IntPtr parameter);
  [DllImport("user32.dll")] private static extern bool EnumChildWindows(IntPtr parent, Visit callback, IntPtr parameter);
  [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
  [DllImport("user32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
  private static extern int GetClassNameW(IntPtr hwnd, StringBuilder name, int length);
  [DllImport("user32.dll")] private static extern bool IsChild(IntPtr parent, IntPtr hwnd);
  [DllImport("user32.dll")] private static extern bool IsWindowEnabled(IntPtr hwnd);
  [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hwnd);

  private static bool IsClass(IntPtr hwnd, uint pid, string wanted) {
    uint actual;
    if (hwnd == IntPtr.Zero || pid == 0 || GetWindowThreadProcessId(hwnd, out actual) == 0 || actual != pid) return false;
    var name = new StringBuilder(256);
    return GetClassNameW(hwnd, name, name.Capacity) > 0 && String.Equals(name.ToString(), wanted, StringComparison.OrdinalIgnoreCase);
  }
  public static bool Valid(IntPtr parent, IntPtr hwnd, uint pid) {
    return IsClass(parent, pid, "#32770") && IsChild(parent, hwnd) && IsClass(hwnd, pid, "Button")
      && IsWindowVisible(hwnd) && IsWindowEnabled(hwnd);
  }
  public static IntPtr[] Buttons(IntPtr parent, uint pid, out int visited) {
    // NULL would enumerate the desktop; reject before entering user32.
    if (parent == IntPtr.Zero || !IsClass(parent, pid, "#32770")) throw new InvalidOperationException();
    var result = new List<IntPtr>();
    int count = 0;
    EnumChildWindows(parent, delegate(IntPtr hwnd, IntPtr unused) {
      if (++count > 128) return false;
      if (Valid(parent, hwnd, pid)) result.Add(hwnd);
      return true;
    }, IntPtr.Zero);
    if (count > 128 || !IsClass(parent, pid, "#32770")) throw new InvalidOperationException();
    visited = count;
    return result.ToArray();
  }
}
'@
  $phase = 11
  $appId = [int]::Parse($env:FIXTURE_PID)
  $app = [System.Windows.Automation.PropertyCondition]::new(
    [System.Windows.Automation.AutomationElement]::ProcessIdProperty, $appId)
  $children = [System.Windows.Automation.TreeScope]::Children
  $descendants = [System.Windows.Automation.TreeScope]::Descendants
  $desktop = [System.Windows.Automation.AutomationElement]::RootElement
  # Compare the UIA role identifier, not PowerShell wrappers of a managed object.
  $buttonId = ([System.Windows.Automation.ControlType]::Button).Id
  if ($buttonId -ne 50000) { exit 5 }
  $until = [DateTime]::UtcNow.AddSeconds(18)
  while ([DateTime]::UtcNow -lt $until) {
    $phase = 12
    if ((Get-Process -Id $appId).Path -ine $env:FIXTURE_EXE) { exit 2 }
    $phase = 13
    $windows = $desktop.FindAll($children, $app)
    $direct = 0
    $owned = 0
    $dialogs = @{}
    foreach ($window in $windows) {
      if ($window.Current.ClassName -eq '#32770') {
        $dialogs[$window.Current.NativeWindowHandle] = $window
        $direct++
      } elseif ($window.Current.ClassName -like 'Chrome_WidgetWin_*') {
        # UIA may expose an owned modal under the app rather than the desktop.
        $phase = 14
        foreach ($child in $window.FindAll($children, $app)) {
          if ($child.Current.ClassName -eq '#32770') {
            $dialogs[$child.Current.NativeWindowHandle] = $child
            $owned++
          }
        }
      }
    }
    if ($dialogs.Count -gt 1) { exit 3 }
    $seen = '{0}{1}{2}0000000' -f [Math]::Min(2,$windows.Count),[Math]::Min(2,$direct),[Math]::Min(2,$owned)
    if ($dialogs.Count -eq 1) {
      $phase = 15
      $dialog = @($dialogs.Values)[0]
      if ($dialog.Current.NativeWindowHandle -eq 0 -or $dialog.Current.ProcessId -ne $appId) { exit 5 }
      $controls = $dialog.FindAll($descendants, $app)
      $buttons = @()
      $count = 0
      $names = @($dialog.Current.Name)
      foreach ($control in $controls) {
        $info = $control.Current
        $names += $info.Name
        if ($info.ControlType -eq [System.Windows.Automation.ControlType]::Text) {
          # Some accessibility providers expose body text via a pattern, not Name.
          $pattern = $null
          if ($control.TryGetCurrentPattern([System.Windows.Automation.TextPattern]::Pattern, [ref]$pattern)) {
            $names += $pattern.DocumentRange.GetText(2048)
          } elseif ($control.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$pattern)) {
            $names += $pattern.Current.Value
          }
        }
        if ($info.ControlType.Id -eq $buttonId) {
          $count++
          if ($info.Name -ceq $env:FIXTURE_BUTTON -and $info.IsEnabled) { $buttons += $control }
        }
      }
      $text = $names -join [Environment]::NewLine
      $prompt = $text.Contains('Allow Gemini to use this workspace?')
      $root = $text -cmatch ('(?:^|\s)' + [Regex]::Escape($env:FIXTURE_ROOT) + '(?=\s|$)')
      $issuer = $text -cmatch ('(?:^|\s)' + [Regex]::Escape($env:FIXTURE_ISSUER) + '(?=\s|$)')
      $native = [IntPtr]::Zero
      $visited = 0
      $handles = @()
      if ($count -eq 0 -and $prompt -and $root -and $issuer) {
        $phase = 20
        if ((Get-Process -Id $appId).Path -ine $env:FIXTURE_EXE) { exit 2 }
        $parent = [IntPtr]::new([int]$dialog.Current.NativeWindowHandle)
        $handles = @([FixtureChildren]::Buttons($parent, $appId, [ref]$visited))
        $phase = 21
        foreach ($hwnd in $handles) {
          $element = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
          $info = $element.Current
          if ($info.ProcessId -ne $appId -or [IntPtr]::new([int]$info.NativeWindowHandle) -ne $hwnd) { exit 5 }
          if ($info.ControlType.Id -eq $buttonId) {
            $count++
            if ($info.Name -ceq $env:FIXTURE_BUTTON -and $info.IsEnabled) {
              $buttons += $element
              $native = $hwnd
            }
          }
        }
      }
      $seen = $seen.Substring(0,3) + ('{0}{1}{2}{3}{4}' -f [Math]::Min(2,$count),[Math]::Min(2,$buttons.Count),[int]$prompt,[int]$root,[int]$issuer)
      $seen += '{0}{1}' -f [Math]::Min(2,$visited),[Math]::Min(2,$handles.Count)
      if ($buttons.Count -eq 1 -and $prompt -and $root -and $issuer) {
        $phase = 16
        $button = $buttons[0]
        if ($button.Current.ControlType.Id -ne $buttonId -or $button.Current.ProcessId -ne $appId -or
            $button.Current.Name -cne $env:FIXTURE_BUTTON -or
            !$button.Current.IsEnabled -or (Get-Process -Id $appId).Path -ine $env:FIXTURE_EXE) { exit 5 }
        if ($native -ne [IntPtr]::Zero -and
            (![FixtureChildren]::Valid($parent, $native, $appId) -or
            [IntPtr]::new([int]$button.Current.NativeWindowHandle) -ne $native)) { exit 5 }
        $invoke = $button.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)
        $phase = 17
        $invoke.Invoke()
        exit 0
      }
    }
    Start-Sleep -Milliseconds 100
  }
  [Console]::WriteLine($seen)
  exit 4
} catch {
  [Console]::WriteLine($seen)
  exit $phase
}
`;

// Coarse, bounded observations only. Never interpolate a PowerShell error,
// control name, text or path into the CI log. Counts saturate at two.
function nativeSummary(error) {
  const code = Number.isInteger(error?.code) && error.code >= 0 && error.code <= 255
    ? String(error.code) : error?.killed ? 'timeout' : 'launch';
  const digits = typeof error?.stdout === 'string' && /^([012]{5}[01]{3}[012]{2})\r?\n?$/.exec(error.stdout)?.[1];
  if (!digits) return 'UIA rc=' + code;
  const [windows, direct, owned, buttons, matches, prompt, root, issuer, children, native] = digits;
  return 'UIA rc=' + code + ' windows=' + windows + ' direct=' + direct + ' owned=' + owned +
    ' buttons=' + buttons + ' matches=' + matches + ' prompt=' + prompt + ' root=' + root + ' issuer=' + issuer +
    ' children=' + children + ' nativeButtons=' + native;
}

async function waitFor(evaluate, condition) {
  for (let i = 0; i < 150; i++) {
    if (await evaluate(condition)) return;
    await delay(100);
  }
  throw new Error('Fixture UI did not settle');
}

// The returned callback is parsed, never followed. Only this UUID-specific
// test form and its normal PKCE grant are used. No test client is registered
// anywhere outside the temporary ComGu profile.
async function exchange(request, issuer, form) {
  const verifier = randomBytes(32).toString('base64url');
  const fields = {
    client_id: form.client, response_type: 'code', resource: issuer + '/mcp',
    redirect_uri: 'https://oauth-redirect.googleusercontent.com/r/comgu-packaged-fixture',
    state: randomUUID(), code_challenge_method: 'S256',
    code_challenge: createHash('sha256').update(verifier).digest('base64url')
  };
  const html = await (await request('/authorize?' + new URLSearchParams(fields))).text();
  const confirmation = html.match(/name="confirmation" value="([^"]+)"/)?.[1];
  required(confirmation && html.includes('Workspace: <strong>fixture</strong>'), 'consent');
  const approval = await request('/authorize', {
    method: 'POST', headers: { Origin: issuer },
    body: new URLSearchParams({ ...fields, confirmation, pin: form.pin })
  });
  const next = (await approval.text()).match(/id="continue" href="([^"]+)"/)?.[1];
  const callback = new URL(next.replaceAll('&amp;', '&'));
  const code = callback.searchParams.get('code');
  required(code && callback.origin + callback.pathname === fields.redirect_uri &&
    callback.searchParams.get('state') === fields.state, 'callback');
  const grant = await request('/token', {
    method: 'POST', body: new URLSearchParams({
      grant_type: 'authorization_code', client_id: form.client, client_secret: form.secret,
      code, code_verifier: verifier, redirect_uri: fields.redirect_uri
    })
  });
  const token = (await grant.json()).access_token;
  required(typeof token === 'string' && token.length > 0, 'token');
  return token;
}

async function verifyRead(request, token, marker) {
  const rpc = async (method, params) => {
    const response = await request('/mcp', {
      method: 'POST', headers: { 'Content-Type': 'application/json', Authorization: 'Bearer ' + token },
      body: JSON.stringify({ jsonrpc: '2.0', id: randomUUID(), method, params })
    });
    return (await response.json()).result;
  };
  const { tools } = await rpc('tools/list', {});
  required(tools.map(t => t.name).sort().join() === 'find,read,view_image', 'read-only tools');
  const read = await rpc('tools/call', { name: 'read', arguments: { paths: ['/fixture/note.txt'] } });
  required(!read.isError && read.content.some(c => c.type === 'text' && c.text.includes(marker)), 'read');
}

export async function runGeminiPair({ exe, withInstalledSetup }) {
  const env = process.env;
  required(process.platform === 'win32' && env.GITHUB_ACTIONS === 'true' &&
    env.RUNNER_ENVIRONMENT === 'github-hosted' && env.GITHUB_REPOSITORY === 'Tanaboonnnnn/Com-gu' &&
    env.GITHUB_EVENT_NAME === 'push' && env.GITHUB_REF === 'refs/heads/candidate/gemini-setup-windows-qa' &&
    env.RUNNER_TEMP && path.isAbsolute(env.RUNNER_TEMP), 'requires the isolated Windows QA runner');
  const temp = await realpath(env.RUNNER_TEMP);
  const binary = await realpath(exe);
  required(/^comgu-upgrade-[a-z0-9]+\\app\\ComGu\.exe$/i.test(path.relative(temp, binary)), 'fixture app');
  const dir = await mkdtemp(path.join(temp, 'comgu-packaged-pair-'));
  let stage = 'fixture preparation';
  try {
    const profile = path.join(dir, 'ComGu');
    const workspace = path.join(dir, 'workspace');
    await mkdir(profile);
    await mkdir(workspace);
    const marker = randomUUID();
    await writeFile(path.join(workspace, 'note.txt'), marker + '\n');
    const config = coreSmokeConfig(workspace, false);
    config.ui.autoConnect = false;
    await writeFile(path.join(profile, 'config.json'), JSON.stringify(config));
    const issuer = 'https://qa-' + randomBytes(8).toString('hex') + '.fixture-for-ci.ts.net:8443';
    const port = await unusedPort();
    const route = { selectedRoot: 'fixture', issuer, port };
    await writeFile(path.join(profile, 'gemini-route.json'), JSON.stringify(route));
    const request = async (url, options) => {
      const res = await fetch('http://127.0.0.1:' + port + url,
        { ...options, signal: AbortSignal.timeout(10_000), redirect: 'error' });
      required(res.ok, 'loopback response');
      return res;
    };
    let token;
    for (const reuse of [false, true]) {
      stage = reuse ? 'restart' : 'launch';
      await withInstalledSetup(binary, profile, async (evaluate, pid) => {
        required(Number.isSafeInteger(pid) && pid > 0, 'test process');
        const ready = 'document.querySelector("#geminiStatus").dataset.state === "ready" && ' +
          'document.querySelector("#geminiPair").getClientRects().length && !document.querySelector("#geminiPair").disabled';
        await waitFor(evaluate, ready);
        await unusedPort(port);
        const click = async (button, label) => {
          stage = label + ': renderer click';
          required(await evaluate('document.querySelector("#geminiPair").click(); document.querySelector("#geminiPair").disabled'),
            'pairing button did not enter pending state');
          stage = label + ': native prompt';
          try {
            await promisify(execFile)(path.join(env.SystemRoot, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe'),
              ['-NoLogo', '-NoProfile', '-NonInteractive', '-Mta', '-Command', invokeConsent], {
                windowsHide: true, timeout: 25_000, encoding: 'utf8',
                env: { ...env, FIXTURE_PID: String(pid), FIXTURE_EXE: binary, FIXTURE_BUTTON: button,
                  FIXTURE_ROOT: config.roots[0].path, FIXTURE_ISSUER: issuer }
              });
          } catch (error) {
            stage = label + ': ' + nativeSummary(error);
            const pending = await evaluate('document.querySelector("#geminiPair").disabled').catch(() => null);
            stage += pending === true ? ' disabled' : pending === false ? ' enabled' : ' unavailable';
            throw new Error('Native fixture did not accept the dialog');
          }
        };
        if (!reuse) {
          await click('Cancel', 'native cancel');
          stage = 'native cancel: renderer recovery';
          await waitFor(evaluate, ready + ' && document.querySelector("#geminiCandidateDetails").hidden');
          stage = 'native cancel: cancellation notice';
          required(await evaluate('document.querySelector("#geminiStatus").textContent.startsWith("Approval was cancelled.")'), 'cancel notice');
          stage = 'native cancel: port unbound';
          await unusedPort(port);
          console.log('PASS packaged Setup: cancellation acknowledged and no listener started');
        }
        const label = reuse ? 'native approval after restart' : 'native approval';
        await click('Allow Gemini', label);
        stage = label + ': pairing display';
        await waitFor(evaluate, '!document.querySelector("#geminiCandidateDetails").hidden && !!document.querySelector("#geminiMcpUrl")');
        stage = reuse ? 'reuse display' : 'masked setup fields';
        const details = await evaluate(`(() => {
          const byId = id => document.getElementById(id);
          return {
            url: byId('geminiMcpUrl').value, workspace: byId('geminiCandidateWorkspace').textContent,
            reuse: !byId('geminiReuseHint').hidden, client: byId('geminiClientId')?.value,
            secret: byId('geminiClientSecret')?.value, pin: byId('geminiPin')?.value,
            masked: ['geminiClientSecret', 'geminiPin'].every(id => byId(id)?.type === 'password')
          };
        })()`);
        required(details.url === issuer + '/mcp' && details.workspace === 'fixture' && details.reuse === reuse, 'pairing display');
        if (!reuse) {
          required(details.masked && details.client && details.secret && details.pin, 'new pairing');
          stage = 'loopback consent and code exchange';
          token = await exchange(request, issuer, details);
        } else {
          required(!details.client && !details.secret && !details.pin, 'no reissue');
        }
        stage = 'clear setup details';
        await evaluate('document.querySelector("#geminiClear").click(); true');
        await waitFor(evaluate, 'document.querySelector("#geminiCandidateDetails").hidden && ' +
          '!document.querySelector("#geminiMcpUrl, #geminiClientId, #geminiClientSecret, #geminiPin")');
        stage = reuse ? 'read after restart' : 'read-only workspace';
        await verifyRead(request, token, marker);
      });
    }
    console.log('PASS packaged Setup: cancel, native approval, local OAuth, read-only text, restart and reuse. No external Gemini Web.');
  } catch {
    // No CDP result, dialog, HTTP body, token, diagnostic file or error dump is a CI artifact.
    throw new Error('Packaged Gemini QA failed at ' + stage);
  } finally {
    await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 250 });
  }
}
