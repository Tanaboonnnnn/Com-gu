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
  assert.equal((details.closest('.step').textContent.match(/Add the Core connector in ChatGPT; the Desktop connector is optional\./g) || []).length, 1);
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
      desc: /No live edit tool is reported.*Image-file viewing not reported live.*Project command tools not reported live/ }],
    ['th', { saved: /แก้ไข \(สิทธิ์เดิม\)/, limit: /เขียนไฟล์ผ่าน Gemini ไม่ได้/, scope: /ไฟล์แบบอ่านอย่างเดียว/,
      desc: /ยังไม่รายงานเครื่องมือแก้ไขที่ใช้งานได้.*ยังไม่รายงานเครื่องมือเปิดไฟล์รูปภาพที่ใช้งานได้.*ยังไม่รายงานเครื่องมือรันคำสั่งในโครงการที่ใช้งานได้/ }],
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

test('Stock local Tailscale observer setup saves disabled without publishing or configuring zrok2', async t => {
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
  assert.match(d.querySelector('#setup-body').textContent,/Hosted zrok2 HTTPS setup and public proof are unavailable/);
  assert.ok(!d.querySelector('[data-zrok-setup]'));
});

test('Tailscale observer setup hides when owner private storage is unavailable', async t => {
  const {d,calls} = await setup(t, false, false, {responses:{
    folder_list:()=>({roots:[{alias:'project',path:'/fixture',chatgpt:true,gemini:'off'}],
      tailscale_setup_available:false,saved_providers:{tailscale:{enabled:false,saved_ready:false}}}),
  }});
  d.querySelector('.nav-btn[data-page=connections]').click(); await settle();
  assert.equal(d.querySelector('[data-tailscale-setup]'),null);
  assert.match(d.querySelector('#setup-body').textContent,/requires the stock local Tailscale service and verified private settings storage/);
  assert.ok(!calls.some(c=>c.command==='configure_tailscale_observer'));
});

test('only a locally qualified root offers explicit Gemini edit and labels restored tools truthfully', async t => {
  let toolReported = null, imageReported = false;
  const options = {
    root: { gemini: 'read', gemini_edit_available: true },
    editor: { gemini_edit_backend_supported: true },
    responses: {
      tools_state: () => ({ surfaces: [
        { surface: 'core', capabilities: {} },
        { surface: 'gemini', server_name: 'fixture_gemini',
          capabilities: { read: true, search: true, edit: Boolean(toolReported) },
          tools: ['read','find', ...(imageReported ? ['view_image'] : []), ...(toolReported ? [toolReported] : [])].map(name => ({name, live:true})) },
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
    /recently qualified for explicit scoped text edits/);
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
  // Only the actual Gemini projection (not the ChatGPT tool list) can
  // establish which edit or image tool is live. Generic patch is now
  // intentionally scoped to existing-file updates on authorized folders.
  toolReported = 'generic_unrecognized_patch';
  await poll();
  assert.doesNotMatch(d.querySelector('#setup-body').textContent, /Scoped edits reported/);
  assert.match(d.querySelector('#setup-body').textContent, /No live Gemini edit tool/);
  imageReported = true;
  await poll();
  assert.match(d.querySelector('#setup-body').textContent, /Core reports view_image for approved image files/);
  toolReported = 'apply_patch';
  await poll();
  assert.match(d.querySelector('#setup-body').textContent, /Scoped edits reported/);
  assert.match(d.querySelector('#setup-body').textContent, /live scoped existing-file edit tools: apply_patch/);
  assert.doesNotMatch(d.querySelector('#setup-body').textContent, /files_patch_v1/);
  toolReported = 'files_patch_v1';
  await poll();
  assert.match(d.querySelector('#setup-body').textContent, /Scoped edits reported/);
  assert.match(d.querySelector('#setup-body').textContent, /live scoped existing-file edit tools: files_patch_v1/);
  assert.match(d.querySelector('#setup-body').textContent, /Each request still requires authorization/);
  await nav('tools');
  d.querySelector('[data-surface=gemini]').click();
  assert.deepEqual([...d.querySelectorAll('#tools-list .tool-name')].map(n => n.textContent), ['read','find','view_image','files_patch_v1']);

  const locale = d.querySelector('#locale-select');
  locale.value = 'th';
  locale.dispatchEvent(new w.Event('change'));
  await nav('home');
  assert.match(d.getElementById(mode().getAttribute('aria-describedby')).textContent, /บันทึกสิทธิ์แก้ไขแล้ว/);
  await nav('connections');
  assert.match(d.querySelector('#setup-body').textContent, /มีรายงานสิทธิ์แก้ไขแบบจำกัด/);
  assert.match(d.querySelector('#setup-body').textContent, /Core รายงานเครื่องมือแก้ไขไฟล์เดิมแบบจำกัด: files_patch_v1/);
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

test('hosted zrok2 actions require reported owner support and never receive pairing credentials', async t => {
  const status = {available:true,saved_ready:false,proof_ready:false,paired:false,resumable:false};
  const roots = [{alias:'gemini-project',path:'/fixture/gemini-project',chatgpt:false,gemini:'read'},
    {alias:'other',path:'/fixture/other',chatgpt:true,gemini:'off'}];
  let allow = false;
  const {d,w,calls,poll,revoke} = await setup(t,false,false,{responses:{
    folder_list:()=>({roots,hosted_zrok:status}),
    connect_hosted_zrok:()=>{ if (allow) { status.saved_ready=true; status.proof_ready=true; } return allow; },
    show_hosted_zrok_url:()=>true,
    arm_hosted_zrok_pairing:()=>true,
    stop_hosted_zrok:()=>{ status.saved_ready=false; status.proof_ready=false; return true; },
  }});
  d.querySelector('.nav-btn[data-page=connections]').click(); await settle();
  let draft=d.querySelector('[data-zrok-hosted-setup]');
  assert.ok(draft); draft.open=true; await settle();
  let form=draft.querySelector('form');
  const issuer='https://fixture.shares.zrok.io';
  let input=form.elements.issuer;
  input.value=issuer; await poll();
  assert.equal(input.value,issuer);
  assert.ok(!d.querySelector('[data-focus=hosted-zrok-url]'));
  assert.ok(!d.querySelector('[data-focus=hosted-zrok-pair]'));
  // A native consent cancellation must not appear as successful proof.
  form.dispatchEvent(new w.Event('submit',{bubbles:true,cancelable:true})); await settle();
  assert.equal(input.value,'');
  assert.ok(!d.querySelector('[data-focus=hosted-zrok-url]'));
  assert.match(d.querySelector('#setup-body').textContent,/not currently proven/);
  allow=true;
  draft=d.querySelector('[data-zrok-hosted-setup]'); draft.open=true; await settle();
  form=draft.querySelector('form'); form.elements.issuer.value=issuer;
  form.dispatchEvent(new w.Event('submit',{bubbles:true,cancelable:true})); await settle();
  const submits=calls.filter(c=>c.command==='connect_hosted_zrok');
  assert.equal(submits.length,2);
  assert.deepEqual(JSON.parse(JSON.stringify(submits[1].args)),{issuer,selectedRoot:'gemini-project'});
  assert.ok(!d.querySelector('[data-zrok-hosted-setup]'));
  assert.match(d.querySelector('#setup-body').textContent,/public route proof succeeded/);
  assert.doesNotMatch(d.querySelector('#setup-body').textContent,/A current OAuth pairing is reported by Core|retained OAuth pairing is resumable/);
  const url=d.querySelector('[data-focus=hosted-zrok-url]');
  assert.ok(url);url.click();await settle();
  d.querySelector('[data-focus=hosted-zrok-pair]').click();await settle();
  for (const command of ['show_hosted_zrok_url','arm_hosted_zrok_pairing']) {
    const action=calls.filter(c=>c.command===command);
    assert.equal(action.length,1);
    assert.ok(!action[0].args || Object.keys(action[0].args).length===0);
  }
  assert.ok(!d.querySelector('[type=password]'));
  assert.ok(!d.body.textContent.includes(issuer));
  status.paired=true;status.resumable=true;await poll();
  assert.ok(!d.querySelector('[data-focus=hosted-zrok-pair]'));
  assert.match(d.querySelector('#setup-body').textContent,/retained OAuth pairing is resumable/);
  const stop=d.querySelector('[data-focus=hosted-zrok-stop]');
  assert.ok(stop);stop.click();await settle();
  assert.equal(calls.filter(c=>c.command==='stop_hosted_zrok').length,1);
  assert.ok(!d.querySelector('[data-focus=hosted-zrok-url]'));
  assert.ok(!calls.some(c=>['set_provider_enabled','core_restart','core_start'].includes(c.command)));
  draft=d.querySelector('[data-zrok-hosted-setup]'); draft.open=true; await settle();
  input=draft.querySelector('input');input.value=issuer;
  revoke();await poll();
  assert.equal(input.value,'');
  assert.equal(d.querySelector('[data-zrok-hosted-setup]'),null);
});

test('hosted zrok2 owner UI cannot widen a selected Gemini root or invent readiness when unavailable', async t => {
  const status={available:false,saved_ready:false,proof_ready:false,paired:false,resumable:false};
  const roots=[{alias:'one',path:'/fixture/one',chatgpt:false,gemini:'read'}];
  const {d,calls,poll}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots,hosted_zrok:status}),
    stop_hosted_zrok:()=>true,
  }});
  d.querySelector('.nav-btn[data-page=connections]').click();await settle();
  assert.equal(d.querySelector('[data-zrok-hosted-setup]'),null);
  // All status booleans may be false after a grant is revoked; a retained
  // in-process owner still needs its explicit native Stop control.
  const stop = d.querySelector('[data-focus=hosted-zrok-stop]');
  assert.ok(stop && !stop.disabled);
  stop.click(); await settle();
  assert.equal(calls.filter(c=>c.command==='stop_hosted_zrok').length,1);
  status.available=true;
  roots.push({alias:'two',path:'/fixture/two',chatgpt:false,gemini:'edit'});
  await poll();
  assert.equal(d.querySelector('[data-zrok-hosted-setup]'),null);
  assert.match(d.querySelector('#setup-body').textContent,/Exactly one currently approved Gemini workspace/);
  assert.ok(!calls.some(c=>c.command==='connect_hosted_zrok'));
});

test('hosted route refusal does not open browser, retry proof, or echo arbitrary IPC diagnostics', async t => {
  const status={available:true,saved_ready:false,proof_ready:false,paired:false,resumable:false};
  const roots=[{alias:'project',path:'/fixture/project',chatgpt:false,gemini:'read'}];
  let response='The zrok provider showed an interstitial; route remains closed.';
  const {d,w,calls}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots,hosted_zrok:status}),
    connect_hosted_zrok:()=>{throw response;},
  }});
  d.querySelector('.nav-btn[data-page=connections]').click();await settle();
  const submit=async()=>{
    const draft=d.querySelector('[data-zrok-hosted-setup]');
    draft.open=true;await settle();
    const form=draft.querySelector('form');
    form.elements.issuer.value='https://fixture.shares.zrok.io';
    form.dispatchEvent(new w.Event('submit',{bubbles:true,cancelable:true}));await settle();
  };
  await submit();
  assert.match(d.body.textContent,/provider showed an interstitial/);
  assert.equal(calls.filter(c=>c.command==='connect_hosted_zrok').length,1);
  response='unexpected IPC secret-like fixture';
  await submit();
  assert.ok(!d.body.textContent.includes(response));
  assert.equal(calls.filter(c=>c.command==='connect_hosted_zrok').length,2);
  assert.ok(!d.querySelector('[data-focus=hosted-zrok-url]'));
  assert.ok(!d.querySelector('[data-focus=hosted-zrok-pair]'));
  assert.ok(!calls.some(c=>c.command==='arm_hosted_zrok_pairing'));
});


test('Gemini Full Desktop uses explicit separate owner opt-in, exact live tools, and permits revocation without backend', async t => {
  let saved = false, available = true, consent = false;
  let names = ['read', 'find', 'observe', 'computer'];
  let rights = {screen:true,control:true,clipboard_read:true,clipboard_write:true};
  const options = {responses:{
    folder_list: () => ({roots:[], gemini_desktop_enabled:saved, gemini_desktop_available:available}),
    tools_state: () => ({surfaces:[
      {surface:'core',capabilities:{},tools:[]},
      {surface:'desktop',capabilities:rights,tools:[{name:'observe',live:true},{name:'computer',live:true}]},
      {surface:'gemini',capabilities:{read:true,search:true,...rights},tools:names.map(name=>({name,live:true}))},
    ]}),
    set_gemini_desktop: ({enabled}) => {
      if (enabled && !consent) return false;
      saved = enabled;
      return true;
    },
  }};
  const {d,w,calls,poll,revoke} = await setup(t,false,false,options);
  const nav = async page => { d.querySelector('.nav-btn[data-page='+page+']').click(); await settle(); };
  const toggle = page => d.querySelector('[data-focus=gemini-desktop-'+page+']');
  const status = page => d.getElementById('gemini-desktop-status-'+page).textContent;
  assert.equal(toggle('home').getAttribute('aria-checked'),'false');
  assert.equal(toggle('home').disabled,false);
  assert.match(status('home'), /Off · no saved Gemini Desktop grant/);
  assert.match(d.getElementById('gemini-desktop-note-home').textContent,/entire desktop.*switching windows.*clipboard.*pairing again.*revoke/i);
  assert.ok(!calls.some(c => c.command === 'set_gemini_desktop'));
  await nav('tools');
  d.querySelector('[data-surface=gemini]').click();
  assert.doesNotMatch(d.querySelector('#tools-list').textContent,/Core reports authorized Desktop tools/);
  assert.equal(d.querySelector('[data-focus=tool-control]').getAttribute('aria-pressed'),'false');

  await nav('home'); toggle('home').focus(); toggle('home').click(); await settle();
  assert.equal(saved,false); // native confirmation refused
  assert.equal(toggle('home').getAttribute('aria-checked'),'false');
  assert.equal(d.activeElement,toggle('home'));
  await nav('connections');
  assert.equal(toggle('connections').getAttribute('aria-checked'),'false');
  consent=true;
  names=['read','find','screenshot','click']; // generic tools are not Gemini's actual wire contract
  toggle('connections').click(); await settle();
  assert.equal(saved,true);
  assert.equal(toggle('connections').getAttribute('aria-checked'),'true');
  assert.match(status('connections'), /Saved on · no authorized Desktop tools reported/);
  assert.doesNotMatch(status('connections'), /Core reports authorized Desktop tools/);

  names=['read','find','observe','computer'];
  rights={screen:true,control:true,clipboard_read:true,clipboard_write:false};
  await poll();
  assert.match(status('connections'), /Core reports authorized Desktop tools: observe \(screen viewing\), computer \(foreground mouse and keyboard\), computer \(clipboard read\)/);
  assert.doesNotMatch(status('connections'),/clipboard write/);
  assert.match(status('connections'),/not proof of a live Gemini client connection/);
  await nav('tools');
  assert.match(d.querySelector('#tools-list').textContent,/Core reports authorized Desktop tools/);
  assert.equal(d.querySelector('[data-focus=tool-control]').getAttribute('aria-pressed'),'true');
  assert.equal(d.querySelector('[data-focus=tool-control]').disabled,true);
  assert.equal(d.querySelector('[data-focus=tool-clipboard_write]').getAttribute('aria-pressed'),'false');
  const locale=d.querySelector('#locale-select');
  locale.value='th'; locale.dispatchEvent(new w.Event('change'));
  await nav('connections');
  assert.match(status('connections'), /Core รายงานเครื่องมือ Desktop ที่อนุญาต/);
  assert.match(d.getElementById('gemini-desktop-note-connections').textContent,/เดสก์ท็อปทั้งหมด.*สลับหน้าต่าง.*จับคู่ใหม่.*ถอนสิทธิ์/);

  available=false; await poll();
  assert.equal(toggle('connections').disabled,false); // saved grant can always be revoked
  assert.doesNotMatch(status('connections'),/Core รายงานเครื่องมือ Desktop ที่อนุญาต/);
  assert.match(status('connections'),/ยังไม่มีระบบ Desktop/);
  toggle('connections').click(); await settle();
  assert.equal(saved,false);
  assert.equal(toggle('connections').getAttribute('aria-checked'),'false');
  assert.equal(toggle('connections').disabled,true);
  assert.deepEqual(calls.filter(c=>c.command==='set_gemini_desktop').map(c=>JSON.stringify(c.args)),
    ['{"enabled":true}','{"enabled":true}','{"enabled":false}']);
  assert.ok(!calls.some(c=>['folder_share','set_permission','set_read_only'].includes(c.command)));
  revoke(); await poll();
  assert.equal(toggle('connections'),null);
});


test('transient owner folder-list errors keep authenticated summary and last owner grants disabled; confirmed loss clears private roots', async t => {
  let owned=true, ownerBusy=false, fail=null;
  const roots=[{alias:'gemini-private',path:'/fixture/gemini-private',chatgpt:false,gemini:'read',gemini_edit_available:true}];
  const {d,poll,calls}=await setup(t,false,false,{responses:{
    core_status:()=>({owned,owner_busy:ownerBusy,can_start:false,core:'running',admitted:true,profile:'fixture'}),
    settings_summary:()=>({profile:'fixture',read_only:false,approved_roots:[],connections:{}}),
    folder_list:()=>{if(fail) throw fail;return {roots,gemini_edit_backend_supported:true,gemini_desktop_enabled:true,gemini_desktop_available:true};},
  }});
  const folders=()=>d.querySelector('#folders-body');
  assert.match(folders().textContent,/gemini-private/);
  assert.equal(folders().querySelector('select').disabled,false);
  fail='Core is busy.'; await poll();
  assert.match(folders().textContent,/gemini-private/);
  assert.match(folders().textContent,/last reported folders and grants, with editing disabled/);
  assert.equal(folders().querySelector('select').disabled,true);
  assert.equal(d.querySelector('[data-focus=gemini-desktop-home]').disabled,true);
  assert.ok(![...folders().querySelectorAll('button')].some(b=>!b.disabled));
  d.querySelector('.nav-btn[data-page=status]').click(); await settle();
  assert.match(d.querySelector('#settings-body').textContent,/fixture/);
  assert.doesNotMatch(d.querySelector('#settings-body').textContent,/Core is busy/);
  d.querySelector('.nav-btn[data-page=home]').click(); await settle();
  owned=false;ownerBusy=true;await poll();
  assert.match(folders().textContent,/gemini-private/);
  assert.equal(folders().querySelector('select').disabled,true);
  ownerBusy=false;await poll();
  assert.doesNotMatch(folders().textContent,/gemini-private/);
  assert.equal(folders().querySelector('select'),null);
  assert.equal(d.querySelector('[data-focus=gemini-desktop-home]'),null);
  owned=true;fail=null;await poll();
  assert.match(folders().textContent,/gemini-private/);
  assert.equal(folders().querySelector('select').disabled,false);
  assert.ok(!calls.some(c=>['folder_share','set_gemini_desktop'].includes(c.command)));
});

test('poll waits for fresh Core authority and discards delayed owner lists across Stop', async t => {
  let owned=true, core='running', delayCore=false, delayFolder=false, releaseCore, releaseFolder;
  const privateRoots=[{alias:'gemini-private',path:'/private-fixture',chatgpt:false,gemini:'read'}];
  const report=()=>({owned,owner_busy:false,can_start:!owned,core,admitted:true,profile:'fixture'});
  const {d,poll,calls}=await setup(t,false,false,{responses:{
    core_status:()=> delayCore ? new Promise(resolve=>{releaseCore=resolve;}) : report(),
    settings_summary:()=>({profile:'fixture',read_only:false,approved_roots:[],connections:{}}),
    folder_list:()=> delayFolder ? new Promise(resolve=>{releaseFolder=resolve;}) : {roots:privateRoots},
    core_stop:()=>{owned=false;core='not_connected';},
  }});
  const folderCalls=()=>calls.filter(c=>c.command==='folder_list').length;
  const folders=()=>d.querySelector('#folders-body');
  assert.match(folders().textContent,/gemini-private/);
  const before=folderCalls();
  delayCore=true;await poll();
  assert.equal(folderCalls(),before);
  await poll(); // coalesce, do not ask status or settings again blindly
  assert.equal(folderCalls(),before);
  delayCore=false;releaseCore(report());await settle();
  assert.equal(folderCalls(),before+1);
  delayFolder=true;await poll();
  assert.ok(releaseFolder);
  d.querySelector('#power').click();await settle();
  assert.doesNotMatch(folders().textContent,/gemini-private/);
  delayFolder=false;releaseFolder({roots:privateRoots});await settle();
  assert.doesNotMatch(folders().textContent,/gemini-private/);
  assert.equal(folders().querySelector('select'),null);
  assert.equal(calls.filter(c=>c.command==='core_stop').length,1);
});

test('invalid optional OpenAI Desktop ID shows repair hint and offers only Core confirmation', async t => {
  const saved={enabled:false,saved_ready:true,desktop_saved:false,desktop_invalid:true};
  const {d,w,calls}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots:[],saved_providers:{oai_tunnel:saved}}),
    set_provider_enabled:({enabled})=>{saved.enabled=enabled;},
  }});
  d.querySelector('.nav-btn[data-page=connections]').click();await settle();
  assert.match(d.querySelector('#setup-body').textContent,/optional Desktop tunnel ID is invalid/);
  let message;
  w.confirm=text=>{message=text;return false;};
  d.querySelector('[data-focus=toggle-provider-oai_tunnel]').click();
  assert.ok(message);
  assert.doesNotMatch(message,/both Core and Desktop|both tunnel/i);
  assert.ok(!calls.some(c=>c.command==='set_provider_enabled'));
});


function readOnlyDesktopOptions() {
  const caps = {screen:true, clipboard_read:true, control:false, clipboard_write:false,
    browse:false, search:false, read:false, metadata:false, command:false, edit:false};
  return {readOnly:true, responses:{
    tools_state:()=>({surfaces:['core','desktop','gemini'].map(surface=>({surface,capabilities:{...caps},tools:[]}))}),
    set_permission:({name,enabled})=>{
      assert.equal(enabled,false,'read-only must not enable grants');
      if (name==='desktop') for(const grant of ['screen','clipboard_read','control','clipboard_write']) caps[grant]=false;
      else caps[name]=false;
    },
  }};
}

test('read-only Home revokes an active mixed Desktop group and never enables a disabled group', async t => {
  const {d,w,calls,poll,revoke}=await setup(t,false,false,readOnlyDesktopOptions());
  const control=id=>d.querySelector('[data-focus='+id+']');
  const dispatched=button=>button.dispatchEvent(new w.MouseEvent('click',{bubbles:true,cancelable:true}));
  const desktop=control('desktop');
  assert.equal(desktop.disabled,false);
  assert.equal(desktop.getAttribute('aria-checked'),'true');
  const desc=desktop.getAttribute('aria-describedby').split(' ').map(id=>d.getElementById(id).textContent).join(' ');
  assert.match(desc,/2 of 4 permissions active under Read only/);
  assert.match(desc,/Turn off all 4 permissions.*including any currently masked by Read only/);
  for (const key of ['look','change','programs']) {
    assert.equal(control(key).disabled,true);
    control(key).click();dispatched(control(key)); // even a synthetic event is guarded
  }
  assert.equal(calls.filter(c=>c.command==='set_permission').length,0);
  const locale=d.querySelector('#locale-select');
  locale.value='th';locale.dispatchEvent(new w.Event('change'));
  assert.match(control('desktop').title,/ปิดสิทธิ์ทั้งหมด 4 รายการ.*โหมดอ่านอย่างเดียว/);
  control('desktop').click();await settle();
  assert.equal(control('desktop').getAttribute('aria-checked'),'false');
  assert.equal(control('desktop').disabled,true);
  control('desktop').click();dispatched(control('desktop'));await settle();
  assert.deepEqual(calls.filter(c=>c.command==='set_permission').map(c=>JSON.parse(JSON.stringify(c.args))),[{name:'desktop',enabled:false}]);
  revoke();await poll();
  assert.equal(control('desktop').disabled,true);
  dispatched(desktop); // detached prior owner action cannot mutate after ownership loss
  assert.equal(calls.filter(c=>c.command==='set_permission').length,1);
});

test('read-only Tools permit screen and clipboard-read revocation only under actual non-Gemini owner authority', async t => {
  const {d,w,calls,poll,revoke}=await setup(t,false,false,readOnlyDesktopOptions());
  d.querySelector('.nav-btn[data-page=tools]').click();await settle();
  const surface=id=>d.querySelector('[data-surface='+id+']');
  const chip=id=>d.querySelector('[data-focus=tool-'+id+']');
  const dispatched=button=>button.dispatchEvent(new w.MouseEvent('click',{bubbles:true,cancelable:true}));
  surface('desktop').click();
  assert.equal(chip('screen').disabled,false);
  assert.equal(chip('clipboard_read').disabled,false);
  assert.equal(chip('screen').getAttribute('aria-pressed'),'true');
  assert.match(chip('screen').title,/revoke this permission/);
  for (const key of ['control','clipboard_write','command','browse']) {
    assert.equal(chip(key).disabled,true);
    chip(key).click();dispatched(chip(key));
  }
  assert.equal(calls.filter(c=>c.command==='set_permission').length,0);
  chip('screen').click();await settle();
  assert.equal(chip('screen').disabled,true);
  dispatched(chip('screen')); // cannot reenable an inactive read grant either
  assert.equal(chip('clipboard_read').disabled,false);
  const prior=chip('clipboard_read');
  surface('gemini').click();
  assert.ok([...d.querySelectorAll('#caps-list button')].every(button=>button.disabled));
  dispatched(prior); // detached Desktop chip cannot act on Gemini page
  assert.equal(calls.filter(c=>c.command==='set_permission').length,1);
  surface('desktop').click();
  chip('clipboard_read').click();await settle();
  assert.equal(chip('clipboard_read').disabled,true);
  revoke();await poll();
  dispatched(prior);
  assert.deepEqual(calls.filter(c=>c.command==='set_permission').map(c=>JSON.parse(JSON.stringify(c.args))),[
    {name:'screen',enabled:false},{name:'clipboard_read',enabled:false}]);
});

test('Stop power remains disabled through a delayed fresh status and does not repeat the command', async t => {
  let running=true,delay=false,resolveStatus;
  const report=()=>({owned:running,owner_busy:false,can_start:!running,core:running?'running':'not_connected',admitted:true,profile:'fixture'});
  const {d,w,calls,poll}=await setup(t,false,false,{responses:{
    core_status:()=>delay?new Promise(resolve=>{resolveStatus=resolve;}):report(),
    core_stop:()=>{running=false;delay=true;},
  }});
  const power=d.querySelector('#power');
  assert.equal(power.disabled,false);
  power.click();await settle();
  assert.ok(resolveStatus);
  assert.equal(power.disabled,true);
  assert.match(d.querySelector('#power-label').textContent,/Working|Please wait|Busy/i);
  power.click();power.dispatchEvent(new w.MouseEvent('click',{bubbles:true,cancelable:true}));
  d.querySelector('.nav-btn[data-page=connections]').click();await settle();
  const wizardPower=d.querySelector('#setup-body .step-actions button');
  assert.ok(wizardPower && wizardPower.disabled);
  wizardPower.dispatchEvent(new w.MouseEvent('click',{bubbles:true,cancelable:true}));
  await poll();
  assert.equal(calls.filter(c=>c.command==='core_stop').length,1);
  assert.equal(calls.filter(c=>c.command==='core_start').length,0);
  assert.equal(power.disabled,true);
  delay=false;resolveStatus(report());await settle();
  assert.equal(power.disabled,false);
  assert.match(d.querySelector('#power-label').textContent,/Start Core/);
});

test('Start error retains power lock across a pre-command status reply and fresh read failure', async t => {
  let statusMode='ready', pendingOld, rejectFresh;
  const stopped={owned:false,owner_busy:false,can_start:true,core:'not_connected',admitted:true,profile:'fixture'};
  const {d,w,calls,poll}=await setup(t,false,true,{responses:{
    core_status:()=>statusMode==='old'?new Promise(resolve=>{pendingOld=resolve;}):statusMode==='fresh'?new Promise((_,reject)=>{rejectFresh=reject;}):stopped,
    core_start:()=>{statusMode='fresh';throw 'Core startup could not be confirmed. Check Status.';},
  }});
  const power=d.querySelector('#power');
  assert.equal(power.disabled,false);
  statusMode='old';await poll();assert.ok(pendingOld);
  power.click();await settle();
  assert.equal(power.disabled,true);
  assert.equal(calls.filter(c=>c.command==='core_start').length,1);
  pendingOld(stopped);await settle();
  assert.ok(rejectFresh);
  assert.equal(power.disabled,true); // old epoch must not restore Start
  power.dispatchEvent(new w.MouseEvent('click',{bubbles:true,cancelable:true}));
  assert.equal(calls.filter(c=>c.command==='core_start').length,1);
  statusMode='ready';rejectFresh('Core status request failed.');await settle();
  assert.equal(power.disabled,true); // no current status, no owner action
  power.dispatchEvent(new w.MouseEvent('click',{bubbles:true,cancelable:true}));
  assert.equal(calls.filter(c=>c.command==='core_start').length,1);
  await poll();
  assert.equal(power.disabled,false); // next successful exact status enables a deliberate retry
  assert.match(d.querySelector('#power-label').textContent,/Start Core/);
});


test('normal read-write owner can still enable and revoke a permission group', async t => {
  let enabled=false;
  const {d,calls}=await setup(t,false,false,{responses:{
    tools_state:()=>({surfaces:[{surface:'core',capabilities:{create:enabled,edit:enabled,move_file:enabled,delete_file:enabled}}]}),
    set_permission:args=>{assert.equal(args.name,'change');enabled=args.enabled;},
  }});
  const button=()=>d.querySelector('[data-focus=change]');
  assert.equal(button().disabled,false);
  assert.equal(button().getAttribute('aria-checked'),'false');
  button().click();await settle();
  assert.equal(button().disabled,false);
  assert.equal(button().getAttribute('aria-checked'),'true');
  button().click();await settle();
  assert.equal(button().getAttribute('aria-checked'),'false');
  assert.deepEqual(calls.filter(c=>c.command==='set_permission').map(c=>JSON.parse(JSON.stringify(c.args))),[
    {name:'change',enabled:true},{name:'change',enabled:false}]);
});

for (const [lane, command, failStatus] of [
  ['rename', 'folder_rename', false],
  ['openai', 'configure_openai_core', false],
  ['tailscale', 'configure_tailscale_observer', true],
  ['hosted zrok', 'connect_hosted_zrok', true],
]) {
  test(`owner setting reconciliation keeps power locked during concurrent render: ${lane}`, async t => {
    let holdActivity=false, releaseActivity, statusMode='ready', resolveStatus, rejectStatus;
    const report={owned:true,owner_busy:false,can_start:false,core:'running',admitted:true,profile:'fixture'};
    const roots=[{alias:'demo',path:'/fixture/demo',chatgpt:true,gemini:'read'}];
    const saved={oai_tunnel:{enabled:false,saved_ready:false},tailscale:{enabled:false,saved_ready:false}};
    const hosted={available:true,saved_ready:false,proof_ready:false,paired:false,resumable:false};
    const {d,w,calls,poll}=await setup(t,false,false,{responses:{
      core_status:()=>statusMode==='pending' ? new Promise((resolve,reject)=>{resolveStatus=resolve;rejectStatus=reject;}) : report,
      activity_list:()=>holdActivity ? new Promise(resolve=>{releaseActivity=resolve;}) : {running:[],history:[],revision:1},
      settings_summary:()=>({profile:'fixture',read_only:false,approved_roots:roots,connections:{}}),
      folder_list:()=>({roots,openai_setup_available:true,tailscale_setup_available:true,saved_providers:saved,hosted_zrok:hosted}),
      [command]:()=>{
        statusMode='pending';
        if(lane==='rename') throw 'Invalid alias';
        if(lane==='openai') saved.oai_tunnel.saved_ready=true;
        if(lane==='tailscale') throw 'Fixture provider failure';
        if(lane==='hosted zrok') hosted.proof_ready=true;
        return true;
      },
    }});
    const power=d.querySelector('#power');
    assert.equal(power.disabled,false);
    holdActivity=true;await poll();assert.ok(releaseActivity);
    if(lane==='rename') {
      d.querySelector('[data-focus=rename-demo]').click();
      d.querySelector('[data-focus=rename-input-demo]').value='unsaved-draft';
      d.querySelector('[data-focus=rename-demo]').click();
    } else {
      d.querySelector('.nav-btn[data-page=connections]').click();await settle();
      const selector=lane==='openai'?'[data-openai-setup]':lane==='tailscale'?'[data-tailscale-setup]':'[data-zrok-hosted-setup]';
      const details=d.querySelector(selector);assert.ok(details);details.open=true;await settle();
      const form=details.querySelector('form');
      if(lane==='openai') {
        form.querySelector('input[type=text]').value='tunnel_0123456789abcdef0123456789abcdef';
        form.querySelector('input[type=password]').value='fixture-key';
      } else if(lane==='tailscale') {
        form.elements.issuer.value='https://node.fixture.ts.net/comgu';
        form.elements.port.value='43827';
      } else form.elements.issuer.value='https://fixture.shares.zrok.io';
      w.confirm=()=>true;
      form.dispatchEvent(new w.Event('submit',{bubbles:true,cancelable:true}));
    }
    await settle();assert.ok(resolveStatus);
    assert.equal(calls.filter(c=>c.command===command).length,1);
    // An already in-flight poll completes independently of the status read.
    // It renders the header and wizard using the state at this instant.
    holdActivity=false;releaseActivity({running:[],history:[],revision:2});await settle();
    const headerLocked=power.disabled;
    const wizardPower=d.querySelector('#setup-body .step-actions button');
    const wizardLocked=wizardPower?.disabled;
    if(headerLocked) power.dispatchEvent(new w.MouseEvent('click',{bubbles:true,cancelable:true}));
    if(wizardLocked) wizardPower.dispatchEvent(new w.MouseEvent('click',{bubbles:true,cancelable:true}));
    assert.ok(!calls.some(c=>['core_start','core_stop','core_restart'].includes(c.command)));
    // Complete the status read in both the failing baseline and fixed version.
    statusMode='ready';
    if(failStatus) rejectStatus('Core status request failed.');
    else resolveStatus(report);
    await settle();
    assert.equal(headerLocked,true,'header must not enable from stale Core data');
    assert.equal(wizardLocked,true,'wizard must not enable from stale Core data');
    if(failStatus) {
      assert.equal(power.disabled,true,'failed reconciliation must not restore stale authority');
      assert.ok(!calls.some(c=>['core_start','core_stop','core_restart'].includes(c.command)));
      await poll();assert.equal(power.disabled,false); // fresh later status restores deliberate controls
    } else {
      assert.equal(power.disabled,false);
      if(lane==='rename') {
        const input=d.querySelector('[data-focus=rename-input-demo]');
        assert.ok(input);assert.equal(input.value,'unsaved-draft');assert.equal(d.activeElement,input);
      } else assert.match(d.querySelector('#setup-body').textContent,/Enable saved provider/);
    }
  });
}

test('Gemini project commands are independent owner opt-in, no inheritance from Edit, and revoke under read-only', async t => {
  const root = { alias:'workspace', path:'/fixture/workspace', chatgpt:true, gemini:'edit',
    gemini_edit_available:true, gemini_command:false, gemini_command_available:true, gemini_command_active:false };
  let readOnly=false, allow=false, reported=false, names=['exec_command','write_stdin'];
  const {d,w,calls,poll,revoke} = await setup(t,false,false,{ responses:{
    folder_list:()=>({roots:[root],gemini_edit_backend_supported:true}),
    settings_summary:()=>({profile:'fixture',read_only:readOnly,approved_roots:[root],connections:{}}),
    tools_state:()=>({surfaces:[{surface:'core',capabilities:{command:true},tools:names.map(name=>({name,live:true}))},
      {surface:'gemini',capabilities:{read:true,edit:true,command:reported},tools:names.map(name=>({name,live:true}))}]}),
    set_gemini_command:({alias,enabled})=>{
      assert.equal(alias,'workspace');
      if(enabled&&!allow)return false;
      root.gemini_command=enabled;
      root.gemini_command_active=enabled;
      return true;
    },
  }});
  const nav=async page=>{d.querySelector('.nav-btn[data-page='+page+']').click();await settle();};
  const toggle=()=>d.querySelector('.panel.is-active [data-focus=gemini-command-workspace]');
  const note=()=>d.getElementById(toggle().getAttribute('aria-describedby')).textContent;
  assert.equal(toggle().getAttribute('aria-pressed'),'false');
  assert.equal(toggle().disabled,false);
  assert.match(note(),/separate.*read.*write.*execute.*Windows.*network.*Linux.*IPC/is);
  assert.ok(!calls.some(c=>c.command==='set_gemini_command'));
  toggle().focus(); toggle().click(); await settle();
  assert.equal(root.gemini_command,false);
  assert.equal(toggle().getAttribute('aria-pressed'),'false');
  await nav('connections');
  assert.doesNotMatch(d.querySelector('#setup-body').textContent,/Core reports project command tools/);
  allow=true;
  await nav('home');
  toggle().click();await settle();
  assert.equal(root.gemini_command,true);
  assert.equal(toggle().getAttribute('aria-pressed'),'true');
  assert.match(note(),/Saved on/);
  await nav('connections');
  // Core tools alone cannot prove live Gemini commands.
  assert.doesNotMatch(d.querySelector('#setup-body').textContent,/Core reports project command tools/);
  reported=true;await poll();
  assert.match(d.querySelector('#setup-body').textContent,/Core reports project command tools: exec_command, write_stdin/);
  // A persisted opt-in whose physical root no longer qualifies is not a live command grant.
  root.gemini_command_active=false;await poll();
  assert.doesNotMatch(d.querySelector('#setup-body').textContent,/Core reports project command tools/);
  await nav('home');
  assert.match(note(),/Saved on · not currently qualified.*workspace changed/);
  assert.equal(toggle().disabled,false);
  root.gemini_command_active=true;await poll();
  await nav('connections');
  names=['terminal','shell'];await poll();
  assert.doesNotMatch(d.querySelector('#setup-body').textContent,/Core reports project command tools/);
  const locale=d.querySelector('#locale-select');locale.value='th';locale.dispatchEvent(new w.Event('change'));
  await nav('home');
  assert.match(note(),/สิทธิ์แยก.*อ่าน.*เขียน.*รัน.*Windows.*เครือข่าย.*Linux.*IPC/s);
  readOnly=true;root.gemini_command_available=false;root.gemini_command_active=false;await poll();
  assert.equal(toggle().disabled,false); // retained grant always revocable
  toggle().click();await settle();
  assert.equal(root.gemini_command,false);
  assert.equal(toggle().disabled,true); // cannot enable under read-only
  toggle().click();await settle();
  assert.deepEqual(calls.filter(c=>c.command==='set_gemini_command').map(c=>JSON.stringify(c.args)),
    ['{"alias":"workspace","enabled":true}','{"alias":"workspace","enabled":true}','{"alias":"workspace","enabled":false}']);
  revoke();await poll();
  assert.ok(!toggle()||toggle().disabled);
});

test('manual origin setup submits only native owner intent; details and disable are explicit', async t => {
  const mode = { setup_available:true, local_port:null, ready:false };
  const { d, calls, poll, revoke } = await setup(t, false, false, {responses:{
    folder_list: () => ({ roots:[], manual_origin:{...mode} }),
    configure_manual_origin: ({localPort}) => { mode.local_port=localPort; mode.ready=localPort!==null; return true; },
    show_manual_origin: () => true,
  }});
  d.querySelector('.nav-btn[data-page=connections]').click(); await settle();
  assert.ok(!calls.some(c=>c.command==='configure_manual_origin'));
  const field = () => d.querySelector('[data-focus=manual-origin-port]');
  field().value='1023';
  d.querySelector('[data-focus=manual-origin-enable]').click(); await settle();
  assert.ok(!calls.some(c=>c.command==='configure_manual_origin'));
  field().value='43831';
  d.querySelector('[data-focus=manual-origin-enable]').click(); await settle();
  const configure=calls.find(c=>c.command==='configure_manual_origin');
  assert.deepEqual(JSON.parse(JSON.stringify(configure.args)),{localPort:43831});
  await poll();
  assert.ok(d.querySelector('#setup-body').textContent.includes('external route unverified'));
  assert.ok(!calls.some(c=>c.command==='show_manual_origin'));
  d.querySelector('[data-focus=manual-origin-details]').click(); await settle();
  assert.equal(calls.filter(c=>c.command==='show_manual_origin').length,1);
  // No token/issuer/credentials travel back through ordinary folder_list.
  d.querySelector('[data-focus=manual-origin-disable]').click(); await settle();
  assert.equal(calls.filter(c=>c.command==='configure_manual_origin').at(-1).args.localPort,null);
  revoke(); await poll();
  assert.ok(!d.querySelector('[data-focus=manual-origin-enable]') || d.querySelector('[data-focus=manual-origin-enable]').disabled);
});

test('saved Cloudflared remains stopped until an explicit native picker/confirmation action', async t => {
  const mode = { setup_available:true, local_port:43830, ready:true,
    cloudflared_configured:true, cloudflared_setup_available:true, cloudflared_state:'stopped' };
  const { d, calls, poll } = await setup(t,false,false,{responses:{
    folder_list:()=>({roots:[],manual_origin:{...mode}}),
    configure_cloudflared_origin:({localPort})=>{assert.equal(localPort,43830);mode.cloudflared_state='starting';return true;},
    show_cloudflared_origin:()=>true,
  }});
  d.querySelector('.nav-btn[data-page=connections]').click();await settle();await poll();
  assert.match(d.querySelector('#setup-body').textContent,/requires fresh native confirmation/);
  assert.ok(!calls.some(c=>c.command==='configure_cloudflared_origin'));
  assert.ok(!calls.some(c=>c.command==='show_cloudflared_origin'));
  d.querySelector('[data-focus=cloudflared-origin-start]').click();await settle();
  const action=calls.find(c=>c.command==='configure_cloudflared_origin');
  assert.deepEqual(JSON.parse(JSON.stringify(action.args)),{localPort:43830});
  mode.cloudflared_state='ready';await poll();
  assert.match(d.querySelector('#setup-body').textContent,/helper reports ready/);
  d.querySelector('[data-focus=cloudflared-origin-details]').click();await settle();
  assert.equal(calls.filter(c=>c.command==='show_cloudflared_origin').length,1);
});
