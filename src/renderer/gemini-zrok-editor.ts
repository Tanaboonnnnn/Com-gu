import type { AppApi } from '../preload/index.js';
import type { MessageKey } from '../shared/i18n/catalog.js';
import type { GeminiZrokInput, GeminiZrokStatus, Root } from '../shared/types.js';

const failures: Partial<Record<string, MessageKey>> = {
  GEMINI_CANCELLED: 'setup.geminiCancelled',
  GEMINI_ROUTE_INVALID: 'setup.geminiZrokInvalid',
  GEMINI_ROUTE_NOT_READY: 'setup.geminiZrokNotReady',
  GEMINI_ZROK_INTERSTITIAL: 'setup.geminiZrokWarning',
  GEMINI_ZROK_ACCESS: 'setup.geminiZrokAccess',
  GEMINI_ZROK_TARGET: 'setup.geminiZrokTarget',
  GEMINI_ZROK_UNREACHABLE: 'setup.geminiZrokUnreachable',
  GEMINI_ZROK_TLS: 'setup.geminiZrokTls',
  GEMINI_ZROK_PORT_BUSY: 'setup.geminiZrokPortBusy',
  GEMINI_ZROK_SETTINGS: 'setup.geminiZrokSettings',
  GEMINI_ZROK_BUSY: 'setup.geminiZrokBusy',
  GEMINI_PAIRING_LIMIT: 'setup.geminiPairingLimit'
};

type Options = {
  document: Document;
  api: Pick<AppApi, 'getGeminiZrokStatus' | 'connectGeminiZrok' | 'renewGeminiZrokPairing' | 'addGeminiZrokAccount' | 'stopGeminiZrok'>;
  tr: (key: MessageKey, values?: Record<string, string | number>) => string;
  changed: () => void;
  tailscaleActive: () => boolean;
  copyRow: (label: string, value: string, what: string, options: { id: string; privateValue?: boolean }) => HTMLElement;
};

function same(current: GeminiZrokInput | undefined, route: GeminiZrokInput) {
  return current?.issuer === route.issuer && current.selectedRoot === route.selectedRoot;
}

// A separate collapsed section: the existing Tailscale Setup remains the
// default. Verify explicitly approves this address and its future startup checks.
export function createGeminiZrokEditor({ document, api, tr, changed, tailscaleActive, copyRow }: Options) {
  const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;
  const panel = $<HTMLDetailsElement>('geminiZrokSetup');
  const folder = $<HTMLSelectElement>('geminiZrokFolder');
  const issuer = $<HTMLInputElement>('geminiZrokIssuer');
  const verify = $<HTMLButtonElement>('geminiZrokVerify');
  const check = $<HTMLButtonElement>('geminiZrokRefresh');
  const renew = $<HTMLButtonElement>('geminiZrokRenew');
  const add = $<HTMLButtonElement>('geminiZrokAdd');
  const stop = $<HTMLButtonElement>('geminiZrokStop');
  const feedback = $('geminiZrokFeedback');
  const accountsHint = $('geminiZrokAccounts');
  const details = $('geminiZrokDetails');
  const fields = $('geminiZrokCopy');
  const pin = $('geminiZrokApproval');
  const browser = document.defaultView;
  let timer: number | undefined;
  let enabled = false;
  let loaded = false;
  let scope = '';
  let generation = 0;
  let action: 'verify' | 'renew' | 'add' | 'stop' | undefined;
  let reading = false;
  let touched = false;
  let status: GeminiZrokStatus = { listening: false };
  let notice: MessageKey | undefined;

  function clear() {
    if (timer !== undefined) browser?.clearTimeout(timer);
    timer = undefined;
    for (const input of details.querySelectorAll('input')) input.value = '';
    fields.replaceChildren();
    pin.replaceChildren();
    pin.hidden = true;
    details.hidden = true;
  }

  function paint() {
    const busy = !!action || reading || !enabled;
    const locked = tailscaleActive() || !!status.tailscaleActive;
    folder.disabled = busy || status.listening;
    issuer.disabled = busy || status.listening;
    verify.disabled = busy || locked || !!status.resumePending || status.listening || !details.hidden || !folder.value || !issuer.value.trim();
    check.disabled = busy;
    renew.disabled = busy || !!status.resumePending;
    renew.hidden = !status.listening || locked;
    const accounts = status.listening ? status.accounts : undefined;
    add.disabled = busy || !!status.resumePending;
    add.hidden = !accounts || locked || accounts.paired >= accounts.limit;
    accountsHint.hidden = !accounts;
    if (accounts) accountsHint.textContent = tr(accounts.paired >= accounts.limit
      ? 'setup.geminiAccountsFull' : 'setup.geminiAccounts', { count: accounts.paired, limit: accounts.limit });
    stop.disabled = busy || !!status.resumePending;
    stop.hidden = !status.listening && !status.autoResume;
    check.hidden = !status.listening && !status.autoResume;
    const message = action === 'verify' ? 'setup.geminiZrokChecking' : action === 'renew' ? 'setup.geminiZrokRenewing'
      : action === 'add' ? 'setup.geminiAddingAccount'
      : action === 'stop' ? 'setup.geminiZrokStopping'
      : notice ?? (status.unavailable ? 'setup.geminiZrokSettings'
        : locked ? 'setup.geminiZrokBusy'
          : status.resumePending ? 'setup.geminiZrokChecking'
          : status.scopeChanged ? 'setup.geminiZrokScopeChanged'
          : status.readSucceeded && status.paired ? 'setup.geminiReadDone'
            : status.paired ? 'setup.geminiAuthorized'
              : status.listening ? (details.hidden ? 'setup.geminiZrokDetailsUnavailable' : 'setup.geminiZrokOAuth')
                : status.autoResume ? 'setup.geminiZrokResumeOffline'
                  : folder.options.length < 2 ? 'setup.geminiZrokFolderNeeded' : 'setup.geminiZrokIdle');
    feedback.textContent = tr(message);
  }

  function apply(next: GeminiZrokStatus) {
    status = next;
    if (!touched && next.saved) {
      issuer.value = next.saved.issuer;
      folder.value = [...folder.options].some(option => option.value === next.saved?.selectedRoot) ? next.saved.selectedRoot : '';
    }
    if (!next.listening || next.paired && pin.childElementCount && !(next.accounts && next.accounts.pending > 0)) clear();
  }

  async function refresh() {
    if (!enabled || !panel.open || reading || action) return;
    const stamp = generation;
    reading = true;
    paint();
    const reply = await api.getGeminiZrokStatus().catch(() => null);
    reading = false;
    if (stamp !== generation) {
      paint();
      if (!loaded) void refresh();
      return;
    }
    loaded = true;
    if (reply?.ok && reply.data) apply(reply.data);
    else notice ??= 'setup.geminiZrokNotReady';
    changed();
    paint();
  }

  function edit() {
    touched = true;
    notice = undefined;
    clear();
    paint();
  }
  issuer.addEventListener('input', edit);
  folder.addEventListener('change', edit);
  panel.addEventListener('toggle', () => { if (!loaded) void refresh(); });
  check.addEventListener('click', () => { notice = undefined; void refresh(); });

  stop.addEventListener('click', async () => {
    if (stop.disabled || stop.hidden) return;
    const stamp = generation;
    action = 'stop';
    clear();
    paint();
    const reply = await api.stopGeminiZrok().catch(() => null);
    action = undefined;
    if (stamp === generation) {
      notice = reply?.ok ? 'setup.geminiZrokStopped' : 'setup.geminiZrokNotReady';
      if (reply?.ok) status = { ...status, listening: false, autoResume: false, paired: false, readSucceeded: false };
    }
    changed();
    paint();
    await refresh();
  });

  type PairReply = {
    mcpUrl: string; workspaceLabel: string; clientId?: string; clientSecret?: string; pin?: string; reused?: boolean;
    setup: GeminiZrokStatus;
  };
  function showPair(pair: PairReply, route: GeminiZrokInput) {
    if (!pair.setup?.listening || !same(pair.setup.saved, route) || pair.mcpUrl !== route.issuer + '/mcp' ||
        (!pair.reused && (!pair.clientId || !pair.clientSecret || !pair.pin))) {
      notice = 'setup.geminiZrokNotReady';
      paint();
      void refresh();
      return;
    }
    apply(pair.setup);
    const row = (key: MessageKey, value: string, id: string, privateValue = false) => {
      const label = tr(key);
      return copyRow(label, value, label, { id, privateValue });
    };
    fields.append(row('setup.geminiUrl', pair.mcpUrl, 'geminiZrokMcpUrl'));
    if (!pair.reused) {
      fields.append(row('setup.geminiClientId', pair.clientId!, 'geminiZrokClient', true),
        row('setup.geminiClientSecret', pair.clientSecret!, 'geminiZrokSecret', true));
      const hint = document.createElement('p');
      hint.className = 'hint';
      hint.textContent = tr('setup.geminiZrokCodeHint');
      pin.append(hint, row('setup.geminiPin', pair.pin!, 'geminiZrokPin', true));
      pin.hidden = false;
      timer = browser?.setTimeout(() => {
        notice = 'setup.geminiZrokDetailsUnavailable';
        clear();
        paint();
      }, 300_000);
    }
    details.hidden = false;
    changed();
    paint();
  }

  verify.addEventListener('click', async () => {
    if (verify.disabled || !panel.open) return;
    const route = { issuer: issuer.value.trim(), selectedRoot: folder.value };
    const stamp = generation;
    notice = undefined;
    action = 'verify';
    clear();
    paint();
    const reply = await api.connectGeminiZrok(route).catch(() => null);
    action = undefined;
    if (stamp !== generation) {
      clear();
      paint();
      void refresh();
      return;
    }
    if (!reply?.ok) {
      const error = reply?.error ?? '';
      notice = Object.hasOwn(failures, error) ? failures[error] : 'setup.geminiFailed';
      paint();
      void refresh();
      return;
    }
    showPair(reply.data, route);
  });

  renew.addEventListener('click', async () => {
    if (renew.disabled || renew.hidden || !panel.open) return;
    const stamp = generation;
    notice = undefined;
    action = 'renew';
    clear();
    paint();
    const reply = await api.renewGeminiZrokPairing().catch(() => null);
    action = undefined;
    if (stamp !== generation) {
      clear();
      paint();
      void refresh();
      return;
    }
    if (!reply?.ok) {
      notice = 'setup.geminiZrokNotReady';
      paint();
      void refresh();
      return;
    }
    showPair(reply.data, reply.data.setup.saved!);
    await refresh();
  });

  add.addEventListener('click', async () => {
    if (add.disabled || add.hidden || !panel.open) return;
    const stamp = generation;
    notice = undefined;
    action = 'add';
    clear();
    paint();
    const reply = await api.addGeminiZrokAccount().catch(() => null);
    action = undefined;
    if (stamp !== generation) {
      clear();
      paint();
      void refresh();
      return;
    }
    if (!reply?.ok) {
      const error = reply?.error ?? '';
      notice = Object.hasOwn(failures, error) ? failures[error] : 'setup.geminiZrokNotReady';
      paint();
      void refresh();
      return;
    }
    showPair(reply.data, reply.data.setup.saved!);
    await refresh();
  });

  return {
    paint,
    listening: () => status.listening,
    sync(windows: boolean, roots: Root[], scopeKey: string) {
      if (enabled !== windows || scope !== scopeKey) {
        enabled = windows;
        scope = scopeKey;
        generation++;
        loaded = false;
        notice = undefined;
        if (status.listening) status = { ...status, scopeChanged: true, paired: false, readSucceeded: false };
        clear();
        const selected = folder.value;
        const option = (value: string, title: string) => {
          const element = document.createElement('option');
          element.value = value;
          element.textContent = title;
          return element;
        };
        folder.replaceChildren(option('', tr('setup.geminiZrokChooseFolder')),
          ...roots.filter(root => root.gemini !== undefined && root.gemini !== 'off')
            .map(root => option(root.name, '/' + root.name)));
        if ([...folder.options].some(item => item.value === selected)) folder.value = selected;
        void refresh();
      }
      paint();
    }
  };
}
