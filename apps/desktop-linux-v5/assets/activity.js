(() => {
  'use strict';

  const invoke = (command, args) => {
    const internals = window.__TAURI_INTERNALS__;
    if (!internals || typeof internals.invoke !== 'function') {
      return Promise.reject(new Error('Desktop bridge unavailable'));
    }
    return internals.invoke(command, args);
  };

  const stateLabels = {
    queued: 'Queued',
    running: 'Running',
    succeeded: 'Succeeded',
    failed: 'Failed',
    cancelled: 'Cancelled',
    timed_out: 'Timed out',
    interrupted: 'Interrupted',
  };

  const coreStateLabels = {
    running: 'Core running',
    not_connected: 'Core not connected',
    token_unavailable: 'Control token unavailable',
    refused: 'Core refused the status request',
    unavailable: 'Core status unavailable',
    no_profile: 'No profile admitted',
  };

  const elements = {
    connection: document.getElementById('connection'),
    refresh: document.getElementById('refresh'),
    error: document.getElementById('activity-error'),
    runningList: document.getElementById('running-list'),
    runningCount: document.getElementById('running-count'),
    historyList: document.getElementById('history-list'),
    historyCount: document.getElementById('history-count'),
    detail: document.getElementById('detail'),
    detailTitle: document.getElementById('detail-title'),
    detailBody: document.getElementById('detail-body'),
    navButtons: [...document.querySelectorAll('.nav-btn')],
    panels: [...document.querySelectorAll('.panel')],
    statusError: document.getElementById('status-error'),
    statusCore: document.getElementById('status-core'),
    statusMessage: document.getElementById('status-message'),
    statusAdmission: document.getElementById('status-admission'),
    statusLease: document.getElementById('status-lease'),
    statusStorage: document.getElementById('status-storage'),
    statusVersion: document.getElementById('status-version'),
    statusCoreVersion: document.getElementById('status-core-version'),
    startCore: document.getElementById('start-core'),
    stopCore: document.getElementById('stop-core'),
    statusActionResult: document.getElementById('status-action-result'),
    statusStartNote: document.getElementById('status-start-note'),
    connectionsCore: document.getElementById('connections-core'),
    connectionsCoreMessage: document.getElementById('connections-core-message'),
    profilePath: document.getElementById('profile-path'),
    profileAdmission: document.getElementById('profile-admission'),
  };

  let currentPage = 'activity';
  let selectedId = null;
  let selectedState = null;
  let refreshing = false;
  let hasLoaded = false;
  let detailRequest = 0;
  let statusRequest = 0;
  let stopping = false;

  function setConnection(kind, text) {
    elements.connection.dataset.state = kind;
    elements.connection.textContent = text;
  }

  function showError(message) {
    if (!message) {
      elements.error.hidden = true;
      elements.error.textContent = '';
      return;
    }
    elements.error.hidden = false;
    elements.error.textContent = message;
  }

  function showStatusError(message) {
    if (!message) {
      elements.statusError.hidden = true;
      elements.statusError.textContent = '';
      return;
    }
    elements.statusError.hidden = false;
    elements.statusError.textContent = message;
  }

  function formatTime(ms) {
    if (typeof ms !== 'number' || !Number.isFinite(ms)) return '';
    const date = new Date(ms);
    const now = new Date();
    const time = date.toLocaleTimeString([], {
      hour: '2-digit',
      minute: '2-digit',
      second: '2-digit',
    });
    return date.toDateString() === now.toDateString()
      ? time
      : `${date.toLocaleDateString()} ${time}`;
  }

  function formatElapsed(startedAt) {
    if (typeof startedAt !== 'number' || !Number.isFinite(startedAt)) return '';
    const seconds = Math.max(0, Math.floor((Date.now() - startedAt) / 1000));
    if (seconds < 60) return `${seconds}s`;
    const minutes = Math.floor(seconds / 60);
    if (minutes < 60) return `${minutes}m ${seconds % 60}s`;
    const hours = Math.floor(minutes / 60);
    return `${hours}h ${minutes % 60}m`;
  }

  function stateBadge(state) {
    const badge = document.createElement('span');
    badge.className = `job-state state-${state}`;
    const dot = document.createElement('span');
    dot.className = 'job-dot';
    dot.setAttribute('aria-hidden', 'true');
    badge.append(dot, document.createTextNode(stateLabels[state] || state));
    return badge;
  }

  function jobRow(job, section) {
    const row = document.createElement('button');
    row.type = 'button';
    row.className = 'job-row';
    row.dataset.jobId = job.id;
    row.setAttribute('role', 'listitem');
    row.setAttribute('aria-pressed', job.id === selectedId ? 'true' : 'false');
    if (job.id === selectedId) row.classList.add('is-selected');

    const top = document.createElement('span');
    top.className = 'job-row-top';
    top.append(stateBadge(job.state));

    const id = document.createElement('span');
    id.className = 'job-id';
    id.textContent = job.id;
    top.append(id);

    const kind = document.createElement('span');
    kind.className = 'job-kind';
    kind.textContent = job.kind;
    top.append(kind);

    const when = document.createElement('span');
    when.className = 'job-when';
    if (section === 'running') {
      when.textContent = job.started_at
        ? `started ${formatTime(job.started_at)} · ${formatElapsed(job.started_at)}`
        : `queued ${formatTime(job.created_at)}`;
    } else {
      when.textContent = job.finished_at
        ? `finished ${formatTime(job.finished_at)}`
        : formatTime(job.created_at);
    }
    top.append(when);
    row.append(top);

    const preview = document.createElement('span');
    preview.className = 'job-preview';
    preview.textContent = job.preview || '(no command)';
    row.append(preview);

    if (section === 'history' && job.outcome_code) {
      const outcome = document.createElement('span');
      outcome.className = 'job-outcome';
      outcome.textContent = job.outcome_code;
      row.append(outcome);
    }

    row.addEventListener('click', () => selectJob(job.id, job.state));
    return row;
  }

  function renderList(container, jobs, section, emptyText) {
    container.replaceChildren();
    if (!jobs.length) {
      const empty = document.createElement('p');
      empty.className = 'empty';
      empty.textContent = emptyText;
      container.append(empty);
      return;
    }
    for (const job of jobs) container.append(jobRow(job, section));
  }

  function renderListData(data) {
    hasLoaded = true;
    elements.runningCount.textContent = String(data.running.length);
    elements.historyCount.textContent = String(data.history.length);
    renderList(elements.runningList, data.running, 'running', 'No job is running.');
    renderList(elements.historyList, data.history, 'history', 'No finished jobs yet.');
  }

  function detailField(label, value) {
    const wrap = document.createElement('div');
    wrap.className = 'detail-field';
    const term = document.createElement('dt');
    term.textContent = label;
    const desc = document.createElement('dd');
    desc.textContent = value;
    wrap.append(term, desc);
    return wrap;
  }

  function renderDetail(job) {
    elements.detailTitle.textContent = `Job ${job.id}`;
    elements.detailBody.replaceChildren();

    const meta = document.createElement('dl');
    meta.className = 'detail-meta';
    meta.append(detailField('State', stateLabels[job.state] || job.state));
    meta.append(detailField('Kind', job.kind));
    if (job.outcome_code) meta.append(detailField('Outcome', job.outcome_code));
    meta.append(detailField('Created', formatTime(job.created_at)));
    if (job.started_at) meta.append(detailField('Started', formatTime(job.started_at)));
    if (job.finished_at) meta.append(detailField('Finished', formatTime(job.finished_at)));
    elements.detailBody.append(meta);

    const commandTitle = document.createElement('h3');
    commandTitle.textContent = 'Command';
    const command = document.createElement('pre');
    command.className = 'detail-pre';
    command.textContent = job.command || '(empty)';
    elements.detailBody.append(commandTitle, command);
    if (job.command_truncated) {
      const note = document.createElement('p');
      note.className = 'detail-note';
      note.textContent = 'Command truncated for display.';
      elements.detailBody.append(note);
    }

    const outputTitle = document.createElement('h3');
    outputTitle.textContent = 'Output';
    const output = document.createElement('pre');
    output.className = 'detail-pre';
    output.textContent = job.output || '(no output recorded)';
    elements.detailBody.append(outputTitle, output);
  }

  function renderDetailMessage(message) {
    elements.detailBody.replaceChildren();
    const paragraph = document.createElement('p');
    paragraph.className = 'empty';
    paragraph.textContent = message;
    elements.detailBody.append(paragraph);
  }

  async function loadDetail(id) {
    const request = ++detailRequest;
    try {
      const job = await invoke('activity_detail', { id });
      if (request !== detailRequest) return;
      selectedState = job.state;
      renderDetail(job);
    } catch (error) {
      if (request !== detailRequest) return;
      renderDetailMessage(typeof error === 'string' ? error : 'Job detail unavailable.');
    }
  }

  function selectJob(id, state) {
    selectedId = id;
    selectedState = state;
    for (const row of document.querySelectorAll('.job-row')) {
      const selected = row.dataset.jobId === id;
      row.classList.toggle('is-selected', selected);
      row.setAttribute('aria-pressed', selected ? 'true' : 'false');
    }
    elements.detailTitle.textContent = `Job ${id}`;
    renderDetailMessage('Loading job detail…');
    loadDetail(id);
    if (window.matchMedia('(max-width: 760px)').matches) {
      elements.detail.scrollIntoView({ block: 'start', behavior: 'smooth' });
    }
  }

  async function refreshActivity() {
    if (refreshing) return;
    refreshing = true;
    try {
      const data = await invoke('activity_list');
      renderListData(data);
      setConnection('live', 'Live');
      showError('');
      if (selectedId) {
        const selected = [...data.running, ...data.history].find(
          (job) => job.id === selectedId,
        );
        if (selected && selected.state !== selectedState) {
          selectedState = selected.state;
          loadDetail(selectedId);
        }
      }
    } catch (error) {
      const message = typeof error === 'string' ? error : 'Activity unavailable.';
      setConnection('offline', 'Core unavailable');
      showError(message);
      if (!hasLoaded) {
        renderList(elements.runningList, [], 'running', 'Activity unavailable.');
        renderList(elements.historyList, [], 'history', 'Activity unavailable.');
      }
    } finally {
      refreshing = false;
    }
  }

  function setStatusBadge(element, state, text) {
    if (!element) return;
    element.dataset.state = state;
    element.textContent = text;
  }

  function admissionText(data) {
    if (!data.admitted) {
      return 'No profile admitted. Launch with --profile <path>.';
    }
    switch (data.core) {
      case 'running':
        return 'Admitted: the Core answered the authenticated status request.';
      case 'not_connected':
        return 'Admitted: the profile passed v5-only admission, but no Core owner answered.';
      case 'token_unavailable':
        return 'Admitted: the profile passed v5-only admission; the control token is unavailable.';
      case 'refused':
        return 'Admitted: the profile passed v5-only admission; Core refused the status request.';
      default:
        return `Admitted: the profile passed v5-only admission; the last status request failed: ${data.message || 'Core status unavailable.'}`;
    }
  }

  function renderStartNote(platform) {
    if (!elements.statusStartNote) return;
    elements.statusStartNote.textContent = platform === 'windows'
      ? 'Start Core is not available from this desktop shell. On Windows the Core entry owns startup (path-based owner start is unsupported).'
      : 'Start Core is not available from this desktop shell. Use comgu start --profile <path> or the Core entry to start Core.';
  }

  function renderStatus(data) {
    const state = data.core;
    const label = coreStateLabels[state] || 'Core status unavailable';
    setStatusBadge(elements.statusCore, state, label);
    elements.statusMessage.textContent = data.message || '';
    elements.statusAdmission.textContent = data.admitted
      ? 'Admitted (v5-only profile)'
      : 'Not admitted — no profile supplied';
    elements.statusLease.textContent = data.lease || 'not reported';
    elements.statusStorage.textContent = data.storage || 'not reported';
    elements.statusVersion.textContent = data.version || '—';
    elements.statusCoreVersion.textContent = 'not reported by Core yet';
    elements.startCore.disabled = true;
    elements.stopCore.disabled = state !== 'running' || stopping;
    renderStartNote(data.platform);
    setStatusBadge(elements.connectionsCore, state, label);
    elements.connectionsCoreMessage.textContent = data.message || '';
    elements.profilePath.textContent = data.profile || 'not set — launch with --profile <path>';
    elements.profileAdmission.textContent = admissionText(data);
    if (state === 'running') {
      setConnection('live', 'Live');
    } else if (state === 'no_profile') {
      setConnection('offline', 'No profile');
    } else {
      setConnection('offline', 'Core unavailable');
    }
    showStatusError('');
  }

  async function refreshStatus() {
    const request = ++statusRequest;
    try {
      const data = await invoke('core_status');
      if (request !== statusRequest) return;
      renderStatus(data);
    } catch (error) {
      if (request !== statusRequest) return;
      const message = typeof error === 'string' ? error : 'Core status unavailable.';
      setStatusBadge(elements.statusCore, 'unavailable', 'Core status unavailable');
      elements.statusMessage.textContent = message;
      elements.statusAdmission.textContent = 'Unavailable';
      elements.statusLease.textContent = '—';
      elements.statusStorage.textContent = '—';
      elements.statusVersion.textContent = '—';
      elements.statusCoreVersion.textContent = 'not reported by Core yet';
      elements.startCore.disabled = true;
      elements.stopCore.disabled = true;
      setStatusBadge(elements.connectionsCore, 'unavailable', 'Core status unavailable');
      elements.connectionsCoreMessage.textContent = message;
      elements.profilePath.textContent = 'unavailable';
      elements.profileAdmission.textContent = `Last request failed: ${message}`;
      setConnection('offline', 'Core unavailable');
      showStatusError(message);
    }
  }

  async function stopCore() {
    if (stopping) return;
    stopping = true;
    elements.stopCore.disabled = true;
    showStatusError('');
    elements.statusActionResult.textContent = 'Requesting stop…';
    try {
      await invoke('core_stop');
      elements.statusActionResult.textContent = 'Stop requested.';
    } catch (error) {
      const message = typeof error === 'string' ? error : 'Stop request failed.';
      elements.statusActionResult.textContent = '';
      showStatusError(message);
    } finally {
      stopping = false;
      refreshStatus();
    }
  }

  function refreshActive() {
    if (currentPage === 'activity') {
      refreshActivity();
      if (selectedId) loadDetail(selectedId);
    } else {
      refreshStatus();
    }
  }

  function showPage(page) {
    currentPage = page;
    for (const panel of elements.panels) {
      panel.classList.toggle('is-active', panel.dataset.panel === page);
    }
    for (const button of elements.navButtons) {
      const selected = button.dataset.page === page;
      button.classList.toggle('is-sel', selected);
      if (selected) {
        button.setAttribute('aria-current', 'page');
      } else {
        button.removeAttribute('aria-current');
      }
    }
    refreshActive();
  }

  for (const button of elements.navButtons) {
    button.addEventListener('click', () => showPage(button.dataset.page));
  }

  elements.refresh.addEventListener('click', () => refreshActive());
  elements.stopCore.addEventListener('click', () => stopCore());

  document.addEventListener('visibilitychange', () => {
    if (!document.hidden) refreshActive();
  });

  refreshActive();
  window.setInterval(() => {
    if (!document.hidden) refreshActive();
  }, 2000);
})();
