import type { AppApi } from '../preload/index.js';
import type { MessageKey } from '../shared/i18n/index.js';
import type { GeminiRouteCheck, GeminiRouteInput, GeminiRouteReason, GeminiSetupStatus, Root } from '../shared/types.js';
import { $ } from './dom.js';

const routeMessages: Record<GeminiRouteCheck['state'], MessageKey> = {
  available: 'setup.geminiRouteAvailable', mapped: 'setup.geminiRouteMapped', conflict: 'setup.geminiRouteConflict',
  'not-installed': 'setup.geminiRouteMissing', 'not-running': 'setup.geminiRouteStopped',
  'wrong-host': 'setup.geminiRouteWrongHost', 'port-busy': 'setup.geminiRouteOccupied',
  invalid: 'setup.geminiRouteInvalid', unavailable: 'setup.geminiRouteUnknown'
};

// Only fixed, state-appropriate labels can reach the status line, even if an IPC
// reply contains an unknown reason. Never render data from Tailscale here.
const routeReasons: Record<GeminiRouteReason, { state: 'conflict' | 'unavailable'; text: MessageKey }> = {
  'foreground-443': { state: 'conflict', text: 'setup.geminiRouteForeground443' },
  'other-host-443': { state: 'conflict', text: 'setup.geminiRouteOtherHost443' },
  'incompatible-443': { state: 'conflict', text: 'setup.geminiRouteIncompatible443' },
  'private-443': { state: 'conflict', text: 'setup.geminiRoutePrivate443' },
  'root-fallback': { state: 'conflict', text: 'setup.geminiRouteRootFallback' },
  'ambiguous-mount': { state: 'conflict', text: 'setup.geminiRouteAmbiguousMount' },
  'namespace-conflict': { state: 'conflict', text: 'setup.geminiRouteNamespaceConflict' },
  'partial-namespace': { state: 'conflict', text: 'setup.geminiRoutePartialNamespace' },
  'local-port-reserved': { state: 'conflict', text: 'setup.geminiRouteReservedPort' },
  'unsupported-config': { state: 'unavailable', text: 'setup.geminiRouteUnsupportedConfig' },
  'funnel-policy': { state: 'unavailable', text: 'setup.geminiRouteFunnelPolicy' }
};

type SetupUI = {
  api: AppApi;
  tr: (key: MessageKey, values?: Record<string, string | number>) => string;
  changed: () => void;
  unverified: () => void;
  saved: (status: GeminiSetupStatus) => void;
};

function sameRoute(route: GeminiRouteInput, other: GeminiRouteInput): boolean {
  return route.port === other.port && route.issuer === other.issuer && route.selectedRoot === other.selectedRoot;
}

// Passive status updates never start Tailscale, alter permissions or overwrite a
// draft. A probe is valid only for the exact fields and folder generation checked.
export function createGeminiRouteEditor({ api, tr, changed, unverified, saved }: SetupUI) {
  const editor = $<HTMLDetailsElement>('geminiRouteEditor');
  const folder = $<HTMLSelectElement>('geminiFolder');
  const issuer = $<HTMLInputElement>('geminiIssuer');
  const port = $<HTMLInputElement>('geminiPort');
  const check = $<HTMLButtonElement>('geminiRouteCheck');
  const save = $<HTMLButtonElement>('geminiRouteSave');
  const feedback = $('geminiRouteFeedback');
  const usePath = $<HTMLButtonElement>('geminiUsePath');
  const discard = $<HTMLButtonElement>('geminiDiscardDraft');
  let current: GeminiSetupStatus | null = null;
  let checked: GeminiRouteInput | undefined;
  let assessment: GeminiRouteCheck['state'] | undefined;
  let message: MessageKey | undefined;
  let generation = 0;
  let draft = false;
  let reservationRequired = false;
  let legacyFolder = false;
  let operation: 'check' | 'save' | undefined;

  const values = (): GeminiRouteInput => ({
    selectedRoot: folder.value, issuer: issuer.value.trim(), port: port.valueAsNumber
  });

  function invalidate() {
    ++generation;
    assessment = checked = message = undefined;
    reservationRequired = false;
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
  const guided = () => !!activeRoute() && !legacy() && !legacyFolder;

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
    // A saved dedicated URL remains usable. Offer a deliberate switch without
    // disconnecting (which revokes), editing JSON or changing any grants.
    const old = activeRoute();
    const migration = $('geminiMigration');
    migration.hidden = !old || !/:(8443|10000)$/.test(old.issuer);
    usePath.disabled = migration.hidden || draft || readOnly || legacyFolder || old?.selectedRoot !== folder.value;
    discard.hidden = migration.hidden || !draft;
    discard.disabled = discard.hidden || readOnly;
    $('geminiMigrationHint').textContent = tr(current?.listening ? 'setup.geminiQuitToSwitch'
      : draft ? 'setup.geminiMigrationDraft' : legacyFolder ? 'setup.geminiRegrantFolder' : 'setup.geminiMigrationHint');
    check.disabled = locked || (current?.listening === true && !activeRoute());
    save.disabled = readOnly || reservationRequired || !checked || !sameRoute(checked, values()) || !folder.value;
    $('geminiPublication').hidden = !guided() || !!current?.listening || draft;
    const key = operation === 'check' ? 'setup.geminiRouteBusy' : operation === 'save' ? 'setup.geminiRouteSaving'
      : message ?? (assessment ? routeMessages[assessment] : undefined);
    feedback.hidden = !key;
    const text = key ? tr(key) : '';
    if (feedback.textContent !== text) feedback.textContent = text;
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
      : { ok: true as const, data: { state: 'invalid' as const, issuer: undefined, foreground: undefined } };
    if (request !== generation) return;
    operation = undefined;
    const data = response?.ok ? response.data : undefined;
    assessment = data?.state ?? 'unavailable';
    const reason = data?.reason;
    if (typeof reason === 'string' && Object.hasOwn(routeReasons, reason) && routeReasons[reason].state === assessment)
      message = routeReasons[reason].text;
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
        reservationRequired = assessment === 'available' && data?.reservationRequired === true && origin.endsWith('.ts.net/comgu');
        if (reservationRequired && input.selectedRoot) message = 'setup.geminiRouteReservation';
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
    if (!current?.listening && response?.ok && response.data?.foreground && !legacyFolder)
      message = 'setup.geminiExternalFunnel';
    if (active && guided() && assessment !== 'mapped') {
      if (assessment === 'available') message = 'setup.geminiLostFunnel';
      unverified();
    }
    changed();
  }

  check.addEventListener('click', () => {
    if (!check.disabled) void probe(current?.listening ? activeRoute() : undefined);
  });
  async function saveChecked() {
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
  }
  save.addEventListener('click', () => void saveChecked());
  discard.addEventListener('click', () => {
    const old = activeRoute();
    if (!old || discard.disabled || !draft) return;
    invalidate();
    // Restore only the visible draft. No save, reconnect, or pairing change.
    folder.value = Array.from(folder.options).some(option => option.value === old.selectedRoot) ? old.selectedRoot : '';
    issuer.value = old.issuer;
    port.value = String(old.port);
    draft = false;
    changed();
    (usePath.disabled ? check : usePath).focus();
  });
  usePath.addEventListener('click', async () => {
    const old = activeRoute();
    if (!old || usePath.disabled || !sameRoute(old, values())) return;
    // Do not reuse the port of a manual/background rule. Derive the actual
    // self address through Check. Never save if that response is superseded.
    issuer.value = '';
    port.value = String(old.port === 43828 ? 43829 : 43828);
    draft = true;
    const request = generation + 1;
    await probe();
    if (request !== generation) return;
    if (!checked?.issuer.endsWith('.ts.net/comgu') || save.disabled) {
      editor.open = true;
      return;
    }
    await saveChecked();
  });

  return {
    load, invalidate, paint,
    get busy() { return !!operation; },
    get dirty() { return draft; },
    get reservationDraft() {
      return draft && reservationRequired && !operation && !current?.listening &&
        (current?.state === 'ready' || current?.state === 'missing') && checked?.selectedRoot &&
        sameRoute(checked, values()) ? checked : undefined;
    },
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
