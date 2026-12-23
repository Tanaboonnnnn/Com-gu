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
  };

  let selectedId = null;
  let selectedState = null;
  let refreshing = false;
  let hasLoaded = false;
  let detailRequest = 0;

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

  async function refresh() {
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

  elements.refresh.addEventListener('click', () => {
    refresh();
    if (selectedId) loadDetail(selectedId);
  });

  document.addEventListener('visibilitychange', () => {
    if (!document.hidden) refresh();
  });

  refresh();
  window.setInterval(() => {
    if (!document.hidden) refresh();
  }, 2000);
})();
