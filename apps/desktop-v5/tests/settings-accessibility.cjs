// Tests the production document and renderer with an in-memory Tauri bridge.
// Run: node --test apps/desktop-v5/tests/settings-accessibility.cjs
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const { JSDOM } = require('jsdom');

const asset = name => readFileSync(join(__dirname, '../assets', name), 'utf8');
const settle = () => new Promise(resolve => setImmediate(resolve));

async function setup(t, firstRun = false, stopped = false, options = {}) {
  const dom = new JSDOM(asset('index.html'), { runScripts: 'outside-only', pretendToBeVisual: true });
  t.after(async () => { await settle(); dom.window.close(); });
  const w = dom.window, d = w.document, calls = [];
  const root = { alias: 'demo', path: '/demo', chatgpt: true, gemini: 'off', ...options.root };
  const roots = firstRun ? [] : [root];
  let owned = !stopped, revision = 0, resolveAdd;
  const responses = {
    core_status: () => ({ owned, can_start: !owned, core: stopped ? 'not_connected' : 'running', admitted: true, profile: 'fixture' }),
    tools_state: () => ({ surfaces: [{ surface: 'core', capabilities: {} }] }),
    settings_summary: () => ({ profile: 'fixture', read_only: options.readOnly ?? false, approved_roots: roots.filter(r => r.chatgpt), connections: {} }),
    folder_list: () => ({ roots, gemini_edit_backend_supported: false, ...options.editor }),
    connections_state: () => ({ channels: [] }),
    activity_list: () => ({ running: [], history: [], revision: ++revision }),
    folder_add: () => new Promise(resolve => { resolveAdd = resolve; }),
    folder_share: ({ gemini }) => { root.gemini = gemini; },
    ...options.responses,
  };
  w.__TAURI_INTERNALS__ = { invoke: async (command, args) => {
    calls.push({ command, args });
    if (!responses[command]) throw Error('unexpected command: ' + command);
    return responses[command](args);
  } };
  w.CSS ||= {};
  w.CSS.escape ||= s => s.replace(/[^a-z0-9-]/gi, c => '\\' + c);
  const nativeInterval = w.setInterval;
  let poll;
  w.setInterval = (fn, ms) => {
    if (ms === 2000) { poll = fn; return 1; }
    return nativeInterval.call(w, fn, ms);
  };
  w.matchMedia = () => ({ matches: false });
  w.eval(asset('activity.js'));
  await settle();
  if (!firstRun) { d.querySelector('.nav-btn[data-page=home]').click(); await settle(); }
  return { d, w, calls, poll: async () => { poll(); await settle(); },
    revoke: () => { owned = false; }, finishAdd: () => resolveAdd(false) };
}

test('telemetry polls preserve rename draft/focus, but loss of ownership revokes editing', async t => {
  const { d, poll, revoke } = await setup(t);
  const folder = () => d.querySelector('#folders-body .folder');
  Array.from(folder().querySelectorAll('button')).find(b => b.textContent === 'Rename').click();
  const input = folder().querySelector('input');
  input.value = 'uncommitted-name';
  assert.equal(d.activeElement, input);
  await poll();
  assert.equal(folder().querySelector('input'), input);
  assert.equal(d.activeElement, input);
  assert.equal(input.value, 'uncommitted-name');
  revoke(); await poll();
  assert.equal(folder().querySelector('input'), null);
  assert.equal(d.querySelector('#folders-body button').disabled, true);
});

test('arrow navigation is scoped to the page buttons and leaves Gemini permissions alone', async t => {
  const { d, w, calls } = await setup(t);
  const press = (el, key, params) => el.dispatchEvent(new w.KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...params }));
  const page = () => d.querySelector('[aria-current=page]').dataset.page;
  const mode = d.querySelector('#folders-body select');
  assert.deepEqual(Array.from(mode.options, o => o.value), ['off', 'read']);
  press(mode, 'ArrowRight');
  press(d.querySelector('[role=switch]'), 'ArrowLeft');
  assert.equal(page(), 'home');
  const nav = d.querySelector('.nav-btn[data-page=home]');
  press(nav, 'ArrowRight', { altKey: true });
  assert.equal(page(), 'home');
  press(nav, 'ArrowRight');
  assert.equal(page(), 'connections');
  assert.equal(d.activeElement.dataset.page, 'connections');
  assert.ok(!calls.some(({command}) => command === 'folder_share'));
});

test('async wizard returns focus to its own Add folder unless the user navigated away', async t => {
  const { d, finishAdd } = await setup(t, true);
  const nav = page => d.querySelector('.nav-btn[data-page=' + page + ']');
  nav('connections').click(); await settle();
  const add = () => d.querySelector('[data-panel=connections] [data-focus=add-connections]');
  add().focus(); add().click(); finishAdd(); await settle();
  assert.equal(d.activeElement, add());
  add().click(); nav('home').focus(); nav('home').click(); finishAdd(); await settle();
  assert.equal(d.activeElement, nav('home'));
});

test('native picker surfaces declare the active scheme and measurable text contrast', t => {
  const dom = new JSDOM('<style></style>');
  t.after(() => dom.window.close());
  const style = dom.window.document.querySelector('style');
  style.textContent = asset('activity.css');
  const rules = [...style.sheet.cssRules];
  const rule = selector => rules.find(r => r.selectorText === selector)?.style;
  const popup = rules.find(r => r.selectorText?.includes('.folder select option'))?.style;
  assert.ok(popup);
  const luminance = hex => {
    const rgb = hex.match(/\w\w/g).map(ch => parseInt(ch,16)/255).map(v => v <= 0.04045 ? v/12.92 : ((v+0.055)/1.055)**2.4);
    return 0.2126*rgb[0]+0.7152*rgb[1]+0.0722*rgb[2];
  };
  for (const [selector, scheme] of [[':root','light'], [":root[data-theme='dark']", 'dark']]) {
    const tokens = rule(selector);
    assert.equal(tokens.getPropertyValue('color-scheme'), scheme);
    const colors = ['color','background-color'].map(prop => {
      const name = /^var\((--[a-z]+)\)$/.exec(popup.getPropertyValue(prop))[1];
      return luminance(tokens.getPropertyValue(name).slice(1));
    });
    assert.ok((Math.max(...colors)+0.05)/(Math.min(...colors)+0.05) >= 4.5);
  }
});

test('fresh setup points to the actionable Core step before the disabled folder chooser', async t => {
  const { d, calls } = await setup(t, true, true);
  const step = d.querySelector('[data-panel=connections] .step.is-current');
  assert.equal(step.querySelector('h3').textContent, 'Start Core');
  assert.equal(step.querySelector('button').disabled, false);
  assert.equal(d.querySelector('[data-focus=add-connections]').disabled, true);
  assert.ok(!calls.some(({command}) => command === 'core_start'));
});

test('owner wizard counts a Gemini-only grant from the authenticated folder editor', async t => {
  const { d } = await setup(t, false, false, { root: { chatgpt: false, gemini: 'read' } });
  d.querySelector('.nav-btn[data-page=connections]').click();
  await settle();
  const folderStep = [...d.querySelectorAll('.step')].find(s => s.querySelector('h3').textContent === 'Pick a folder to share');
  assert.ok(folderStep.classList.contains('is-done'));
  assert.match(folderStep.textContent, /1 folder/);
});

test('failed rename preserves unsaved alias and focus for the same grant, no automatic retry', async t => {
  const { d, calls } = await setup(t, false, false, { responses: { folder_rename: () => { throw 'Invalid alias'; } } });
  const folder = () => d.querySelector('#folders-body .folder');
  folder().querySelector('[data-focus=rename-demo]').click();
  folder().querySelector('input').value = 'my-draft';
  folder().querySelector('[data-focus=rename-demo]').click();
  await settle();
  const input = folder().querySelector('input');
  assert.ok(input);
  assert.equal(input.value, 'my-draft');
  assert.equal(d.activeElement, input);
  assert.equal(calls.filter(c => c.command === 'folder_rename').length, 1);
});

test('connection status check never claims provider login, preserves completed details and selects exact server name', async t => {
  const channels = [
    { channel: 'chatgpt_core', state: 'listening', request_seen: true, detail: 'Local MCP is listening' },
    { channel: 'gemini_gateway', state: 'refused', request_seen: true, detail: 'Gateway refused' },
  ];
  let fail = false;
  const { d, calls, poll } = await setup(t, false, false, { responses: {
    connections_state: () => { if (fail) throw 'Unavailable'; return { channels }; },
    tools_state: () => ({ surfaces: [{ surface: 'core', server_name: 'comgu_core', capabilities: {} }] }),
  } });
  d.querySelector('.nav-btn[data-page=connections]').click(); await settle();
  const details = d.querySelector('details[data-step=chatgpt]');
  assert.ok(details && !details.open);
  assert.match(d.querySelector('#channels-body').textContent, /not a verified live provider sign-in/);
  assert.equal(d.querySelector('details[data-step=gemini]'), null);
  details.open = true;
  const selector = details.querySelector('.field-row button');
  selector.click();
  const input = details.querySelector('input');
  assert.equal(input.value, 'comgu_core');
  assert.equal(d.activeElement, input);
  assert.equal(input.selectionEnd - input.selectionStart, 'comgu_core'.length);
  const count = calls.length;
  d.querySelector('#connections-refresh').click(); await settle();
  assert.deepEqual(calls.slice(count).map(c => c.command), ['connections_state']);
  assert.match(d.querySelector('#toast').textContent, /Channel status checked/);
  channels[0].detail = 'Status changed'; await poll();
  assert.ok(d.querySelector('details[data-step=chatgpt]').open);
  fail = true; d.querySelector('#connections-refresh').click(); await settle();
  assert.match(d.querySelector('#toast').textContent, /Channel status unavailable/);
  assert.match(d.querySelector('#connections-error').textContent, /Unavailable/);
});

test('activity shows exact Job ID and partial history, updates elapsed clock, and keeps row focus', async t => {
  const job = { id: 'job-fixture', kind: 'command', state: 'running', created_at: 1000,
    started_at: 1000, preview: 'demo', command: 'demo', output: 'fixture output' };
  let clock = 3000, revision = 1;
  const { d, w, poll } = await setup(t, false, false, { responses: {
    activity_list: () => ({ running: [{ ...job, revision }], history: [], limit: 100, truncated: true }),
    activity_detail: () => ({ ...job }),
  } });
  w.Date.now = () => clock;
  d.querySelector('.nav-btn[data-page=activity]').click(); await settle();
  assert.match(d.querySelector('#history-list').textContent, /Older jobs may not appear/);
  const input = d.querySelector('#detail-body input[readonly]');
  assert.equal(input.value, job.id);
  d.querySelector('#detail-body .field-row button').click();
  assert.equal(d.activeElement, input);
  const row = d.querySelector('#running-list .job');
  row.focus();
  const duration = () => d.querySelector('#running-list .job-side').textContent;
  assert.equal(duration(), '2s');
  clock = 8000; await poll();
  assert.equal(duration(), '7s');
  assert.equal(d.activeElement.dataset.jobId, job.id);
  revision++; await poll();
  assert.equal(d.activeElement.dataset.jobId, job.id);
});

test('an interrupted rename cannot restore editable draft after Core ownership is lost', async t => {
  let reject;
  const { d, revoke, calls } = await setup(t, false, false, { responses: {
    folder_rename: () => new Promise((resolve, fail) => { reject = fail; }),
  } });
  const folder = () => d.querySelector('#folders-body .folder');
  folder().querySelector('[data-focus=rename-demo]').click();
  folder().querySelector('input').value = 'my-draft';
  folder().querySelector('[data-focus=rename-demo]').click();
  revoke(); reject('Core stopped'); await settle();
  assert.equal(folder().querySelector('input'), null);
  assert.equal(folder().querySelector('[data-focus=rename-demo]'), null);
  assert.equal(calls.filter(c => c.command === 'folder_rename').length, 1);
});

test('Gemini labels describe the actual read-only ceiling in both locales and retain saved edit mode', async t => {
  const { d, w, calls } = await setup(t, false, false, {
    root: { gemini: 'edit' },
    responses: {
      connections_state: () => ({ channels: [{ channel: 'gemini_gateway', state: 'listening',
        detail: 'Fixture listening', request_seen: false }] }),
      tools_state: () => ({ surfaces: [{ surface: 'core', capabilities: {} },
        { surface: 'gemini', server_name: 'fixture_gemini', capabilities: { read: true, search: true },
          tools: ['read', 'find'].map(name => ({ name, live: true })) }] }),
    },
  });
  const mode = () => d.querySelector('#folders-body select');
  const nav = async page => {
    d.querySelector('.nav-btn[data-page=' + page + ']').click();
    await settle();
  };
  for (const [lang, words] of [
    ['en', { saved: /Edit \(saved\)/, limit: /writes are unavailable/, scope: /Read-only files/,
      desc: /Image viewing, file writes, commands and desktop control are unavailable/ }],
    ['th', { saved: /แก้ไข \(สิทธิ์เดิม\)/, limit: /เขียนไฟล์ผ่าน Gemini ไม่ได้/, scope: /ไฟล์แบบอ่านอย่างเดียว/,
      desc: /ยังเปิดดูรูปภาพ เขียนไฟล์ รันคำสั่ง หรือควบคุมเดสก์ท็อปผ่าน Gemini ไม่ได้/ }],
  ]) {
    const locale = d.querySelector('#locale-select');
    locale.value = lang;
    locale.dispatchEvent(new w.Event('change'));
    await nav('home');
    assert.equal(mode().value, 'edit');
    assert.match(mode().selectedOptions[0].textContent, words.saved);
    assert.match(d.getElementById(mode().getAttribute('aria-describedby')).textContent, words.limit);
    await nav('connections');
    const setup = d.querySelector('#setup-body').textContent;
    assert.match(setup, words.scope);
    assert.match(setup, words.desc);
    assert.doesNotMatch(setup, /combined Core \+ Desktop|รวม Core \+ Desktop/);
    await nav('tools');
    d.querySelector('[data-surface=gemini]').click();
    assert.match(d.querySelector('#tools-list').textContent, words.desc);
    assert.deepEqual([...d.querySelectorAll('#tools-list .tool-name')].map(n => n.textContent), ['read', 'find']);
    assert.ok(!calls.some(c => c.command === 'folder_share' || c.command === 'set_permission'));
  }

  await nav('home');
  mode().value = 'read';
  mode().dispatchEvent(new w.Event('change'));
  await settle();
  assert.equal(mode().value, 'read');
  assert.deepEqual([...mode().options].map(o => o.value), ['off','read']);
  const shares = calls.filter(c => c.command === 'folder_share');
  assert.equal(shares.length, 1);
  assert.equal(shares[0].args.gemini, 'read');
});

test('saved routing can be enabled or disabled only with owner confirmation and valid setup', async t => {
  const saved = {
    oai_tunnel: { enabled: false, saved_ready: true },
    tailscale: { enabled: false, saved_ready: false },
    zrok2: { enabled: true, saved_ready: false },
  };
  const { d, w, calls, poll, revoke } = await setup(t, false, false, {responses:{
    folder_list: () => ({roots:[], saved_providers:saved}),
    set_provider_enabled: ({name,enabled}) => {
      const key = name === 'openai_tunnel' ? 'oai_tunnel' : name;
      saved[key].enabled = enabled;
    },
  }});
  d.querySelector('.nav-btn[data-page=connections]').click();
  await settle();
  let confirmations = 0;
  w.confirm = () => { confirmations++; return false; };
  const action = id => d.querySelector('[data-focus=toggle-provider-' + id + ']');
  assert.equal(action('tailscale').disabled, true);
  assert.equal(action('oai_tunnel').disabled, false);
  assert.equal(action('zrok2').disabled, false);
  action('oai_tunnel').click();
  assert.equal(confirmations, 1);
  assert.ok(!calls.some(c => c.command === 'set_provider_enabled'));
  w.confirm = () => { confirmations++; return true; };
  action('oai_tunnel').click(); await settle();
  action('zrok2').click(); await settle();
  const actions = calls.filter(c => c.command === 'set_provider_enabled')
    .map(c => JSON.stringify(c.args));
  assert.deepEqual(actions, [
    JSON.stringify({name:'openai_tunnel', enabled:true}),
    JSON.stringify({name:'zrok2', enabled:false})
  ]);
  assert.equal(action('oai_tunnel').textContent, 'Disable saved provider');
  revoke(); await poll();
  assert.ok(!action('oai_tunnel') || action('oai_tunnel').disabled);
});

test('first-time OpenAI setup is write-only, disabled until separately enabled, and clears draft on navigation', async t => {
  const saved = {oai_tunnel:{enabled:false, saved_ready:false}};
  const { d, w, calls, poll } = await setup(t, false, false, {responses:{
    folder_list: () => ({roots:[], openai_setup_available:true, saved_providers:saved}),
    configure_openai_core: () => { saved.oai_tunnel.saved_ready = true; return true; },
  }});
  const nav = page => d.querySelector('.nav-btn[data-page=' + page + ']');
  nav('connections').click(); await settle();
  let form = d.querySelector('[data-openai-setup] form');
  form.closest('details').open = true; await settle();
  let key = form.querySelector('input[type=password]');
  key.value = 'fixture-discard';
  nav('home').click(); await settle();
  assert.equal(key.value, '');
  nav('connections').click(); await settle();
  form = d.querySelector('[data-openai-setup] form');
  form.closest('details').open = true; await settle();
  const tunnelId = 'tunnel_0123456789abcdef0123456789abcdef';
  form.querySelector('input[type=text]').value = tunnelId;
  key = form.querySelector('input[type=password]');
  key.value = 'sk-fixture-only'; key.focus();
  await poll();
  assert.equal(key.value, 'sk-fixture-only');
  w.confirm = () => false;
  form.dispatchEvent(new w.Event('submit', {bubbles:true, cancelable:true}));
  assert.ok(!calls.some(c => c.command === 'configure_openai_core'));
  w.confirm = () => true;
  form.dispatchEvent(new w.Event('submit', {bubbles:true, cancelable:true}));
  await settle();
  const setupCalls = calls.filter(c => c.command === 'configure_openai_core');
  assert.equal(setupCalls.length,1);
  assert.deepEqual(JSON.parse(JSON.stringify(setupCalls[0].args)), {tunnelId, desktopTunnelId:null, apiKey:'sk-fixture-only'});
  assert.equal(key.value,'');
  assert.ok(!d.body.textContent.includes('sk-fixture-only'));
  assert.ok(!calls.some(c => ['set_provider_enabled','core_restart','core_start'].includes(c.command)));
  assert.equal(d.querySelector('[data-focus=toggle-provider-oai_tunnel]').textContent,'Enable saved provider');
});

test('unverified credential storage has no configuration form or secret submission', async t => {
  const { d, calls } = await setup(t, false, false, {responses:{
    folder_list: () => ({roots:[], openai_setup_available:false,
      saved_providers:{oai_tunnel:{enabled:false,saved_ready:false}}}),
  }});
  d.querySelector('.nav-btn[data-page=connections]').click(); await settle();
  assert.equal(d.querySelector('[data-openai-setup]'), null);
  assert.match(d.querySelector('#setup-body').textContent, /private settings-file storage has not been verified/);
  assert.ok(!calls.some(c => c.command === 'configure_openai_core'));
});

test('collapsing the enclosing routing disclosure clears a pending key', async t => {
  const { d } = await setup(t, false, false, {responses:{
    folder_list: () => ({roots:[], openai_setup_available:true,
      saved_providers:{oai_tunnel:{enabled:false,saved_ready:false}}}),
    connections_state: () => ({channels:[{channel:'tailscale',state:'running',detail:'mapping only'}]}),
  }});
  d.querySelector('.nav-btn[data-page=connections]').click(); await settle();
  const outer = d.querySelector('details[data-step=routing]');
  outer.open = true; await settle();
  const draft = outer.querySelector('details[data-openai-setup]');
  draft.open = true; await settle();
  const key = draft.querySelector('input[type=password]');
  key.value = 'sk-unsaved-fixture';
  outer.open = false;
  outer.dispatchEvent(new d.defaultView.Event('toggle'));
  await settle();
  assert.equal(key.value,'');
  assert.equal(draft.open,false);
});


test('optional Desktop tunnel uses different ID and independent reported status with no second toggle', async t => {
  const saved = {oai_tunnel:{enabled:false, saved_ready:false, desktop_saved:false}};
  const channels = [
    {channel:'chatgpt_core',state:'listening',detail:'local only'},
    {channel:'chatgpt_desktop',state:'listening',detail:'local only'},
    {channel:'oai_tunnel',state:'running',detail:'core poll verified'},
    {channel:'oai_desktop_tunnel',state:'refused',detail:'desktop tunnel independently refused'}
  ];
  const { d,w,calls } = await setup(t, false, false, {responses:{
    folder_list: () => ({roots:[],openai_setup_available:true,saved_providers:saved}),
    configure_openai_core: () => { saved.oai_tunnel.saved_ready = true; saved.oai_tunnel.desktop_saved = true; return true; },
    connections_state: () => ({channels}),
  }});
  d.querySelector('.nav-btn[data-page=connections]').click(); await settle();
  const outer = d.querySelector('details[data-step=routing]');
  outer.open = true; await settle();
  const form = outer.querySelector('[data-openai-setup] form'); form.closest('details').open=true; await settle();
  const [core, desktop] = form.querySelectorAll('input[type=text]');
  const tunnelId='tunnel_0123456789abcdef0123456789abcdef';
  const desktopTunnelId='tunnel_abcdef0123456789abcdef0123456789';
  core.value=tunnelId; desktop.value=tunnelId;
  form.querySelector('input[type=password]').value='sk-fixture';
  w.confirm=()=>true;
  form.dispatchEvent(new w.Event('submit',{bubbles:true,cancelable:true}));
  assert.ok(!calls.some(c=>c.command==='configure_openai_core'));
  desktop.value=desktopTunnelId;
  form.dispatchEvent(new w.Event('submit',{bubbles:true,cancelable:true}));
  await settle();
  const configured=calls.find(c=>c.command==='configure_openai_core');
  assert.equal(configured.args.desktopTunnelId,desktopTunnelId);
  assert.ok(!d.querySelector('[data-focus=toggle-provider-oai_desktop_tunnel]'));
  assert.match(d.querySelector('#channels-body').textContent,/OpenAI Desktop tunnel/);
  assert.match(d.querySelector('#channels-body').textContent,/desktop tunnel independently refused/);
  assert.match(d.querySelector('#channels-count').textContent,/\/ 8/);
});

test('Unix stock Tailscale observer setup saves disabled without publishing or configuring zrok2', async t => {
  const saved = {tailscale:{enabled:false,saved_ready:false}, zrok2:{enabled:false,saved_ready:false}};
  const roots = [{alias:'project',path:'/home/fixture/project',chatgpt:true,gemini:'off'}];
  const {d,w,calls,poll} = await setup(t, false, false, {responses:{
    folder_list: () => ({roots,tailscale_setup_available:true,saved_providers:saved}),
    configure_tailscale_observer: () => { saved.tailscale.saved_ready = true; return null; },
  }});
  const nav = page => d.querySelector('.nav-btn[data-page=' + page + ']');
  nav('connections').click(); await settle();
  let draft = d.querySelector('[data-tailscale-setup]');
  assert.ok(draft);
  draft.open=true; await settle();
  let form = draft.querySelector('form');
  let issuer = form.elements.issuer;
  issuer.value='https://node.fixture.ts.net/comgu';
  form.elements.port.value='43827';
  await poll();
  assert.equal(issuer.value,'https://node.fixture.ts.net/comgu');
  w.confirm=()=>false;
  form.dispatchEvent(new w.Event('submit',{bubbles:true,cancelable:true}));
  assert.ok(!calls.some(c=>c.command==='configure_tailscale_observer'));
  w.confirm=()=>true;
  form.dispatchEvent(new w.Event('submit',{bubbles:true,cancelable:true})); await settle();
  const setupCalls = calls.filter(c=>c.command==='configure_tailscale_observer');
  assert.equal(setupCalls.length,1);
  assert.deepEqual(JSON.parse(JSON.stringify(setupCalls[0].args)),{
    issuer:'https://node.fixture.ts.net/comgu',selectedRoot:'project',localPort:43827
  });
  assert.equal(issuer.value,'');
  assert.ok(!calls.some(c=>['set_provider_enabled','core_restart','core_start'].includes(c.command)));
  assert.equal(d.querySelector('[data-focus=toggle-provider-tailscale]').textContent,'Enable saved provider');
  assert.match(d.querySelector('#setup-body').textContent,/Hosted zrok2 HTTPS setup and public proof are not supported/);
  assert.ok(!d.querySelector('[data-zrok-setup]'));
});

test('Tailscale observer setup hides when owner private Unix storage is unavailable', async t => {
  const {d,calls} = await setup(t, false, false, {responses:{
    folder_list:()=>({roots:[{alias:'project',path:'/fixture',chatgpt:true,gemini:'off'}],
      tailscale_setup_available:false,saved_providers:{tailscale:{enabled:false,saved_ready:false}}}),
  }});
  d.querySelector('.nav-btn[data-page=connections]').click(); await settle();
  assert.equal(d.querySelector('[data-tailscale-setup]'),null);
  assert.match(d.querySelector('#setup-body').textContent,/Windows stock service pipe is not yet supported/);
  assert.ok(!calls.some(c=>c.command==='configure_tailscale_observer'));
});

test('only a locally qualified Windows root offers explicit Gemini edit and labels live tools truthfully', async t => {
  let toolReported = null;
  const options = {
    root: { gemini: 'read', gemini_edit_available: true },
    editor: { gemini_edit_backend_supported: true },
    responses: {
      tools_state: () => ({ surfaces: [
        { surface: 'core', capabilities: {} },
        { surface: 'gemini', server_name: 'fixture_gemini',
          capabilities: { read: true, search: true, edit: Boolean(toolReported) },
          tools: ['read','find', ...(toolReported ? [toolReported] : [])].map(name => ({name, live:true})) },
      ] }),
      connections_state: () => ({ channels: [{ channel: 'gemini_gateway', state: 'listening',
        detail: 'Fixture listening', request_seen: false }] }),
    },
  };
  const { d, w, calls, poll } = await setup(t, false, false, options);
  const mode = () => d.querySelector('#folders-body select');
  const nav = async page => {
    d.querySelector('.nav-btn[data-page=' + page + ']').click();
    await settle();
  };
  assert.deepEqual([...mode().options].map(o => o.value), ['off','read','edit']);
  assert.equal(mode().value, 'read');
  assert.match(d.getElementById(mode().getAttribute('aria-describedby')).textContent,
    /qualifies for explicit scoped text edits/);
  assert.ok(!calls.some(c => c.command === 'folder_share'));

  // An explicit edit promotion invokes only the existing owner command.
  mode().value = 'edit';
  mode().dispatchEvent(new w.Event('change'));
  await settle();
  assert.equal(mode().value, 'edit');
  assert.equal(calls.filter(c => c.command === 'folder_share').length, 1);
  assert.equal(calls.find(c => c.command === 'folder_share').args.gemini, 'edit');
  assert.match(d.getElementById(mode().getAttribute('aria-describedby')).textContent, /Saved Edit grant/);

  await nav('connections');
  assert.match(d.querySelector('#setup-body').textContent, /not reported live/);
  assert.doesNotMatch(d.querySelector('#setup-body').textContent, /Scoped edits reported/);
  // The generic ChatGPT patch name cannot establish Gemini readiness,
  // even in a projection carrying a true edit capability.
  toolReported = 'apply_patch';
  await poll();
  assert.doesNotMatch(d.querySelector('#setup-body').textContent, /Scoped edits reported/);
  assert.match(d.querySelector('#setup-body').textContent, /No live files_patch_v1 tool/);
  toolReported = 'files_patch_v1';
  await poll();
  assert.match(d.querySelector('#setup-body').textContent, /Scoped edits reported/);
  assert.match(d.querySelector('#setup-body').textContent, /live scoped text files_patch_v1 tool/);
  assert.match(d.querySelector('#setup-body').textContent, /Each request still requires authorization/);
  await nav('tools');
  d.querySelector('[data-surface=gemini]').click();
  assert.deepEqual([...d.querySelectorAll('#tools-list .tool-name')].map(n => n.textContent), ['read','find','files_patch_v1']);

  const locale = d.querySelector('#locale-select');
  locale.value = 'th';
  locale.dispatchEvent(new w.Event('change'));
  await nav('home');
  assert.match(d.getElementById(mode().getAttribute('aria-describedby')).textContent, /บันทึกสิทธิ์แก้ไขแล้ว/);
  await nav('connections');
  assert.match(d.querySelector('#setup-body').textContent, /มีรายงานสิทธิ์แก้ไขแบบจำกัด/);
  assert.match(d.querySelector('#setup-body').textContent, /Core รายงานเครื่องมือ files_patch_v1/);
  assert.equal(calls.filter(c => c.command === 'folder_share').length, 1);

  // A global read-only update must fail closed even if stale eligibility
  // and live-tool fields are still present from earlier state.
  options.readOnly = true;
  await nav('home'); await poll();
  assert.equal(mode().value, 'edit');
  assert.match(mode().selectedOptions[0].textContent, /สิทธิ์เดิม/);
  await nav('connections');
  assert.doesNotMatch(d.querySelector('#setup-body').textContent, /มีรายงานสิทธิ์แก้ไขแบบจำกัด/);
});

test('unqualified Windows, unsupported platform, and read-only roots never offer a new edit grant', async t => {
  for (const options of [
    {root: { gemini: 'read', gemini_edit_available: false }, editor: {gemini_edit_backend_supported:true}},
    {root: { gemini: 'read', gemini_edit_available: true }, editor: {gemini_edit_backend_supported:false}},
    {root: { gemini: 'read', gemini_edit_available: true }, editor: {gemini_edit_backend_supported:true}, readOnly:true},
  ]) {
    const {d, w, calls} = await setup(t, false, false, options);
    const mode = d.querySelector('#folders-body select');
    assert.deepEqual([...mode.options].map(o => o.value), ['off','read']);
    mode.value = 'edit';
    mode.dispatchEvent(new w.Event('change'));
    await settle();
    assert.ok(!calls.some(c => c.command === 'folder_share'));
  }
});
