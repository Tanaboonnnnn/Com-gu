import type { DeviceAction, LogEntry } from '../shared/types.js';
import type { MessageKey } from '../shared/i18n/index.js';
import { el } from './dom.js';

type Text = (key: MessageKey, fields?: Record<string, string | number>) => string;
const sources = { core: 'ComGu Core', desktop: 'ComGu Desktop', gemini: 'Gemini' } as const;
const shellLabels = { powershell: 'PowerShell', cmd: 'CMD', bash: 'Bash', sh: 'sh', zsh: 'Zsh' } as const;
const states: Record<DeviceAction['phase'], MessageKey> = {
  launch_unconfirmed: 'activity.launchUnconfirmed', running: 'activity.running', exited: 'activity.exited',
  completed: 'activity.completed', not_started: 'activity.notStarted', failed: 'activity.failed',
  unknown: 'activity.outcomeUnknown'
};
const tools: Record<DeviceAction['action'], MessageKey> = {
  exec_command: 'activity.command', write_stdin: 'activity.terminalInput',
  apply_patch: 'activity.patch', files_patch_v1: 'activity.patch', read: 'activity.read',
  find: 'activity.search', view_image: 'activity.readImage', observe: 'activity.observe', computer: 'activity.desktopInput'
};

export function runningReceipt(action: DeviceAction): boolean {
  return action.phase === 'running' || action.phase === 'launch_unconfirmed';
}

/** Update an existing row without injecting caller content or exposing any execution control. */
export function paintDeviceReceipt(row: HTMLElement, entry: LogEntry, tr: Text): void {
  const action = entry.deviceAction!;
  const { id, phase, source, shell, launcher, actor, exitCode, signal, startedAt, elapsedMs,
    changedFiles, requested, batchSize } = action;
  const when = new Date(entry.time);
  const time = document.createElement('time');
  time.dateTime = when.toISOString();
  time.textContent = when.toLocaleTimeString();
  row.dataset.deviceAction = String(id);
  row.dataset.devicePhase = phase;
  row.classList.toggle('bad', entry.level !== 'info');
  const what = el('span', 'what', `#${id} ${tr(tools[action.action])}`);
  const headline = el('span', 'device-state', tr(states[phase]));
  const isCommand = action.action === 'exec_command';
  const request = requested ? tr('activity.commandPreview', { command: requested })
    : batchSize ? tr('activity.commandBatch', { count: batchSize })
    : isCommand ? tr('activity.commandHidden') : '';
  const outcome = [
    exitCode === undefined ? '' : tr('activity.exitCode', { code: exitCode }),
    signal === undefined ? '' : tr('activity.signal', { signal })
  ];
  const origin = [
    sources[source], actor ?? tr('activity.unknownActor'),
    shell && launcher === 'sandbox' ? tr('activity.sandboxLauncher', { shell: shellLabels[shell] }) : shell && shellLabels[shell]
  ];
  const info = [
    // Keep the observed run result and the redacted request next to the status,
    // ahead of provenance that can otherwise bury the exit code in a narrow row.
    ...(isCommand ? [...outcome, request, ...origin] : [...origin, request, ...outcome]),
    startedAt !== undefined && !runningReceipt(action) ? tr('activity.startedTime', { time: new Date(startedAt).toLocaleTimeString() }) : '',
    elapsedMs === undefined ? '' : elapsedMs < 1000 ? elapsedMs + ' ms' : (elapsedMs / 1000).toFixed(1) + ' s',
    changedFiles !== undefined ? tr('activity.filesObserved', { count: changedFiles })
      : action.action === 'exec_command' && phase !== 'not_started' ? tr('activity.filesUnknown') : ''
  ].filter(Boolean);
  const detail = el('span', 'rest');
  detail.append(headline, document.createTextNode(' · ' + info.join(' · ')));
  row.replaceChildren(time, what, detail);
}
