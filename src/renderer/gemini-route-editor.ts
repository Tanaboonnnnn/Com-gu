import type { AppApi } from '../preload/index.js';
import type { MessageKey } from '../shared/i18n/index.js';
import type { GeminiRouteCheck, GeminiRouteInput, GeminiSetupStatus, Root } from '../shared/types.js';
import { $ } from './dom.js';

const routeMessages: Record<GeminiRouteCheck['state'], MessageKey> = {
  available: 'setup.geminiRouteAvailable', mapped: 'setup.geminiRouteMapped', conflict: 'setup.geminiRouteConflict',
  'not-installed': 'setup.geminiRouteMissing', 'not-running': 'setup.geminiRouteStopped',
  'wrong-host': 'setup.geminiRouteWrongHost', 'port-busy': 'setup.geminiRouteOccupied',
  invalid: 'setup.geminiRouteInvalid', unavailable: 'setup.geminiRouteUnknown'
};

type SetupUI = {
  api: AppApi;
  tr: (key: MessageKey, values?: Record<string, string | number>) => string;
  changed: () => void;
  saved: (status: GeminiSetupStatus) => void;
};

function sameRoute(route: GeminiRouteInput, other: GeminiRouteInput): boolean {
  return route.port === other.port && route.issuer === other.issuer && route.selectedRoot === other.selectedRoot;
}

// Passive status updates never start Tailscale, alter permissions or overwrite a
// draft. A probe is valid only for the exact fields and folder generation checked.
export function createGeminiRouteEditor({ api, tr, changed, saved }: SetupUI) {
  const editor = $<HTMLDetailsElement>('geminiRouteEditor');
  const folder = $<HTMLSelectElement>('geminiFolder');
  const issuer = $<HTMLInputElement>('geminiIssuer');
  const port = $<HTMLInputElement>('geminiPort');
  const check = $<HTMLButtonElement>('geminiRouteCheck');
  const save = $<HTMLButtonElement>('geminiRouteSave');
  const feedback = $('geminiRouteFeedback');
  let current: GeminiSetupStatus | null = null;
  let checked: GeminiRouteInput | undefined;
  let assessment: GeminiRouteCheck['state'] | undefined;
  let message: MessageKey | undefined;
  let generation = 0;
  let draft = false;
  let legacyFolder = false;
  let operation: 'check' | 'save' | undefined;

  const values = (): GeminiRouteInput => ({
    selectedRoot: folder.value, issuer: issuer.value.trim(), port: port.valueAsNumber
  });

  function invalidate() {
    ++generation;
    assessment = checked = message = undefined;
    operation = undefined;
  }

  function edited() {
    invalidate();
    draft = true;
    changed();
  }

  folder.addEventListener('change', edited);
  issuer.addEventListener('input', edited);
  port.addEventListener('input', edited);

  function load(status: GeminiSetupStatus | null, roots: Root[]) {
    invalidate();
    current = status;
    draft = false;
    // Home can display the selected legacy folder as enabled without a
    // provider field. That preserves the old pairing, not consent to a new one.
    legacyFolder = roots.some(root => root.name === status?.root && root.enabled !== false &&
      (!('gemini' in root) || root.gemini === undefined));
    const names = roots.filter(root => 'gemini' in root &&
      (root.gemini === 'read' || root.gemini === 'edit')).map(root => root.name);
    const options = ['', ...names].map(name => {
      const option = document.createElement('option');
      option.value = name;
      option.textContent = name ? '/' + name : tr('setup.geminiChoose');
      return option;
    });
    folder.replaceChildren(...options);
    folder.value = status?.root && names.includes(status.root) ? status.root
      : names.length === 1 && !status?.root ? names[0]! : '';
    issuer.value = status?.issuer ?? '';
    port.value = String(status?.port ?? 43827);
    editor.open = status?.state === 'missing' || status?.state === 'invalid' || status?.state === 'workspace';
  }

  function activeRoute(): GeminiRouteInput | undefined {
    if (current?.state !== 'ready' || !current.issuer || !current.port || !current.root) return;
    return { selectedRoot: current.root, issuer: current.issuer, port: current.port };
  }

  // An existing port-443 profile is supported but is not a guided Funnel.
  // Never relabel it as a conflict merely because it cannot be checked here.
  const legacy = () => !!activeRoute()?.issuer.endsWith('.ts.net');

  function paint(busy: boolean) {
    const locked = !current || busy || !!operation;
    const readOnly = locked || !!current?.listening || current?.state === 'unreadable' || current?.state === 'restart';
    folder.disabled = readOnly || folder.options.length < 2;
    if (folder.options[0]) folder.options[0].textContent = tr('setup.geminiChoose');
    $('geminiFolderHint').textContent = legacyFolder && !folder.value
      ? tr('setup.geminiInheritedFolder', { root: current?.root ?? '' }) +
        (message === 'setup.geminiRegrantFolder' ? '' : ' ' + tr('setup.geminiRegrantFolder'))
      : tr('setup.geminiGuideRoot');
    issuer.disabled = port.disabled = readOnly;
    check.disabled = locked || (current?.listening === true && !activeRoute());
    save.disabled = readOnly || !checked || !sameRoute(checked, values()) || !folder.value;
    const active = activeRoute();
    // No shell command is executed. A foreground-only suggestion is safe to
    // show *only after* listening, on this device, after checking the exact
    // unused public port. Never repoint 443 or suggest a reset.
    const publicPort = active?.issuer.match(/:(8443|10000)$/)?.[1];
    const manual = !locked && current?.listening && active && checked && sameRoute(checked, active)
      && assessment === 'available' && publicPort && Number.isInteger(active.port);
    $('geminiHandoff').hidden = !manual;
    $('geminiDestination').textContent = manual && active ? active.issuer + ' → http://127.0.0.1:' + active.port : '';
    $('geminiManualRoute').textContent = manual && active
      ? 'tailscale funnel --https=' + publicPort + ' http://127.0.0.1:' + active.port : '';
    const key = operation === 'check' ? 'setup.geminiRouteBusy' : operation === 'save' ? 'setup.geminiRouteSaving'
      : message ?? (assessment && !manual ? routeMessages[assessment] : undefined);
    feedback.hidden = !key;
    feedback.textContent = key ? tr(key) : '';
  }

  async function probe(active?: GeminiRouteInput) {
    const input = active ?? values();
    invalidate();
    if (legacy() && current?.issuer === input.issuer) {
      message = 'setup.geminiLegacyRoute';
      changed();
      return;
    }
    const request = generation;
    operation = 'check';
    changed();
    const response = Number.isInteger(input.port) && input.port >= 1024 && input.port <= 65535
      ? await api.checkGeminiRoute(input).catch(() => null)
      : { ok: true as const, data: { state: 'invalid' as const, issuer: undefined } };
    if (request !== generation) return;
    operation = undefined;
    assessment = response?.ok && response.data ? response.data.state : 'unavailable';
    // Show the address actually inspected on this device, not a guessed
    // substitute. An alternative still needs a user edit and its own check.
    if (!active && assessment === 'conflict' && response?.ok
      && response.data?.issuer?.endsWith('.ts.net:8443')
      && (!input.issuer || input.issuer === response.data.issuer)) {
      if (!input.issuer) issuer.value = response.data.issuer;
      message = 'setup.geminiRouteConflict8443';
    }
    if (response?.ok && (assessment === 'available' || assessment === 'mapped')) {
      const origin = response.data.issuer ?? input.issuer;
      if (!origin || (input.issuer && origin !== input.issuer)) {
        assessment = 'wrong-host';
      } else {
        checked = { ...input, issuer: origin };
        if (!active) {
          if (!input.issuer) issuer.value = origin;
          const currentRoute = activeRoute();
          if (!input.selectedRoot && legacyFolder && currentRoute) {
            // Do not dirty an unchanged legacy connection just because it
            // cannot appear in the explicit-grants-only picker.
            draft = checked.issuer !== currentRoute.issuer || checked.port !== currentRoute.port;
            if (draft) message = 'setup.geminiRegrantFolder';
            else if (assessment === 'available') message = 'setup.geminiLegacyReconnect';
          } else {
            draft = !currentRoute || !sameRoute(checked, currentRoute);
            if (!input.selectedRoot) message = 'setup.geminiRouteNeedRoot';
          }
        }
      }
    }
    changed();
  }

  check.addEventListener('click', () => {
    if (!check.disabled) void probe(current?.listening ? activeRoute() : undefined);
  });
  save.addEventListener('click', async () => {
    if (save.disabled || !checked || !sameRoute(checked, values())) return;
    const input = checked;
    invalidate();
    const request = generation;
    operation = 'save';
    changed();
    const reply = await api.saveGeminiRoute(input).catch(() => null);
    if (request !== generation) return;
    operation = undefined;
    if (!reply?.ok || !reply.data) {
      const error = reply?.ok === false ? reply.error : undefined;
      message = error === 'GEMINI_CANCELLED' ? 'setup.geminiCancelled'
        : error === 'GEMINI_ROUTE_INVALID' ? 'setup.geminiRouteInvalid'
        : error === 'GEMINI_ROUTE_NOT_READY' ? 'setup.geminiRouteUnknown' : 'setup.geminiRouteFailed';
      changed();
      return;
    }
    saved(reply.data);
  });

  return {
    load, invalidate, paint,
    get busy() { return !!operation; },
    get dirty() { return draft; },
    get legacy() { return legacy(); },
    get mapped() {
      const active = activeRoute();
      return assessment === 'mapped' && !!checked && !!active && sameRoute(checked, active);
    },
    verifyActive() {
      const active = activeRoute();
      if (current?.listening && active) void probe(active);
    }
  };
}
