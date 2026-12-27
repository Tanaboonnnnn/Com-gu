// Tests the production document and renderer with an in-memory Tauri bridge.
// Run: node --test apps/desktop-v5/tests/settings-accessibility.cjs
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const { JSDOM } = require('jsdom');

const asset = name => readFileSync(join(__dirname, '../assets', name), 'utf8');
const settle = () => new Promise(resolve => setImmediate(resolve));

// Independent cards never write route selection. Open exactly the native disclosure.
function chooseRoute(d,route) {
  assert.equal(d.querySelector('#setup-route'),null);
  const panel=d.querySelector(({zrok2:'#geminiZrokSetup',tailscale:'#geminiRouteEditor',manual:'#setup-advanced',oai_tunnel:'#wizard',openai:'#wizard'})[route]);
  assert.ok(panel, 'Setup control for '+route);
  if(panel.tagName==='DETAILS')panel.open=true;
  return panel;
}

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
    desktop_display_preferences:()=>({locale:"en",theme:"dark"}),
    set_desktop_display_preferences:({locale,theme})=>({locale,theme}),
    desktop_preferences:()=>({autostart_available:false,tray_available:false}),
    owner_activity_snapshot:()=>({events:[],truncated:false,revision:"fixture-receipts"}),
    owner_health_snapshot:()=>({uptime_ms:0,last_verified_link_ms:null,last_chatgpt_call_ms:null,calls:0,errors:0}),
    owner_run_checks:()=>({checked_at_ms:1,checks:[]}),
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
  // jsdom has the dialog element but may not implement its top-layer methods.
  // Give this DOM-only suite the same open/close event contract as WebKit/WebView2.
  const dialog = w.HTMLDialogElement.prototype;
  dialog.showModal ||= function() { this.open = true; };
  dialog.close ||= function() { this.open = false; this.dispatchEvent(new w.Event('close')); };
  w.TextEncoder ||= TextEncoder;
  w.CSS ||= {};
  w.CSS.escape ||= s => s.replace(/[^a-z0-9-]/gi, c => '\\' + c);
  const nativeTimeout = w.setTimeout;
  let poll;
  const pollDelays = [];
  w.setTimeout = (fn, ms) => {
    if (ms === 5000 || ms === 2000) { poll = fn; pollDelays.push(ms); return 1; }
    return nativeTimeout.call(w, fn, ms);
  };
  w.matchMedia = () => ({ matches: false });
  w.eval(asset('activity.js'));
  await settle();
  if (firstRun) { d.querySelector('.nav-btn[data-page=connections]').click(); await settle(); }
  return { d, w, calls, pollDelays, poll: async () => { poll(); await settle(); },
    revoke: () => { owned = false; }, finishAdd: () => resolveAdd(false) };
}

test('telemetry polls preserve rename draft/focus, but loss of ownership revokes editing', async t => {
  const { d, poll, revoke, calls } = await setup(t);
  const folder = () => d.querySelector('#folders-body .folder');
  Array.from(folder().querySelectorAll('button')).find(b => b.textContent === 'Rename').click();
  const input = folder().querySelector('[data-focus=rename-input-demo]');
  input.value = 'uncommitted-name';
  assert.equal(d.activeElement, input);
  await poll();
  assert.equal(folder().querySelector('[data-focus=rename-input-demo]'), input);
  assert.equal(d.activeElement, input);
  assert.equal(input.value, 'uncommitted-name');
  revoke(); await poll();
  assert.equal(folder().querySelector('[data-focus=rename-input-demo]'), null);
  // The denied owner projection removes alias edit/rename controls entirely.
  assert.equal(folder().querySelector('[data-focus^=rename-]'),null);
  assert.equal(folder().querySelectorAll('button:not(:disabled),input:not(:disabled),select:not(:disabled)').length,0);
  const add=d.querySelector('#home-add-folder');assert.equal(add.disabled,true);add.click();await settle();
  assert.equal(calls.filter(c=>['folder_add','folder_rename','folder_share'].includes(c.command)).length,0);
});

test('arrow navigation is scoped to the page buttons and leaves Gemini permissions alone', async t => {
  const { d, w, calls } = await setup(t);
  const press = (el, key, params) => el.dispatchEvent(new w.KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...params }));
  const page = () => d.querySelector('[aria-current=page]').dataset.page;
  const mode = d.querySelector('#folders-body [data-focus=gemini-demo]');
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
  const rule=(selector,prop)=>rules.filter(r=>r.selectorText===selector&&r.style.getPropertyValue(prop)).at(-1)?.style;
  const popup = rules.find(r => r.selectorText?.includes('.folder select option'))?.style;
  assert.ok(popup);
  const luminance = hex => {
    const rgb = hex.match(/\w\w/g).map(ch => parseInt(ch,16)/255).map(v => v <= 0.04045 ? v/12.92 : ((v+0.055)/1.055)**2.4);
    return 0.2126*rgb[0]+0.7152*rgb[1]+0.0722*rgb[2];
  };
  for (const [selector, scheme] of [[':root','light'], [":root[data-theme='dark']", 'dark']]) {
    assert.equal(rule(selector,'color-scheme').getPropertyValue('color-scheme'),scheme);
    const colors = ['color','background-color'].map(prop => {
      const name = /^var\((--[a-z]+)\)$/.exec(popup.getPropertyValue(prop))[1];
      return luminance(rule(selector,name).getPropertyValue(name).trim().slice(1));
    });
    assert.ok((Math.max(...colors)+0.05)/(Math.min(...colors)+0.05) >= 4.5);
  }
});

test('fresh setup points to the actionable Core step before the disabled folder chooser', async t => {
  const { d, calls } = await setup(t, true, true);
  const start=d.querySelector('#native-core-first button');
  assert.match(start.textContent,/Start Core/);
  assert.equal(start.disabled,false);
  assert.equal(d.querySelector('[data-focus=add-connections]').disabled, true);
  assert.ok(!calls.some(({command}) => command === 'core_start'));
});

test('owner wizard counts a Gemini-only grant from the authenticated folder editor', async t => {
  const { d, w } = await setup(t, false, false, { root: { chatgpt: false, gemini: 'read' } });
  d.querySelector('.nav-btn[data-page=connections]').click();
  await settle();
  assert.equal(d.querySelector('#setup-route'),null);
  assert.match(d.querySelector('#geminiScope').textContent,/demo/);
  assert.equal(d.querySelector('#wizard [data-step=folder]').classList.contains('is-done'),false);
});

test('failed rename preserves unsaved alias and focus for the same grant, no automatic retry', async t => {
  const { d, calls } = await setup(t, false, false, { responses: { folder_rename: () => { throw 'Invalid alias'; } } });
  const folder = () => d.querySelector('#folders-body .folder');
  folder().querySelector('[data-focus=rename-demo]').click();
  folder().querySelector('[data-focus=rename-input-demo]').value = 'my-draft';
  folder().querySelector('[data-focus=rename-demo]').click();
  await settle();
  const input = folder().querySelector('[data-focus=rename-input-demo]');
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
  const details=d.querySelector('#geminiCandidateDetails');assert.ok(details&&!details.open);
  assert.match(d.querySelector('#channels-body').textContent,/not a verified live provider sign-in/);
  details.open=true;
  const input=d.querySelector('#connectorCards input[data-field-key=core-wire]');
  assert.equal(input.value,'comgu_core');
  assert.equal(input.readOnly,true);
  assert.ok(!input.closest('.field-row').querySelector('button'));
  input.focus();input.select();
  assert.equal(input.selectionEnd-input.selectionStart,'comgu_core'.length);
  const count = calls.length;
  d.querySelector('#connections-refresh').click(); await settle();
  assert.deepEqual(calls.slice(count).map(c => c.command), ['connections_state']);
  assert.match(d.querySelector('#toast').textContent, /Channel status checked/);
  channels[0].detail = 'Status changed'; await poll();
  assert.ok(d.querySelector('#geminiCandidateDetails').open);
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
    activity_detail: () => ({ ...job, execution: {command: job.command, combined_output:job.output, output_source:'live_pty', exit_code:null} }),
  } });
  w.Date.now = () => clock;
  d.querySelector('.nav-btn[data-page=activity]').click(); await settle();
  await poll();
  assert.match(d.querySelector('#history-list').textContent, /Older jobs may not appear/);
  assert.equal(d.querySelector('#activityRunning').hidden, false);
  assert.equal(d.querySelector('#filter-seg [data-filter=device]').getAttribute('aria-pressed'), 'true');
  assert.equal(d.querySelector('#running-list details.tool').open, false);
  d.querySelector('#running-list summary.job').click(); await settle();
  assert.equal(d.querySelector('#detail-card').closest('details.tool').open, true);
  assert.match(d.querySelector('#detail-body .detail-out').textContent, /fixture output/);
  const input = d.querySelector('#detail-body input[readonly]');
  assert.equal(input.value, job.id);
  assert.ok(!d.querySelector('#detail-body .field-row button'));
  input.focus();assert.equal(d.activeElement, input);
  const row = d.querySelector('#running-list summary.job');
  row.focus();
  const duration = () => d.querySelector('#running-list .job-side').textContent;
  assert.equal(duration(), '2s');
  clock = 8000; await poll();
  assert.equal(duration(), '7s');
  assert.equal(d.activeElement.dataset.jobId, job.id);
  revision++; await poll();
  assert.equal(d.activeElement.dataset.jobId, job.id);
});

test('Activity filters only native session metadata and copies by fresh revision through the native bridge', async t => {
  let revision='13:3', rejectCopy=false;
  const events=[
    {id:'event-3',kind:'general',source:'runtime',operation:'gateway_refused',phase:'observed',
      timestamp_ms:3000,duration_ms:null,status:'error'},
    {id:'event-2',kind:'device',source:'core',operation:'find',phase:'complete',
      timestamp_ms:2000,duration_ms:4,status:'ok'},
    {id:'event-1',kind:'device',source:'gemini',operation:'observe',phase:'complete',
      timestamp_ms:1000,duration_ms:19,status:'error'},
  ];
  const {d,calls,poll}=await setup(t,false,false,{responses:{
    owner_activity_snapshot:()=>({events:[...events],revision,truncated:true}),
    owner_activity_copy:()=>{
      if(rejectCopy){revision='13:4';throw 'The Core or Activity changed. Refresh before copying.';}
      return true;
    },
    activity_list:()=>({revision:1,running:[],history:[]}),
  }});
  const copies=()=>calls.filter(c=>c.command==='owner_activity_copy').map(c=>JSON.parse(JSON.stringify(c.args)));
  const operations=()=>[...d.querySelectorAll('#history-list .receipt .what')].map(el=>el.textContent);
  const filter=name=>d.querySelector('[data-filter='+name+']').click();
  assert.match(d.querySelector('#feed-body').textContent,/gateway_refused/);
  assert.match(d.querySelector('#homeProblems').textContent,/2 problems/);
  d.querySelector('#home-copy-activity').click();await settle();
  assert.deepEqual(copies(),[{format:'text',filter:'all',revision:'13:3'}]);
  d.querySelector('[data-page=activity]').click();await settle();
  assert.deepEqual(operations(),['find','observe']);
  assert.match(d.querySelector('#history-list [data-device-action=find]').textContent,/core · Completed · OK · 4 ms/);
  assert.match(d.querySelector('#history-list').textContent,/Older session events are no longer retained/);
  assert.equal(d.querySelector('[data-filter=device]').getAttribute('aria-pressed'),'true');
  d.querySelector('#copy-activity-json').click();await settle();
  filter('all');
  assert.deepEqual(operations(),['gateway_refused','find','observe']);
  d.querySelector('#copy-activity-text').click();await settle();
  filter('problems');
  assert.deepEqual(operations(),['gateway_refused','observe']);
  assert.equal(d.querySelector('#activityRunning').hidden,true);
  d.querySelector('#copy-activity-json').click();await settle();
  assert.deepEqual(copies(),[
    {format:'text',filter:'all',revision:'13:3'},
    {format:'json',filter:'device',revision:'13:3'},
    {format:'text',filter:'all',revision:'13:3'},
    {format:'json',filter:'problems',revision:'13:3'},
  ]);
  assert.ok(!calls.some(c=>c.command==='activity_copy'||c.command==='activity_detail'),
    'metadata receipts neither request job detail nor copy job capture');
  // A stale native copy must surface its failure and refresh only the projection,
  // not secretly repeat the clipboard operation with a replacement revision.
  rejectCopy=true;
  const reads=calls.filter(c=>c.command==='owner_activity_snapshot').length;
  d.querySelector('#copy-activity-json').click();await settle();await settle();
  assert.match(d.querySelector('#toast').textContent,/Could not copy/);
  assert.equal(copies().length,5);
  assert.ok(calls.filter(c=>c.command==='owner_activity_snapshot').length>reads);
  rejectCopy=false;
  await poll();
  d.querySelector('#copy-activity-json').click();await settle();
  assert.deepEqual(copies().at(-1),{format:'json',filter:'problems',revision:'13:4'});
});

test('Health uses actual native counters and timestamps, never discovery or polls as proof, and checks are explicit', async t => {
  let core='running',clock=300000,finishCheck;
  let facts={uptime_ms:60000,last_verified_link_ms:null,last_chatgpt_call_ms:null,calls:0,errors:0};
  const {d,w,calls,poll}=await setup(t,false,false,{responses:{
    core_status:()=>({core,profile:'fixture',owned:core==='running',owner_busy:core==='busy',
      can_start:false,admitted:true}),
    // Listener/tunnel status and request-seen alone do not prove a tool dispatch or
    // a current handshake timestamp. Use only the native facts projection.
    connections_state:()=>({channels:[
      {channel:'chatgpt_core',state:'listening',request_seen:true,detail:'Listener fixture'},
      {channel:'oai_tunnel',state:'running',request_seen:true,detail:'Supervisor fixture'},
    ]}),
    owner_health_snapshot:()=>({...facts}),
    owner_run_checks:()=>new Promise(resolve=>{finishCheck=resolve;}),
  }});
  const value=label=>[...d.querySelectorAll('#health-body .fact')].find(row=>
    row.querySelector('span').textContent===label)?.querySelector('code').textContent;
  const button=d.querySelector('#runChecks');
  assert.equal(d.querySelector('#bigHandshake').textContent,'—');
  assert.equal(d.querySelector('#bigRequest').textContent,'—');
  assert.equal(value('Tool calls'),'0');assert.equal(value('Tool errors'),'0');
  assert.equal(value('Uptime'),'1m');
  w.Date.now=()=>clock;
  await poll();
  assert.ok(!finishCheck,'ordinary polling must not execute explicit diagnostics');
  assert.equal(d.querySelector('#bigHandshake').textContent,'—');
  assert.equal(d.querySelector('#bigRequest').textContent,'—');
  facts={uptime_ms:120000,last_verified_link_ms:180000,last_chatgpt_call_ms:270000,calls:17,errors:2};
  await poll();
  assert.equal(d.querySelector('#bigHandshake').textContent,'2m');
  assert.equal(d.querySelector('#bigRequest').textContent,'30s');
  assert.equal(value('Uptime'),'2m');
  assert.equal(value('Tool calls'),'17');assert.equal(value('Tool errors'),'2');
  assert.match(d.querySelector('#bigRequest').parentElement.textContent,/last Core\/Desktop tool call/);
  assert.equal(d.querySelector('#checksBox').hidden,true);
  assert.ok(calls.some(c=>c.command==='owner_health_snapshot'));
  assert.equal(calls.filter(c=>c.command==='owner_run_checks').length,0);
  assert.equal(button.disabled,false);button.click();await settle();
  assert.equal(typeof finishCheck,'function');
  assert.equal(button.disabled,true);
  button.dispatchEvent(new w.MouseEvent('click',{bubbles:true,cancelable:true}));
  await poll();
  assert.equal(calls.filter(c=>c.command==='owner_run_checks').length,1);
  finishCheck({checked_at_ms:clock,checks:[
    {id:'listener',label:'Local MCP listener accepts a loopback connection',status:'ok'},
    {id:'channels',label:'Connection state responds over authenticated local control',status:'error'},
    {id:'openai_route',label:'OpenAI Core tunnel: latest supervisor evidence',status:'not_run'},
  ]});
  await settle();await settle();
  assert.equal(d.querySelector('#checksBox').hidden,false);
  assert.deepEqual([...d.querySelectorAll('#checkList li')].map(row=>row.textContent),[
    'Local MCP listener accepts a loopback connection · OK',
    'Connection state responds over authenticated local control · Error',
    'OpenAI Core tunnel: latest supervisor evidence · Not run',
  ]);
  assert.equal(d.querySelectorAll('#checkList li.is-bad').length,1);
  d.querySelector('#closeChecks').click();assert.equal(d.querySelector('#checksBox').hidden,true);
  assert.equal(d.activeElement,button);
  core='busy';await poll();
  assert.equal(button.disabled,true);
  assert.equal(d.querySelector('#bigHandshake').textContent,'—');
  assert.equal(d.querySelector('#bigRequest').textContent,'—');
  assert.equal(value('Tool calls'),undefined);
  assert.equal(calls.filter(c=>c.command==='owner_run_checks').length,1);
});

test('an interrupted rename cannot restore editable draft after Core ownership is lost', async t => {
  let reject;
  const { d, revoke, calls } = await setup(t, false, false, { responses: {
    folder_rename: () => new Promise((resolve, fail) => { reject = fail; }),
  } });
  const folder = () => d.querySelector('#folders-body .folder');
  folder().querySelector('[data-focus=rename-demo]').click();
  folder().querySelector('[data-focus=rename-input-demo]').value = 'my-draft';
  folder().querySelector('[data-focus=rename-demo]').click();
  revoke(); reject('Core stopped'); await settle();
  assert.equal(folder().querySelector('[data-focus=rename-input-demo]'), null);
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
  const mode = () => d.querySelector('#folders-body [data-focus=gemini-demo]');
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
    locale.dispatchEvent(new w.Event('change'));await settle();
    await nav('home');
    assert.equal(mode().value, 'edit');
    assert.match(mode().selectedOptions[0].textContent, words.saved);
    assert.match(d.getElementById(mode().getAttribute('aria-describedby')).textContent, words.limit);
    await nav('connections'); chooseRoute(d,'zrok2');
    const setup = d.querySelector('#setup-body').textContent;
    assert.match(setup, words.scope);
    assert.match(setup, words.desc);
    assert.doesNotMatch(setup, /combined Core \+ Desktop|รวม Core \+ Desktop/);
    await nav('home');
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
  const action = id => id==='oai_tunnel'?d.querySelector('#wizConnect'):d.querySelector('[data-focus=toggle-provider-'+id+']');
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
  assert.equal(action('oai_tunnel').textContent,'Disconnect');
  revoke(); await poll();
  assert.ok(action('oai_tunnel').disabled);
});

test('classic OpenAI wizard saves without connecting, never returns the key, and opens only named setup destinations', async t => {
  const tunnelId='tunnel_0123456789abcdef0123456789abcdef';
  const saved={enabled:false,saved_ready:false,credential_state:'missing'};
  const {d,calls,poll}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots:[],openai_setup_available:true,saved_providers:{oai_tunnel:saved}}),
    configure_openai_core:args=>{
      Object.assign(saved,{core_id:args.tunnelId,saved_ready:true,credential_state:'protected',can_forget_credentials:true});
      return true;
    },
    open_setup_link:()=>null,
  }});
  const get=id=>d.getElementById(id), nav=page=>d.querySelector('.nav-btn[data-page='+page+']');
  nav('connections').click();await settle();
  const key=get('apiKey');assert.ok(get('wizard').contains(key));assert.equal(key.type,'password');
  assert.equal(key.autocomplete,'off');assert.equal(key.disabled,false);
  assert.equal(get('removeApiKey').hidden,true);
  key.value='discard-on-navigation';nav('home').click();await settle();
  assert.equal(key.value,'');nav('connections').click();await settle();
  get('tunnelId').value=tunnelId;key.value='sk-fixture-only';key.focus();await poll();
  assert.equal(key.value,'sk-fixture-only');assert.equal(get('tunnelId').value,tunnelId);
  assert.equal(d.activeElement,key);
  get('wizSave').click();await settle();await poll();
  const writes=calls.filter(c=>c.command==='configure_openai_core');
  assert.equal(writes.length,1);
  assert.deepEqual(JSON.parse(JSON.stringify(writes[0].args)),{tunnelId,desktopTunnelId:null,apiKey:'sk-fixture-only',connectNow:false});
  assert.equal(saved.enabled,false);assert.equal(key.value,'');assert.equal(get('tunnelId').value,tunnelId);
  assert.doesNotMatch(d.body.innerHTML,/sk-fixture-only/);assert.match(get('apiKeyState').textContent,/protected/i);
  assert.equal(get('wizStatus').textContent,'Not connected');
  assert.ok(!calls.some(c=>['set_provider_enabled','core_restart','core_start'].includes(c.command)));
  const targets=['openai_tunnels','openai_api_keys','chatgpt_apps','gemini_apps'];
  for(const target of targets){d.querySelector('[data-open-setup-link="'+target+'"]').click();await settle();}
  assert.deepEqual(calls.filter(c=>c.command==='open_setup_link').map(c=>JSON.parse(JSON.stringify(c.args))),targets.map(target=>({target})));
});

test('unverified storage leaves the real wizard visible but rejects every credential input and submission', async t=>{
  const {d,w,calls}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots:[],openai_setup_available:false,saved_providers:{oai_tunnel:{enabled:false,saved_ready:false,credential_state:'missing'}}}),
  }});
  d.querySelector('.nav-btn[data-page=connections]').click();await settle();
  for(const id of ['tunnelId','desktopTunnelId','apiKey','wizSave','wizConnect']) assert.ok(d.getElementById(id).disabled,id);
  assert.match(d.getElementById('apiKeyState').textContent,/storage has not been verified/i);
  d.getElementById('tunnelId').value='tunnel_0123456789abcdef0123456789abcdef';
  d.getElementById('apiKey').value='sk-not-admitted';
  for(const id of ['wizSave','wizConnect']) d.getElementById(id).dispatchEvent(new w.Event('click',{bubbles:true}));
  await settle();assert.ok(!calls.some(c=>['configure_openai_core','set_provider_enabled'].includes(c.command)));
});

test('protected and legacy OpenAI key states never display a key; only the disabled provider may request native Forget', async t=>{
  const saved={enabled:false,saved_ready:true,core_id:'tunnel_0123456789abcdef0123456789abcdef',credential_state:'legacy_pending',can_forget_credentials:true};
  let nativeAccepted=false;
  const {d,w,calls,poll}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots:[],openai_setup_available:true,saved_providers:{oai_tunnel:saved}}),
    forget_openai_credentials:()=>{if(nativeAccepted)Object.assign(saved,{credential_state:'missing',saved_ready:false,can_forget_credentials:false});return nativeAccepted;},
  }});
  d.querySelector('.nav-btn[data-page=connections]').click();await settle();
  const get=id=>d.getElementById(id), forget=get('removeApiKey');
  assert.equal(get('apiKey').value,'');assert.match(get('apiKeyState').textContent,/recovery/i);
  assert.equal(forget.hidden,false);assert.equal(forget.disabled,false);
  forget.click();await settle();await poll();
  assert.equal(saved.credential_state,'legacy_pending','declining native confirmation changes nothing');
  Object.assign(saved,{enabled:true,credential_state:'protected',can_forget_credentials:false});await poll();
  assert.match(get('apiKeyState').textContent,/protected/i);assert.equal(get('apiKey').value,'');assert.ok(forget.disabled);
  forget.dispatchEvent(new w.Event('click',{bubbles:true}));await settle();
  assert.equal(calls.filter(c=>c.command==='forget_openai_credentials').length,1);
  Object.assign(saved,{enabled:false,can_forget_credentials:true});await poll();
  nativeAccepted=true;forget.click();await settle();await poll();
  assert.equal(saved.credential_state,'missing');assert.ok(forget.hidden);
  assert.equal(get('tunnelId').value,saved.core_id,'forget is key-only');
  assert.equal(get('apiKey').value,'');
  const removals=calls.filter(c=>c.command==='forget_openai_credentials');assert.equal(removals.length,2);
  assert.ok(removals.every(c=>c.args==null||Object.keys(c.args).length===0));
  assert.ok(!calls.some(c=>c.command==='configure_openai_core'));
});

test('classic OpenAI Connect atomically submits distinct Core/Desktop IDs; only backend proof marks the Core connected', async t=>{
  const tunnelId='tunnel_0123456789abcdef0123456789abcdef',desktopTunnelId='tunnel_abcdef0123456789abcdef0123456789';
  const saved={enabled:false,saved_ready:false,credential_state:'missing'};
  const channels=[{channel:'chatgpt_core',state:'listening',detail:'local only',request_seen:false},
    {channel:'chatgpt_desktop',state:'listening',detail:'local only',request_seen:false},
    {channel:'oai_tunnel',state:'stopped',detail:'not started'},
    {channel:'oai_desktop_tunnel',state:'refused',detail:'desktop tunnel independently refused'}];
  const {d,calls,poll}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots:[],openai_setup_available:true,saved_providers:{oai_tunnel:saved}}),
    connections_state:()=>({channels}),
    configure_openai_core:args=>{Object.assign(saved,{enabled:true,saved_ready:true,desktop_saved:true,credential_state:'protected',core_id:args.tunnelId,desktop_id:args.desktopTunnelId});return true;},
  }});
  d.querySelector('.nav-btn[data-page=connections]').click();await settle();const get=id=>d.getElementById(id);
  assert.equal(get('wizStatus').textContent,'Not connected','local listeners are not evidence of a remote connection');
  get('apiKey').value='sk-fixture';get('tunnelId').value=tunnelId;
  for(const invalid of ['wrong-id',tunnelId]){
    get('desktopTunnelId').value=invalid;get('wizConnect').click();await settle();
    assert.equal(d.activeElement,get('desktopTunnelId'));assert.ok(!calls.some(c=>c.command==='configure_openai_core'));
  }
  get('desktopTunnelId').value=desktopTunnelId;get('wizConnect').click();await settle();await poll();
  const requests=calls.filter(c=>c.command==='configure_openai_core');assert.equal(requests.length,1);
  assert.deepEqual(JSON.parse(JSON.stringify(requests[0].args)),{tunnelId,desktopTunnelId,apiKey:'sk-fixture',connectNow:true});
  assert.equal(get('apiKey').value,'');assert.equal(get('wizStatus').textContent,'Connecting…');
  channels[2]={channel:'oai_tunnel',state:'running',detail:'core poll verified'};await poll();
  assert.equal(get('wizStatus').textContent,'Connected');
  assert.match(get('channels-body').textContent,/oai_desktop_tunnel/);assert.match(get('channels-body').textContent,/desktop tunnel independently refused/);
  assert.ok(!d.querySelector('[data-focus=toggle-provider-oai_desktop_tunnel]'));
  assert.ok(!calls.some(c=>c.command==='set_provider_enabled'),'no second write or independent Desktop toggle');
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
  chooseRoute(d,'tailscale');await settle();
  let draft = d.querySelector('#native-tailscale [data-tailscale-setup]');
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
  assert.match(d.querySelector('#native-zrok').textContent,/Hosted zrok2 HTTPS setup and public proof are unavailable/);
  assert.ok(!d.querySelector('[data-zrok-setup]'));
});

test('Tailscale observer setup hides when owner private storage is unavailable', async t => {
  const {d,calls} = await setup(t, false, false, {responses:{
    folder_list:()=>({roots:[{alias:'project',path:'/fixture',chatgpt:true,gemini:'off'}],
      tailscale_setup_available:false,saved_providers:{tailscale:{enabled:false,saved_ready:false}}}),
  }});
  d.querySelector('.nav-btn[data-page=connections]').click(); await settle();
  chooseRoute(d,'tailscale');await settle();
  assert.equal(d.querySelector('[data-tailscale-setup]'),null);
  assert.match(d.querySelector('#native-tailscale').textContent,/requires the stock local Tailscale service and verified private settings storage/);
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
  const mode = () => d.querySelector('#folders-body [data-focus=gemini-demo]');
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

  await nav('connections'); chooseRoute(d,'zrok2');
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
  await nav('home');
  d.querySelector('[data-surface=gemini]').click();
  assert.deepEqual([...d.querySelectorAll('#tools-list .tool-name')].map(n => n.textContent), ['read','find','view_image','files_patch_v1']);

  const locale = d.querySelector('#locale-select');
  locale.value = 'th';
  locale.dispatchEvent(new w.Event('change'));await settle();
  await nav('home');
  assert.match(d.getElementById(mode().getAttribute('aria-describedby')).textContent, /บันทึกสิทธิ์แก้ไขแล้ว/);
  await nav('connections'); chooseRoute(d,'zrok2');
  assert.match(d.querySelector('#setup-body').textContent, /มีรายงานสิทธิ์แก้ไขแบบจำกัด/);
  assert.match(d.querySelector('#setup-body').textContent, /Core รายงานเครื่องมือแก้ไขไฟล์เดิมแบบจำกัด: files_patch_v1/);
  assert.equal(calls.filter(c => c.command === 'folder_share').length, 1);

  // A global read-only update must fail closed even if stale eligibility
  // and live-tool fields are still present from earlier state.
  options.readOnly = true;
  await nav('home'); await poll();
  assert.equal(mode().value, 'edit');
  assert.match(mode().selectedOptions[0].textContent, /สิทธิ์เดิม/);
  await nav('connections'); chooseRoute(d,'zrok2');
  assert.doesNotMatch(d.querySelector('#setup-body').textContent, /มีรายงานสิทธิ์แก้ไขแบบจำกัด/);
});

test('unqualified Windows, unsupported platform, and read-only roots never offer a new edit grant', async t => {
  for (const options of [
    {root: { gemini: 'read', gemini_edit_available: false }, editor: {gemini_edit_backend_supported:true}},
    {root: { gemini: 'read', gemini_edit_available: true }, editor: {gemini_edit_backend_supported:false}},
    {root: { gemini: 'read', gemini_edit_available: true }, editor: {gemini_edit_backend_supported:true}, readOnly:true},
  ]) {
    const {d, w, calls} = await setup(t, false, false, options);
    const mode = d.querySelector('#folders-body [data-focus=gemini-demo]');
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
  chooseRoute(d,'zrok2');await settle();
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
  assert.deepEqual(JSON.parse(JSON.stringify(submits[1].args)),{issuer,selectedRoot:'gemini-project',resumeOnStartup:true});
  assert.ok(!d.querySelector('[data-zrok-hosted-setup]'));
  assert.match(d.querySelector('#setup-body').textContent,/public route proof succeeded/);
  assert.doesNotMatch(d.querySelector('#setup-body').textContent,/An OAuth authorization was observed earlier|retained OAuth pairing is resumable/);
  assert.match(d.querySelector('#geminiStages').textContent,/OAuth session resumable: Not yet observed/);
  assert.ok(!calls.some(c=>c.command==='arm_hosted_zrok_pairing'),'native verify owns the initial details sheet; renderer must not arm twice');
  const url=d.querySelector('[data-focus=hosted-zrok-url]');
  assert.ok(url);url.click();await settle();
  d.querySelector('[data-focus=hosted-zrok-pair]').click();await settle();
  for (const command of ['show_hosted_zrok_url','arm_hosted_zrok_pairing']) {
    const action=calls.filter(c=>c.command===command);
    assert.equal(action.length,1);
    assert.ok(!action[0].args || Object.keys(action[0].args).length===0);
  }
  // OpenAI has its own password field. No pairing secret, PIN or private
  // credential field is delivered to Gemini's webview.
  assert.equal(d.querySelector('#geminiCandidateSetup input[type=password]'),null);
  assert.equal(d.querySelector('#geminiCandidateSetup [name=pin], #geminiCandidateSetup [name=clientSecret]'),null);
  assert.equal(calls.filter(c=>c.command==='arm_hosted_zrok_pairing').length,1);
  assert.ok(!d.body.textContent.includes(issuer));
  status.paired=true;status.resumable=true;await poll();
  // A proven, already-paired route still offers the native details control.
  // Rendering or polling it does not rotate the current pairing.
  assert.match(d.querySelector('[data-focus=hosted-zrok-pair]').textContent,/View.*pairing details/i);
  assert.match(d.querySelector('#native-zrok').textContent,/retained OAuth pairing is resumable/);
  assert.equal(calls.filter(c=>c.command==='arm_hosted_zrok_pairing').length,1);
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

test('saved zrok address can be verified from Connect Gemini without retyping or silently arming a pairing', async t => {
  const hosted={available:true,saved_route:true,startup_approved:false,saved_ready:false,proof_ready:false,
    paired:true,resumable:false,busy:false};
  const {d,calls,poll}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots:[{alias:'work',path:'/work',gemini:'read'}],hosted_zrok:hosted}),
    connect_hosted_zrok:()=>false, // owner declined the native reproof
  }});
  d.querySelector('nav [data-page=connections]').click();await settle();
  chooseRoute(d,'zrok2');await settle();
  assert.ok(d.querySelector('#native-zrok [data-focus=hosted-zrok-resume]'));
  assert.equal(d.querySelector('#native-zrok input[name=resumeOnStartup]').checked,false);
  assert.match(d.querySelector('#geminiStages').textContent,/OAuth session resumable: Not yet observed/);
  await poll();
  assert.ok(!calls.some(c=>c.command==='connect_hosted_zrok'));
  d.querySelector('#geminiPair').click();await settle();await poll();
  const requests=calls.filter(c=>c.command==='connect_hosted_zrok');
  assert.equal(requests.length,1);
  assert.deepEqual(JSON.parse(JSON.stringify(requests[0].args)),{issuer:'',selectedRoot:''});
  assert.ok(!calls.some(c=>c.command==='arm_hosted_zrok_pairing'||c.command==='set_provider_enabled'));
  assert.equal(d.querySelector('[data-focus=hosted-zrok-url]'),null);
  assert.equal(d.querySelector('[data-focus=hosted-zrok-pair]'),null);
  assert.match(d.querySelector('#native-zrok').textContent,/not currently proven/);
});

test('hosted zrok2 owner UI cannot widen a selected Gemini root or invent readiness when unavailable', async t => {
  const status={available:false,saved_ready:false,proof_ready:false,paired:false,resumable:false};
  const roots=[{alias:'one',path:'/fixture/one',chatgpt:false,gemini:'read'}];
  const {d,calls,poll}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots,hosted_zrok:status}),
    stop_hosted_zrok:()=>true,
  }});
  d.querySelector('.nav-btn[data-page=connections]').click();await settle();
  chooseRoute(d,'zrok2');await settle();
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
  const primary=d.querySelector('[data-zrok-hosted-setup] select[name=primary]');
  assert.deepEqual([...primary.options].map(o=>o.value), ['one','two']);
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
  chooseRoute(d,'zrok2');await settle();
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
  assert.equal(d.querySelector('#setup-advanced > summary').getAttribute('aria-label'),'Advanced — method, program, startup');
  const disclosure=d.getElementById('gemini-desktop-note-home').closest('details');
  assert.ok(disclosure);assert.equal(disclosure.open,false);
  assert.equal(disclosure.querySelector('summary').contains(d.getElementById('gemini-desktop-note-home')),false);
  assert.equal(disclosure.querySelector('summary').contains(d.getElementById('gemini-desktop-status-home')),true);
  assert.match(d.getElementById('gemini-desktop-note-home').textContent,/entire desktop.*switching windows.*clipboard.*pairing again.*revoke/i);
  assert.ok(!calls.some(c => c.command === 'set_gemini_desktop'));
  await nav('home');
  d.querySelector('[data-surface=gemini]').click();
  assert.doesNotMatch(d.querySelector('#tools-list').textContent,/Core reports authorized Desktop tools/);
  assert.equal(d.querySelector('[data-focus=tool-control]').getAttribute('aria-pressed'),'false');

  await nav('home'); toggle('home').focus(); toggle('home').click(); await settle();
  assert.equal(saved,false); // native confirmation refused
  assert.equal(toggle('home').getAttribute('aria-checked'),'false');
  assert.equal(d.activeElement,toggle('home'));
  await nav('connections'); chooseRoute(d,'zrok2');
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
  await nav('home');
  assert.match(d.querySelector('#tools-list').textContent,/Core reports authorized Desktop tools/);
  assert.equal(d.querySelector('[data-focus=tool-control]').getAttribute('aria-pressed'),'true');
  assert.equal(d.querySelector('[data-focus=tool-control]').disabled,true);
  assert.equal(d.querySelector('[data-focus=tool-clipboard_write]').getAttribute('aria-pressed'),'false');
  const locale=d.querySelector('#locale-select');
  locale.value='th'; locale.dispatchEvent(new w.Event('change'));await settle();
  await nav('connections'); chooseRoute(d,'zrok2');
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
  d.querySelector('.nav-btn[data-page=connections]').click();d.querySelector('#setup-advanced').open=true; await settle();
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
  d.querySelector('#native-core-power').click();await settle();
  assert.doesNotMatch(folders().textContent,/gemini-private/);
  delayFolder=false;releaseFolder({roots:privateRoots});await settle();
  assert.doesNotMatch(folders().textContent,/gemini-private/);
  assert.equal(folders().querySelector('select'),null);
  assert.equal(calls.filter(c=>c.command==='core_stop').length,1);
});

test('invalid stored optional Desktop ID is disclosed; cancelling or enabling saved Core never implies Desktop authority', async t=>{
  const saved={enabled:false,saved_ready:true,core_id:'tunnel_0123456789abcdef0123456789abcdef',desktop_id:null,credential_state:'protected',desktop_saved:false,desktop_invalid:true};
  const {d,w,calls}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots:[],openai_setup_available:true,saved_providers:{oai_tunnel:saved}}),
    set_provider_enabled:({enabled})=>{saved.enabled=enabled;},
  }});
  d.querySelector('.nav-btn[data-page=connections]').click();await settle();
  const get=id=>d.getElementById(id);
  assert.match(get('connectorCards').textContent,/optional Desktop tunnel ID is invalid/i);
  assert.equal(get('tunnelId').value,saved.core_id);assert.equal(get('desktopTunnelId').value,'');assert.equal(get('apiKey').value,'');
  let message;w.confirm=text=>{message=text;return false;};get('wizConnect').click();await settle();
  assert.ok(message);assert.doesNotMatch(message,/both Core and Desktop|both tunnel/i);
  assert.ok(!calls.some(c=>c.command==='set_provider_enabled'));
  w.confirm=()=>true;get('wizConnect').click();await settle();
  const requests=calls.filter(c=>c.command==='set_provider_enabled');
  assert.equal(requests.length,1);assert.deepEqual(JSON.parse(JSON.stringify(requests[0].args)),{name:'openai_tunnel',enabled:true});
  assert.ok(!calls.some(c=>c.command==='configure_openai_core'));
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
  locale.value='th';locale.dispatchEvent(new w.Event('change'));await settle();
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
  d.querySelector('.nav-btn[data-page=home]').click();await settle();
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
  const power=d.querySelector('#native-core-power');
  assert.equal(power.disabled,false);
  power.click();await settle();
  assert.ok(resolveStatus);
  assert.equal(power.disabled,true);
  assert.match(d.querySelector('#native-core-power').textContent,/Working|Please wait|Busy/i);
  power.click();power.dispatchEvent(new w.MouseEvent('click',{bubbles:true,cancelable:true}));
  d.querySelector('.nav-btn[data-page=connections]').click();await settle();
  const wizardPower=d.querySelector('#wizAddFolder');
  assert.ok(wizardPower && wizardPower.disabled);
  wizardPower.dispatchEvent(new w.MouseEvent('click',{bubbles:true,cancelable:true}));
  await poll();
  assert.equal(calls.filter(c=>c.command==='core_stop').length,1);
  assert.equal(calls.filter(c=>c.command==='core_start').length,0);
  assert.equal(power.disabled,true);
  delay=false;resolveStatus(report());await settle();
  assert.equal(power.disabled,false);
  assert.match(d.querySelector('#native-core-power').textContent,/Start Core/);
});

test('Start error retains power lock across a pre-command status reply and fresh read failure', async t => {
  let statusMode='ready', pendingOld, rejectFresh;
  const stopped={owned:false,owner_busy:false,can_start:true,core:'not_connected',admitted:true,profile:'fixture'};
  const {d,w,calls,poll}=await setup(t,false,true,{responses:{
    core_status:()=>statusMode==='old'?new Promise(resolve=>{pendingOld=resolve;}):statusMode==='fresh'?new Promise((_,reject)=>{rejectFresh=reject;}):stopped,
    core_start:()=>{statusMode='fresh';throw 'Core startup could not be confirmed. Check Status.';},
  }});
  const power=d.querySelector('#native-core-power');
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
  assert.match(d.querySelector('#native-core-power').textContent,/Start Core/);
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
    const power=d.querySelector('#native-core-power');
    assert.equal(power.disabled,false);
    holdActivity=true;await poll();assert.ok(releaseActivity);
    if(lane==='rename') {
      d.querySelector('[data-focus=rename-demo]').click();
      d.querySelector('[data-focus=rename-input-demo]').value='unsaved-draft';
      d.querySelector('[data-focus=rename-demo]').click();
    } else {
      d.querySelector('.nav-btn[data-page=connections]').click();await settle();
      if(lane==='openai'){
        d.querySelector('#tunnelId').value='tunnel_0123456789abcdef0123456789abcdef';
        d.querySelector('#apiKey').value='fixture-key';
        d.querySelector('#wizSave').click();
      } else {
        chooseRoute(d,lane==='tailscale'?'tailscale':'zrok2');
        const details=d.querySelector(lane==='tailscale'?'[data-tailscale-setup]':'[data-zrok-hosted-setup]');
        assert.ok(details);details.open=true;await settle();
        const form=details.querySelector('form');
        form.elements.issuer.value=lane==='tailscale'?'https://node.fixture.ts.net/comgu':'https://fixture.shares.zrok.io';
        if(lane==='tailscale')form.elements.port.value='43827';
        w.confirm=()=>true;form.dispatchEvent(new w.Event('submit',{bubbles:true,cancelable:true}));
      }
    }
    await settle();
    assert.equal(resolveStatus, undefined, 'status read must wait for the in-flight activity pipe read');
    assert.equal(power.disabled, true);
    assert.equal(calls.filter(c=>c.command===command).length,1);
    // Reconciliation waits for the old read to settle; the old epoch cannot
    // restore authority even if it completes before the new status read.
    holdActivity=false;releaseActivity({running:[],history:[],revision:2});await settle();
    assert.ok(resolveStatus);
    const headerLocked=power.disabled;
    const wizardPower=d.querySelector('#wizAddFolder');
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
      } else if(lane==='openai')assert.equal(d.querySelector('#wizConnect').disabled,false);
      else assert.ok(d.querySelector('#native-core-power')&&!d.querySelector('#native-core-power').disabled);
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
  await nav('connections'); chooseRoute(d,'zrok2');
  assert.doesNotMatch(d.querySelector('#setup-body').textContent,/Core reports project command tools/);
  allow=true;
  await nav('home');
  toggle().click();await settle();
  assert.equal(root.gemini_command,true);
  assert.equal(toggle().getAttribute('aria-pressed'),'true');
  assert.match(note(),/Saved on/);
  await nav('connections'); chooseRoute(d,'zrok2');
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
  await nav('connections'); chooseRoute(d,'zrok2');
  names=['terminal','shell'];await poll();
  assert.doesNotMatch(d.querySelector('#setup-body').textContent,/Core reports project command tools/);
  const locale=d.querySelector('#locale-select');locale.value='th';locale.dispatchEvent(new w.Event('change'));await settle();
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
  assert.ok(d.querySelector('#setup-advanced').textContent.includes('external route unverified'));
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
  assert.match(d.querySelector('#setup-advanced').textContent,/requires fresh native confirmation/);
  assert.ok(!calls.some(c=>c.command==='configure_cloudflared_origin'));
  assert.ok(!calls.some(c=>c.command==='show_cloudflared_origin'));
  d.querySelector('[data-focus=cloudflared-origin-start]').click();await settle();
  const action=calls.find(c=>c.command==='configure_cloudflared_origin');
  assert.deepEqual(JSON.parse(JSON.stringify(action.args)),{localPort:43830});
  mode.cloudflared_state='ready';await poll();
  assert.match(d.querySelector('#setup-advanced').textContent,/helper reports ready/);
  d.querySelector('[data-focus=cloudflared-origin-details]').click();await settle();
  assert.equal(calls.filter(c=>c.command==='show_cloudflared_origin').length,1);
});


test('v4 three-tab Home is the single tool inventory and version opens existing Updates', async t => {
  const {d, calls} = await setup(t, false, false, {responses:{
    core_status:()=>({owned:true,can_start:false,core:'running',admitted:true,profile:'fixture',version:'5.0.1'}),
    update_check:()=>({state:'up_to_date',current_version:'5.0.1'}),
    desktop_preferences:()=>({autostart_available:false,autostart_enabled:false,tray_available:false,close_to_tray:false}),
  }});
  assert.deepEqual([...d.querySelectorAll('nav [data-page]')].map(x=>x.dataset.page),['home','connections','activity']);
  assert.equal(d.querySelectorAll('#tools-list').length,1);
  assert.equal(d.querySelector('#tools-list').closest('#setup-advanced').id,'setup-advanced');
  assert.ok(d.querySelector('#perms-body').closest('[data-panel=home]'));
  assert.equal(d.querySelector('#version').textContent,'v5.0.1');
  d.querySelector('#version').click(); await settle();
  assert.equal(d.querySelector('.panel.is-active').dataset.panel,'home');
  assert.ok(d.querySelector('#update-panel').open);
  assert.equal(d.querySelector('#update-card').closest('dialog').id,'update-panel');
  assert.equal(d.activeElement.id,'update-close');
  d.querySelector('#update-close').click();
  assert.ok(!d.querySelector('#update-panel').open);
  assert.equal(d.querySelector('#update-card').closest('dialog').id,'update-panel');
  assert.equal(d.activeElement.id,'version');
  assert.equal(calls.filter(c=>c.command==='update_check').length,1);
  assert.ok(!calls.some(c=>c.command==='update_install'));
});

test('compact sharing only widens through explicit native full grant and preserves custom scope', async t => {
  const root={alias:'demo',path:'/demo',chatgpt:true,gemini:'off',gemini_command:false,gemini_equivalent_available:true,gemini_equivalent_active:false};
  let approve=false;
  const {d,w,calls,poll}=await setup(t,false,false,{responses:{
    settings_summary:()=>({profile:'fixture',read_only:false,approved_roots:[root],connections:{}}),
    folder_list:()=>({roots:[{...root}],gemini_edit_backend_supported:true}),
    folder_share_equivalent:({alias,chatgpt})=>{
      assert.equal(alias,'demo');
      if (!approve) return false;
      root.chatgpt=chatgpt;root.gemini='full';root.gemini_equivalent_active=true;return true;
    },
    folder_share:({alias,chatgpt,gemini})=>{
      assert.equal(alias,'demo');root.chatgpt=chatgpt;root.gemini=gemini;
      if(gemini==='off')root.gemini_command=false;
    },
  }});
  const gpt=()=>d.querySelector('.root-enabled-toggle'),gem=()=>d.querySelector('.root-gemini-toggle');
  const picker=()=>({value:gpt().checked?(gem().checked?'both':'gpt'):(gem().checked?'gemini':'off')});
  const change=async value=>{
    const wantG=['gpt','both'].includes(value),wantM=['gemini','both'].includes(value);
    if(wantG!==gpt().checked){gpt().click();await settle();}
    if(wantM!==gem().checked){gem().click();await settle();}
  };
  assert.equal(gpt().checked,true);assert.equal(gem().checked,false);

  await change('both');
  assert.equal(picker().value,'gpt');
  assert.equal(calls.filter(c=>c.command==='folder_share_equivalent').length,1);
  assert.equal(calls.filter(c=>c.command==='folder_share').length,0);
  approve=true;await change('both');
  assert.equal(picker().value,'both');assert.match(d.querySelector('#folders-body').textContent,/Same scoped access saved/);
  assert.equal(d.querySelector('[data-focus=gemini-command-demo]'),null);
  await change('gemini');
  assert.equal(calls.filter(c=>c.command==='folder_share').at(-1).args.gemini,'full');
  await change('off');assert.equal(calls.filter(c=>c.command==='folder_share').at(-1).args.gemini,'off');
  // A pre-existing custom narrow mode is never silently promoted by
  // switching the independent GPT sharing bit or polling.
  root.gemini='read';root.gemini_equivalent_active=false;await poll();
  const before=calls.filter(c=>c.command==='folder_share_equivalent').length;
  await change('both');
  assert.equal(calls.filter(c=>c.command==='folder_share_equivalent').length,before);
  assert.equal(calls.filter(c=>c.command==='folder_share').at(-1).args.gemini,'read');
  assert.match(d.querySelector('#folders-body').textContent,/Custom Gemini: Read/);
  d.querySelector('[data-focus=equivalent-demo]').click();await settle();
  assert.equal(calls.filter(c=>c.command==='folder_share_equivalent').length,before+1);
});

test('busy owner status keeps last-known folder but disables all stale owner actions and serializes reads', async t => {
  let status='running', runningReads=0, maxReads=0, delay=false, release;
  const roots=[{alias:'private-demo',path:'/fixture/private',chatgpt:true,gemini:'read'}];
  const checked=fn=>async()=>{runningReads++;maxReads=Math.max(maxReads,runningReads);try{return await fn();}finally{runningReads--;}};
  const {d,w,calls,poll}=await setup(t,false,false,{responses:{
    core_status:checked(()=>({owned:status!=='not_connected',can_start:status==='not_connected',owner_busy:status==='busy',core:status,admitted:true,profile:'fixture'})),
    settings_summary:checked(()=>({profile:'fixture',read_only:false,approved_roots:roots,connections:{}})),
    folder_list:checked(()=>({roots})),
    connections_state:checked(()=>delay?new Promise(resolve=>{release=resolve;}):{channels:[]}),
    tools_state:checked(()=>({surfaces:[{surface:'core',capabilities:{read:true}}]})),
    activity_list:checked(()=>({running:[],history:[],revision:1})),
  }});
  assert.match(d.querySelector('#folders-body').textContent,/private-demo/);
  status='busy';await poll();
  assert.doesNotMatch(d.querySelector('#live-state').textContent,/^Connected$/);
  assert.doesNotMatch(d.querySelector('#live').className,/is-offline|is-connected/);
  assert.equal(d.querySelector('#native-core-power').disabled,true);
  assert.match(d.querySelector('#folders-body').textContent,/private-demo/);
  assert.equal(d.querySelector('[data-focus=root-enabled-toggle-private-demo]').disabled,true);
  d.querySelector('#native-core-power').dispatchEvent(new w.MouseEvent('click',{bubbles:true}));
  assert.ok(!calls.some(c=>c.command==='core_stop'));
  status='running';await poll();assert.equal(d.querySelector('#native-core-power').disabled,false);
  delay=true;await poll();assert.ok(release);
  d.querySelector('.nav-btn[data-page=connections]').click();
  await poll();await poll();assert.equal(maxReads,1);
  delay=false;release({channels:[]});await settle();
  assert.equal(maxReads,1);
  status='not_connected';await poll();
  assert.doesNotMatch(d.querySelector('#folders-body').textContent,/private-demo/);
});

test('native copy uses typed fields and does not copy arbitrary wire values', async t => {
  const {d,calls}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots:[],connector_copy:{core:{name:'ComGu Core',description:'Owner-approved workspace'}},connector_copy_urls:{gemini_url:false}}),
    tools_state:()=>({surfaces:[{surface:'core',server_name:'legacy_core',capabilities:{}}]}),
    copy_connection_field:({field})=>{assert.ok(['core_name','core_description'].includes(field));return true;},
  }});
  d.querySelector('.nav-btn[data-page=connections]').click();await settle();
  const field=d.querySelector('[data-field-key=core-name]');
  assert.equal(field.value,'ComGu Core');
  field.closest('.field-row').querySelector('button').click();await settle();
  assert.deepEqual(JSON.parse(JSON.stringify(calls.find(c=>c.command==='copy_connection_field').args)), {field:'core_name'});
  assert.match(d.querySelector('#toast').textContent,/Copied/);
  assert.equal(d.querySelector('[data-field-key=core-wire]').value,'legacy_core');
});

test('selected provider readiness reports four items and does not activate routes', async t => {
  const channels=[{channel:'chatgpt_core',state:'listening',request_seen:true,detail:'local'},{channel:'oai_tunnel',state:'running',detail:'local only'}];
  const {d,w,calls}=await setup(t,false,false,{responses:{connections_state:()=>({channels})}});
  d.querySelector('.nav-btn[data-page=connections]').click();await settle();
  assert.equal(d.querySelector('#setup-route'),null);
  assert.ok(d.querySelector('#wizard')&&d.querySelector('#geminiCandidateSetup'));
  assert.equal(d.querySelectorAll('#geminiStages > li').length,4);
  assert.equal(d.querySelector('#wizard .step[data-step=connect]').classList.contains('is-done'),true);
  assert.equal(d.querySelector('#wizard .step[data-step=chatgpt]').classList.contains('is-done'),true);
  chooseRoute(d,'zrok2');assert.ok(d.querySelector('#geminiZrokSetup').open);
  assert.ok(!calls.some(c=>['set_provider_enabled','configure_openai_core','connect_hosted_zrok'].includes(c.command)));
  assert.equal(d.querySelector('#channels-body').closest('details').open,false);
});

test('desktop preferences use only reported native support and Quit is explicit', async t => {
  const prefs={autostart_available:true,autostart_enabled:false,tray_available:false,close_to_tray:false};
  const {d,w,calls,poll}=await setup(t,false,false,{responses:{
    desktop_preferences:()=>({...prefs}),
    set_desktop_preference:({name,enabled})=>{assert.equal(name,'autostart');prefs.autostart_enabled=enabled;return {...prefs};},
    desktop_quit:()=>true,
  }});
  d.querySelector('.nav-btn[data-page=connections]').click();d.querySelector('#setup-advanced').open=true;await settle();
  const start=()=>d.querySelector('[data-focus=desktop-preference-autostart]');
  assert.equal(start().getAttribute('aria-checked'),'false');
  assert.equal(d.querySelector('[data-focus=desktop-preference-close_to_tray]').disabled,true);
  start().click();await settle();assert.equal(start().getAttribute('aria-checked'),'true');
  const reads=calls.filter(c=>c.command==='desktop_preferences').length;
  await poll();assert.equal(calls.filter(c=>c.command==='desktop_preferences').length,reads);
  w.confirm=()=>false;d.querySelector('[data-focus=desktop-quit]').click();await settle();
  assert.ok(!calls.some(c=>c.command==='desktop_quit'));
  w.confirm=()=>true;d.querySelector('[data-focus=desktop-quit]').click();await settle();
  assert.equal(calls.filter(c=>c.command==='desktop_quit').length,1);
});


test('retained tray setting can be revoked even when the tray host is unavailable', async t => {
  const prefs={autostart_available:true,autostart_enabled:true,tray_available:false,close_to_tray:true};
  const {d,calls}=await setup(t,false,false,{responses:{
    desktop_preferences:()=>({...prefs}),
    set_desktop_preference:({name,enabled})=>{
      assert.deepEqual({name,enabled},{name:'close_to_tray',enabled:false});
      prefs.close_to_tray=false;return {...prefs};
    },
  }});
  d.querySelector('.nav-btn[data-page=connections]').click();d.querySelector('#setup-advanced').open=true;await settle();
  const tray=()=>d.querySelector('[data-focus=desktop-preference-close_to_tray]');
  assert.equal(tray().disabled,false);
  assert.equal(tray().getAttribute('aria-checked'),'true');
  assert.match(d.querySelector('#settings-body').textContent,/tray unavailable now/i);
  assert.match(d.querySelector('#settings-body').textContent,/system login policy may override/i);
  tray().click();await settle();
  assert.equal(tray().disabled,true);
  assert.equal(tray().getAttribute('aria-checked'),'false');
  assert.equal(calls.filter(c=>c.command==='set_desktop_preference').length,1);
});


test('canceled first setup without a profile permits only a deliberate fresh Start retry', async t => {
  let core='no_profile', canStart=true, starts=0;
  const {d,w,calls,poll}=await setup(t,true,true,{responses:{
    core_status:()=>({core,owned:false,owner_busy:core==='busy',can_start:canStart,profile:core==='refused'?'fixture':null,admitted:false}),
    core_start:()=>{starts++;throw 'First setup canceled.';},
  }});
  const power=d.querySelector('#native-core-power');
  assert.equal(power.disabled,false);
  power.click();await settle();assert.equal(starts,1);
  assert.equal(power.disabled,false,'fresh native no_profile response permits deliberate retry');
  power.click();await settle();assert.equal(starts,2);
  core='busy';await poll();assert.equal(power.disabled,true);
  power.dispatchEvent(new w.MouseEvent('click',{bubbles:true}));assert.equal(starts,2);
  core='refused';canStart=false;await poll();assert.equal(power.disabled,true);
  power.dispatchEvent(new w.MouseEvent('click',{bubbles:true}));assert.equal(starts,2);
  assert.ok(!calls.some(c=>['core_stop','folder_share','folder_add'].includes(c.command)));
});


test('busy and same-profile confirmed Stop retain only labeled last-known running jobs and freeze elapsed', async t => {
  let core='running', profile='fixture', clock=3000;
  const running={id:'active-job',kind:'command',state:'running',started_at:1000,created_at:1000,preview:'active fixture',command:'fixture private cmd',output:'last output'};
  const ended={id:'done-job',kind:'command',state:'succeeded',started_at:1000,finished_at:2000,created_at:1000,preview:'completed fixture'};
  const {d,w,calls,poll}=await setup(t,false,false,{responses:{
    core_status:()=>({core,profile,owned:core==='running',can_start:core==='not_connected',owner_busy:core==='busy',admitted:true}),
    activity_list:()=>({running:[running],history:[ended],revision:1}),
    owner_activity_snapshot:()=>({events:[{id:'event-1',kind:'device',source:'core',
      operation:'find',phase:'complete',timestamp_ms:1900,duration_ms:8,status:'ok'}],
      revision:'18:1',truncated:false}),
    activity_detail:()=>({...running,execution:{command:running.command,combined_output:running.output,output_source:'live_pty',exit_code:null}}),
  }});
  w.Date.now=()=>clock;
  d.querySelector('.nav-btn[data-page=activity]').click();await settle();
  await poll();
  d.querySelector('#running-list summary.job').click();await settle();
  assert.equal(d.querySelector('#running-list .job-side').textContent,'2s');
  assert.ok(d.querySelector('#running-list .job-dot.is-running'));
  assert.ok(d.querySelector('#history-list [data-device-action=find]'));
  assert.equal(d.querySelector('#copy-activity-json').disabled,false);
  const eventReads=calls.filter(c=>c.command==='owner_activity_snapshot').length;
  assert.match(d.querySelector('#detail-body').textContent,/last output/);
  const activityReads=calls.filter(c=>c.command==='activity_list').length;
  core='busy';clock=7000;await poll();
  assert.match(d.querySelector('#running-list').textContent,/Last reported activity/);
  assert.match(d.querySelector('#running-count').textContent,/last reported/i);
  assert.equal(d.querySelector('#running-list .job-side').textContent,'2s');
  assert.equal(d.querySelector('#running-list .job-dot.is-running'),null);
  assert.match(d.querySelector('#detail-body').textContent,/Last reported job detail/);
  assert.equal(calls.filter(c=>c.command==='activity_list').length,activityReads);
  assert.equal(calls.filter(c=>c.command==='owner_activity_snapshot').length,eventReads);
  assert.equal(d.querySelector('#history-list [data-device-action=find]'),null);
  assert.equal(d.querySelector('#copy-activity-json').disabled,true);
  core='running';clock=8000;await poll();
  assert.equal(d.querySelector('#running-list .job-side').textContent,'7s');
  core='not_connected';clock=13000;await poll();
  assert.match(d.querySelector('#history-list').textContent,/completed fixture/);
  assert.match(d.querySelector('#running-list').textContent,/Current running state is unknown/);
  assert.equal(d.querySelector('#running-list .job-side').textContent,'7s');
  clock=18000;await poll();assert.equal(d.querySelector('#running-list .job-side').textContent,'7s');
  const detailReads=calls.filter(c=>c.command==='activity_detail').length;
  d.querySelector('#running-list summary.job').click();await settle();
  assert.equal(calls.filter(c=>c.command==='activity_detail').length,detailReads);
  profile='other';await poll();
  assert.doesNotMatch(d.querySelector('#running-list').textContent,/active fixture/);
  assert.equal(d.querySelector('#history-list [data-device-action=find]'),null);
  assert.equal(d.querySelector('#copy-activity-json').disabled,true);
  assert.doesNotMatch(d.querySelector('#detail-body').textContent,/fixture private cmd|last output/);
});


test('retained hosted and manual route details are last-reported on busy and readiness does not stay green', async t => {
  let core='running';
  const roots=[{alias:'demo',path:'/fixture/demo',chatgpt:true,gemini:'read'}];
  const {d,w,poll}=await setup(t,false,false,{responses:{
    core_status:()=>({core,profile:'fixture',owned:true,owner_busy:core==='busy',can_start:false,admitted:true}),
    settings_summary:()=>({profile:'fixture',read_only:false,approved_roots:roots,connections:{}}),
    folder_list:()=>({roots,openai_setup_available:true,saved_providers:{oai_tunnel:{enabled:false,saved_ready:false}},hosted_zrok:{available:true,saved_ready:true,proof_ready:true,paired:true,resumable:true},
      manual_origin:{setup_available:true,local_port:43830,ready:true,cloudflared_configured:true,cloudflared_state:'ready'}}),
    connections_state:()=>({channels:[{channel:'gemini_gateway',state:'listening',request_seen:true,detail:'local'}]}),
  }});
  d.querySelector('.nav-btn[data-page=connections]').click();await settle();
  chooseRoute(d,'zrok2');
  assert.match(d.querySelector('#geminiStages').textContent,/Observed/);
  const key=d.querySelector('#apiKey');key.value='fixture-draft';
  core='busy';await poll();assert.equal(key.value,'');assert.equal(key.disabled,true);
  assert.doesNotMatch(d.querySelector('#geminiStages').textContent,/HTTPS.*: Observed/);
  assert.match(d.querySelector('#native-zrok').textContent,/public route proof succeeded.*last reported/i);
  assert.match(d.querySelector('#setup-advanced').textContent,/Local origin listening.*last reported/i);
  assert.match(d.querySelector('#setup-advanced').textContent,/Cloudflared helper reports ready.*last reported/i);
  assert.equal(d.querySelector('[data-focus=hosted-zrok-url]').disabled,true);
});


test('entering Setup never checks remotely; explicit Version launches one metadata-only check', async t => {
  let finish;
  const {d,w,calls,poll}=await setup(t,false,false,{responses:{
    update_status:()=>({state:'idle',current_version:'5.0.1'}),
    update_check:()=>new Promise(resolve=>{finish=resolve;}),
  }});
  d.querySelector('.nav-btn[data-page=connections]').click();d.querySelector('#setup-advanced').open=true;await settle();
  await poll();
  assert.ok(!calls.some(c=>['update_check','update_install'].includes(c.command)));
  d.querySelector('#version').click();await settle();assert.ok(finish);
  d.querySelector('#version').click();await settle();
  await poll();
  assert.equal(calls.filter(c=>c.command==='update_check').length,1);
  finish({state:'up_to_date',current_version:'5.0.1'});
  await settle();
  assert.ok(!calls.some(c=>c.command==='update_install'));
});


test('same-access patch description reflects actual operation capabilities, not saved full mode', async t => {
  const root={alias:'demo',path:'/fixture/demo',chatgpt:true,gemini:'full',gemini_equivalent_active:true,
    gemini_equivalent_available:true,gemini_command:true,gemini_command_active:true};
  let extra=true,readOnly=false,fail=false;
  const {d,w,poll}=await setup(t,false,false,{responses:{
    settings_summary:()=>({profile:'fixture',read_only:readOnly,approved_roots:[root],connections:{}}),
    folder_list:()=>({roots:[root],gemini_edit_backend_supported:true}),
    tools_state:()=>{
      if(fail)throw 'Unavailable';
      return {surfaces:[{surface:'gemini',server_name:'ComGu Gemini',capabilities:{read:true,edit:true,create:extra,move_file:extra,delete_file:extra,command:true},
        tools:['read','apply_patch','files_patch_v1','exec_command','write_stdin'].map(name=>({name,live:true}))}]};
    },
  }});
  assert.match(d.querySelector('#folders-body').textContent,/Renaming this folder revokes its saved Gemini/);
  d.querySelector('.nav-btn[data-page=connections]').click();await settle(); chooseRoute(d,'zrok2');
  const body=()=>d.querySelector('#setup-body').textContent;
  assert.match(body(),/Core reports apply_patch operations: Create, Edit, Move \/ rename, Delete/);
  assert.match(body(),/Legacy Edit and files_patch_v1.*existing files only/);
  assert.doesNotMatch(body(),/No file creation, deletion or rename through these edit tools/);
  assert.match(body(),/Core reports project command tools: exec_command, write_stdin/);
  const locale=d.querySelector('#locale-select');locale.value='th';locale.dispatchEvent(new w.Event('change'));await settle();
  assert.match(body(),/Core รายงานการทำงานของ apply_patch: สร้าง, แก้ไข, ย้าย \/ เปลี่ยนชื่อ, ลบ/);
  locale.value='en';locale.dispatchEvent(new w.Event('change'));await settle();
  extra=false;await poll();assert.match(body(),/No file creation, deletion or rename through these edit tools/);
  extra=true;readOnly=true;await poll();assert.doesNotMatch(body(),/Core reports apply_patch operations/);
  readOnly=false;fail=true;await poll();assert.doesNotMatch(body(),/Core reports apply_patch operations/);
});

test('expanded Activity follows its durable ID into History; late output cannot populate another disclosure', async t => {
  let aDone=false, hold=false, resolveA;
  const a={id:'activity-A',kind:'exec',state:'running',created_at:10,started_at:11,preview:'A'},
        b={id:'activity-B',kind:'exec',state:'running',created_at:20,started_at:21,preview:'B'};
  function detail(job) {
    return {...job, copy_revision:'revision-'+job.id, command_truncated:false,
      command:'DO NOT DISPLAY RAW PAYLOAD',output:'DO NOT DISPLAY RAW OUTPUT',
      execution:{command:'command '+job.id,cwd:'/demo',output_source:job.state==='running'?'live_pty':'recorded_summary',
        combined_output:'output '+job.id,output_truncated:false,exit_code:job.state==='succeeded'?0:null}};
  }
  const {d,calls,poll}=await setup(t,false,false,{responses:{
    activity_list:()=>({revision:aDone?2:1,running:aDone?[b]:[a],history:aDone?[{...a,state:'succeeded',finished_at:100}]:[]}),
    activity_detail:({id})=>id===a.id && hold ? new Promise(r=>{resolveA=r;}) :
      detail(id===a.id ? {...a,state:aDone?'succeeded':'running'} : b),
    activity_copy:()=>true,
  }});
  d.querySelector('nav [data-page=activity]').click();await settle();
  assert.equal(calls.filter(c=>c.command==='activity_detail').length,0);
  const row=id=>d.querySelector('details.tool > summary[data-job-id="'+id+'"]');
  row(a.id).click();await settle();
  const panel=d.querySelector('[data-panel=activity]');panel.scrollTop=47;
  const history=d.querySelector('#history-list');
  history.scrollTop=31;
  aDone=true;hold=true;await poll();
  assert.equal(typeof resolveA,'function');
  assert.equal(row(a.id).closest('[role=list]').id,'history-list');
  assert.equal(row(a.id).parentElement.open,true);
  assert.equal(row(b.id).parentElement.open,false);
  assert.equal(d.querySelector('#detail-card').closest('details'),row(a.id).parentElement);
  assert.equal(panel.scrollTop,47);
  assert.equal(history.scrollTop,31);
  assert.equal(row(a.id).getAttribute('aria-expanded'),'true');
  row(b.id).click();await settle();
  resolveA(detail({...a,state:'succeeded'}));await settle();await settle();
  const current=d.querySelector('#detail-body');
  assert.match(current.textContent,/output activity-B/);
  assert.doesNotMatch(current.textContent,/activity-A|DO NOT DISPLAY/);
  assert.equal(row(a.id).parentElement.open,false);
  assert.equal(d.querySelector('#detail-card').closest('details'),row(b.id).parentElement);
  const copy=[...current.querySelectorAll('button')].find(el=>el.textContent==='Copy output');
  assert.equal(copy.disabled,true);copy.click();await settle();
  assert.equal(calls.some(c=>c.command==='activity_copy'),false);
  const cmd=[...current.querySelectorAll('button')].find(el=>el.textContent==='Copy command');
  assert.ok(!cmd.disabled);cmd.click();await settle();
  assert.deepEqual(JSON.parse(JSON.stringify(calls.find(c=>c.command==='activity_copy').args)),
    {id:b.id,field:'command',revision:'revision-'+b.id});
  row(b.id).click();await settle();
  assert.equal(row(b.id).parentElement.open,false);
  assert.equal(row(b.id).getAttribute('aria-expanded'),'false');
  assert.equal(d.querySelector('#detail-card').parentElement.id,'activity-detail-park');
});

test('multi-folder zrok verifies only the selected primary; scope changes invalidate stale drafts',async t=>{
  const status={available:true,saved_ready:false,proof_ready:false,paired:false,resumable:false,busy:false};
  const roots=[{alias:'z',path:'/z',gemini:'edit'},{alias:'a',path:'/a',gemini:'read'},{alias:'off',path:'/off',gemini:'off'}];
  const {d,w,calls,poll}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots:[...roots],hosted_zrok:status}),connect_hosted_zrok:()=>true,
  }});
  d.querySelector('nav [data-page=connections]').click();await settle();
  chooseRoute(d,'zrok2');await settle();
  const draft=()=>d.querySelector('[data-zrok-hosted-setup]');
  draft().open=true;await settle();
  const old=draft().querySelector('form'), uri='https://fixture.shares.zrok.io';
  assert.deepEqual([...old.elements.primary.options].map(o=>o.value),['a','z']);
  old.elements.primary.value='z';old.elements.issuer.value=uri;
  roots.reverse();await poll();assert.equal(draft().querySelector('form'),old);
  roots.find(r=>r.alias==='a').gemini='off';await poll();
  assert.ok(!old.isConnected);old.dispatchEvent(new w.Event('submit',{bubbles:true,cancelable:true}));
  assert.ok(!calls.some(c=>c.command==='connect_hosted_zrok'));
  draft().open=true;await settle();
  status.saved_ready=true;await poll();
  draft().open=true;await settle();
  const form=draft().querySelector('form');form.elements.issuer.value=uri;
  // A retained legacy route is manual until the owner explicitly chooses otherwise.
  assert.equal(form.elements.resumeOnStartup.checked,false);
  form.elements.resumeOnStartup.checked=true;
  form.dispatchEvent(new w.Event('submit',{bubbles:true,cancelable:true}));await settle();
  assert.deepEqual(JSON.parse(JSON.stringify(calls.find(c=>c.command==='connect_hosted_zrok').args)),{issuer:uri,selectedRoot:'z',resumeOnStartup:true});
  status.busy=true;await poll();
  assert.equal(draft(),null);
  assert.match(d.querySelector('#setup-body').textContent,/connection operation is in progress/);
  assert.ok(!d.querySelector('[data-focus=hosted-zrok-url]'));
  assert.ok(d.querySelector('[data-focus=hosted-zrok-stop]'));
});


test('managed Tailscale opens only one native-gated exact issuer, never a caller-selected local port', async t => {
  const status={available:true,busy:false,retained:false,proof_ready:false,paired:false,resumable:false};
  const roots=[{alias:'project',path:'/project',gemini:'read',chatgpt:false}];
  const {d,w,calls,poll}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots,hosted_tailscale:status}),
    connect_hosted_tailscale:()=>{status.retained=true;status.proof_ready=true;return true;},
    stop_hosted_tailscale:()=>{status.retained=false;status.proof_ready=false;return true;},
  }});
  d.querySelector('nav [data-page=connections]').click();await settle();
  chooseRoute(d,'tailscale');await settle();
  assert.ok(!calls.some(c=>c.command==='connect_hosted_tailscale'));
  const draft=d.querySelector('[data-managed-tailscale]');
  draft.open=true;await settle();
  const form=draft.querySelector('form');
  form.elements.issuer.value='https://fixture.tailnet.ts.net/comgu';
  form.dispatchEvent(new w.Event('submit',{bubbles:true,cancelable:true}));await settle();
  assert.deepEqual(JSON.parse(JSON.stringify(calls.find(c=>c.command==='connect_hosted_tailscale').args)),{
    issuer:'https://fixture.tailnet.ts.net/comgu',selectedRoot:'project'});
  assert.ok(d.querySelector('#native-tailscale [data-focus=hosted-tailscale-url]'));
  assert.equal(form.elements.port,undefined);
  assert.equal(calls.filter(c=>c.command==='arm_hosted_tailscale_pairing').length,0);
  assert.match(d.querySelector('#geminiStages').textContent,/OAuth session resumable: Not yet observed/);
  status.proof_ready=false;await poll();
  assert.ok(!d.querySelector('[data-focus=hosted-tailscale-url]'));
  assert.ok(!d.querySelector('[data-managed-tailscale]'));
  d.querySelector('[data-focus=hosted-tailscale-stop]').click();await settle();
  assert.equal(calls.filter(c=>c.command==='stop_hosted_tailscale').length,1);
});


test('Tailscale with historical paired flag and expired refresh may explicitly request native repair',async t=>{
  const status={available:true,busy:false,retained:true,proof_ready:true,paired:true,resumable:true};
  const roots=[{alias:'project',path:'/project',gemini:'read',chatgpt:false}];
  let outcome='The gateway is not ready for a new local pairing.';
  const {d,calls,poll}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots,hosted_tailscale:status}),
    arm_hosted_tailscale_pairing:()=>{throw outcome;},
  }});
  d.querySelector('nav [data-page=connections]').click();await settle();
  chooseRoute(d,'tailscale');await settle();
  const pair=()=>d.querySelector('[data-focus=hosted-tailscale-pair]');
  assert.match(pair().textContent,/View.*pairing details/i);
  assert.match(d.querySelector('#native-tailscale').textContent,/retained OAuth pairing is resumable/);
  assert.equal(calls.filter(c=>c.command==='arm_hosted_tailscale_pairing').length,0);
  status.resumable=false;await poll();
  assert.ok(pair());
  assert.match(d.querySelector('#setup-body').textContent,/earlier OAuth pairing cannot resume/);
  assert.ok(!calls.some(c=>c.command==='arm_hosted_tailscale_pairing'));
  pair().click();await settle();
  assert.equal(calls.filter(c=>c.command==='arm_hosted_tailscale_pairing').length,1);
  assert.match(d.querySelector('#toast').textContent,/cannot start a new OAuth pairing/);
  outcome='unexpected secret-like stderr fixture';
  pair().click();await settle();
  assert.doesNotMatch(d.body.textContent,/unexpected secret-like stderr fixture/);
});

test('Tailscale ambiguous mapping and cleanup failure have separate fixed diagnostics, never auto-retry',async t=>{
  const status={available:true,busy:false,retained:false,proof_ready:false,paired:false,resumable:false};
  const roots=[{alias:'project',path:'/project',gemini:'read',chatgpt:false}];
  let outcome='Tailscale did not confirm the exact mapping; the session was closed without retrying.';
  const {d,w,calls}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots,hosted_tailscale:status}),
    connect_hosted_tailscale:()=>{throw outcome;},
  }});
  d.querySelector('nav [data-page=connections]').click();await settle();chooseRoute(d,'tailscale');await settle();
  async function submit() {
    const draft=d.querySelector('[data-managed-tailscale]');draft.open=true;await settle();
    const form=draft.querySelector('form');form.elements.issuer.value='https://fixture.tailnet.ts.net/comgu';
    form.dispatchEvent(new w.Event('submit',{bubbles:true,cancelable:true}));await settle();
  }
  await submit();assert.match(d.querySelector('#toast').textContent,/closed without retrying/);
  outcome='The local listener is closed, but Tailscale removal could not be confirmed.';
  await submit();assert.match(d.querySelector('#toast').textContent,/removal.*could not be confirmed/);
  assert.equal(calls.filter(c=>c.command==='connect_hosted_tailscale').length,2);
});


test('native cancellation of changed-scope Tailscale regrant sends no ticket or automatic follow-up',async t=>{
  const status={available:true,busy:false,retained:false,proof_ready:false,paired:false,resumable:false};
  const roots=[{alias:'project',path:'/project',gemini:'full',chatgpt:false}];
  const {d,w,calls,poll}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots,hosted_tailscale:status}),
    connect_hosted_tailscale:()=>false, // the second native approval declines
  }});
  d.querySelector('nav [data-page=connections]').click();await settle();chooseRoute(d,'tailscale');await settle();
  const draft=d.querySelector('[data-managed-tailscale]');draft.open=true;await settle();
  const form=draft.querySelector('form');form.elements.issuer.value='https://fixture.tailnet.ts.net/comgu';
  form.dispatchEvent(new w.Event('submit',{bubbles:true,cancelable:true}));await settle();
  await poll();await poll();
  assert.equal(calls.filter(c=>c.command==='connect_hosted_tailscale').length,1);
  assert.deepEqual(JSON.parse(JSON.stringify(calls.find(c=>c.command==='connect_hosted_tailscale').args)),{
    issuer:'https://fixture.tailnet.ts.net/comgu',selectedRoot:'project'});
  assert.ok(!calls.some(c=>c.command.includes('regrant')||c.command==='arm_hosted_tailscale_pairing'));
  assert.ok(!d.querySelector('[data-focus=hosted-tailscale-pair]'));
});


test('Classic Windows folder actions keep the initial Gemini-only selection disjoint from GPT', async t=>{
  for(const [platform,available,admitted] of [['windows',true,true],['windows',false,true],['linux',true,true],['windows',true,false]]){
    const {d,calls}=await setup(t,false,false,{editor:{gemini_folder_add_available:available},responses:{
      core_status:()=>({owned:admitted,can_start:false,core:'running',admitted:true,profile:'fixture',platform}),
      folder_add_gemini:()=>false, // cancelling the native picker never falls back to GPT
    }});
    const g=d.querySelector('#home-add-gemini'),normal=d.querySelector('#home-add-folder');
    assert.equal(normal.textContent.trim(),platform==='windows'?'GPT':'Add');
    assert.equal(g.hidden,platform!=='windows');
    assert.equal(g.disabled,platform!=='windows'||!available||!admitted);
    g.click();await settle();
    assert.equal(calls.filter(c=>c.command==='folder_add_gemini').length,platform==='windows'&&available&&admitted?1:0);
    assert.ok(!calls.some(c=>['folder_add','folder_share'].includes(c.command)));
  }
});

test('legacy dotmai row is not rendered and grant-change channel details stay visible', async t => {
  const channels = [
    { channel: 'chatgpt_core', state: 'listening', request_seen: true, detail: 'local' },
    { channel: 'dotmai', state: 'not_configured', detail: 'No distinct Dotmai transport is shipped in v5.' },
    { channel: 'gemini_gateway', state: 'stopped', detail: 'Gemini connector pairing was revoked because the Gemini grant changed — re-pair' },
    { channel: 'zrok2', state: 'stopped', detail: 'saved route invalidated by grant change — verify again' },
  ];
  const { d } = await setup(t, false, false, { responses: { connections_state: () => ({ channels }) } });
  d.querySelector('.nav-btn[data-page=connections]').click(); await settle();
  const body = d.querySelector('#channels-body').textContent;
  assert.ok(!body.includes('dotmai'));
  assert.match(body, /pairing was revoked because the Gemini grant changed/);
  assert.match(body, /saved route invalidated by grant change/);
});

test('Gemini account list shows count, timestamps, add and per-account revoke without secrets', async t => {
  const accounts = [
    {account_id:'a'.repeat(64), client_id_prefix:'AAAA1111', paired_at:1700000000000, last_used:1700000060000, access_active:true, refresh_active:true},
    {account_id:'b'.repeat(64), client_id_prefix:'BBBB2222', paired_at:1700000000000, last_used:0, access_active:false, refresh_active:true},
  ];
  const status = {available:true,saved_ready:true,proof_ready:true,paired:true,resumable:true,accounts,max_accounts:8};
  const roots=[{alias:'demo',path:'/demo',chatgpt:false,gemini:'read'}];
  const {d,calls}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots,hosted_zrok:status}),
    arm_hosted_zrok_pairing:()=>true,
    revoke_gemini_account:({accountId})=>{ const index=accounts.findIndex(a=>a.account_id===accountId); if(index>=0) accounts.splice(index,1); return true; },
  }});
  d.querySelector('.nav-btn[data-page=connections]').click(); await settle();
  chooseRoute(d,'zrok2'); await settle();
  const box=d.querySelector('#geminiAccounts');
  assert.equal(box.hidden,false);
  assert.match(box.textContent,/2 of 8 accounts paired/);
  assert.match(box.textContent,/Client AAAA1111/);
  assert.match(box.textContent,/Client BBBB2222/);
  assert.match(box.textContent,/Access token active/);
  assert.match(box.textContent,/Access token expired; refresh available/);
  assert.match(box.textContent,/Not used yet/);
  assert.ok(!box.textContent.includes('a'.repeat(64)));
  assert.equal(d.querySelector('#geminiCandidateSetup input[type=password]'),null);
  assert.equal(d.querySelector('#geminiCandidateSetup [name=pin], #geminiCandidateSetup [name=clientSecret]'),null);
  const add=d.querySelector('[data-focus=gemini-account-add-zrok]');
  assert.ok(add); add.click(); await settle();
  const arm=calls.filter(c=>c.command==='arm_hosted_zrok_pairing');
  assert.equal(arm.length,1);
  assert.deepEqual(JSON.parse(JSON.stringify(arm[0].args)),{add:true});
  const revoke=d.querySelector('[data-focus=gemini-account-revoke-zrok-AAAA1111]');
  assert.ok(revoke); revoke.click(); await settle();
  const revoked=calls.filter(c=>c.command==='revoke_gemini_account');
  assert.equal(revoked.length,1);
  assert.deepEqual(JSON.parse(JSON.stringify(revoked[0].args)),{route:'zrok',accountId:'a'.repeat(64)});
  assert.match(d.querySelector('#toast').textContent,/Gemini account revoked/);
  assert.match(d.querySelector('#geminiAccounts').textContent,/1 of 8 accounts paired/);
  assert.equal(d.querySelector('[data-focus=gemini-account-revoke-zrok-AAAA1111]'),null);
});

test('Gemini account cap and multiple active routes hide add with fixed explanations', async t => {
  const roots=[{alias:'demo',path:'/demo',chatgpt:false,gemini:'read'}];
  const accounts=Array.from({length:8},(_,i)=>({account_id:String(i).repeat(64),client_id_prefix:'CAP'+String(i).padStart(5,'0'),paired_at:1700000000000,last_used:0,access_active:true,refresh_active:true}));
  const zrok={available:true,saved_ready:true,proof_ready:true,paired:true,resumable:true,accounts,max_accounts:8};
  const {d}=await setup(t,false,false,{responses:{folder_list:()=>({roots,hosted_zrok:zrok})}});
  d.querySelector('.nav-btn[data-page=connections]').click(); await settle();
  chooseRoute(d,'zrok2'); await settle();
  assert.equal(d.querySelector('[data-focus=gemini-account-add-zrok]'),null);
  assert.match(d.querySelector('#geminiAccounts').textContent,/All 8 Gemini account slots are in use/);
  zrok.accounts=accounts.slice(0,2);
  const tailscale={available:true,busy:false,retained:true,proof_ready:true,paired:true,resumable:true,accounts:[{account_id:'c'.repeat(64),client_id_prefix:'TS000001',paired_at:1700000000000,last_used:0,access_active:true,refresh_active:true}],max_accounts:8};
  const second=await setup(t,false,false,{responses:{folder_list:()=>({roots,hosted_zrok:zrok,hosted_tailscale:tailscale})}});
  second.d.querySelector('.nav-btn[data-page=connections]').click(); await settle();
  chooseRoute(second.d,'zrok2'); await settle();
  assert.equal(second.d.querySelector('[data-focus=gemini-account-add-zrok]'),null);
  assert.match(second.d.querySelector('#geminiAccounts').textContent,/requires exactly one verified Gemini route/);
});

test('Tailscale account add and revoke use the tailscale route and map AccountLimit', async t => {
  const roots=[{alias:'demo',path:'/demo',chatgpt:false,gemini:'read'}];
  const accounts=[{account_id:'d'.repeat(64),client_id_prefix:'TS123456',paired_at:1700000000000,last_used:1700000060000,access_active:true,refresh_active:true}];
  const status={available:true,busy:false,retained:true,proof_ready:true,paired:true,resumable:true,accounts,max_accounts:8};
  const {d,calls}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots,hosted_tailscale:status}),
    arm_hosted_tailscale_pairing:({add})=>{ if(add) throw 'All 8 Gemini account slots are in use. Revoke an account before adding another.'; return true; },
    revoke_gemini_account:()=>true,
  }});
  d.querySelector('.nav-btn[data-page=connections]').click(); await settle();
  chooseRoute(d,'tailscale'); await settle();
  const add=d.querySelector('[data-focus=gemini-account-add-tailscale]');
  assert.ok(add); add.click(); await settle();
  const arm=calls.filter(c=>c.command==='arm_hosted_tailscale_pairing');
  assert.equal(arm.length,1);
  assert.deepEqual(JSON.parse(JSON.stringify(arm[0].args)),{add:true});
  assert.match(d.querySelector('#toast').textContent,/All 8 Gemini account slots are in use/);
  const revoke=d.querySelector('[data-focus=gemini-account-revoke-tailscale-TS123456]');
  assert.ok(revoke); revoke.click(); await settle();
  const revoked=calls.filter(c=>c.command==='revoke_gemini_account');
  assert.equal(revoked.length,1);
  assert.deepEqual(JSON.parse(JSON.stringify(revoked[0].args)),{route:'tailscale',accountId:'d'.repeat(64)});
});

test('hosted zrok add maps AccountLimit to the fixed limit message', async t => {
  const roots=[{alias:'demo',path:'/demo',chatgpt:false,gemini:'read'}];
  const accounts=[{account_id:'f'.repeat(64),client_id_prefix:'ZR123456',paired_at:1700000000000,last_used:0,access_active:true,refresh_active:true}];
  const status={available:true,saved_ready:true,proof_ready:true,paired:true,resumable:true,accounts,max_accounts:8};
  const {d,calls}=await setup(t,false,false,{responses:{
    folder_list:()=>({roots,hosted_zrok:status}),
    arm_hosted_zrok_pairing:()=>{ throw 'All 8 Gemini account slots are in use. Revoke an account before adding another.'; },
  }});
  d.querySelector('.nav-btn[data-page=connections]').click(); await settle();
  chooseRoute(d,'zrok2'); await settle();
  d.querySelector('[data-focus=gemini-account-add-zrok]').click(); await settle();
  assert.equal(calls.filter(c=>c.command==='arm_hosted_zrok_pairing').length,1);
  assert.match(d.querySelector('#toast').textContent,/All 8 Gemini account slots are in use/);
});

test('read-only Gemini accounts still render and allow owner revoke without widening tools', async t => {
  const roots=[{alias:'demo',path:'/demo',chatgpt:false,gemini:'read'}];
  const accounts=[{account_id:'e'.repeat(64),client_id_prefix:'RO123456',paired_at:1700000000000,last_used:0,access_active:true,refresh_active:true}];
  const status={available:true,saved_ready:true,proof_ready:true,paired:true,resumable:true,accounts,max_accounts:8};
  const {d,calls}=await setup(t,false,false,{readOnly:true,responses:{
    folder_list:()=>({roots,hosted_zrok:status}),
    revoke_gemini_account:()=>true,
  }});
  d.querySelector('.nav-btn[data-page=connections]').click(); await settle();
  chooseRoute(d,'zrok2'); await settle();
  assert.match(d.querySelector('#geminiAccounts').textContent,/1 of 8 accounts paired/);
  const revoke=d.querySelector('[data-focus=gemini-account-revoke-zrok-RO123456]');
  assert.ok(revoke && !revoke.disabled);
  revoke.click(); await settle();
  assert.equal(calls.filter(c=>c.command==='revoke_gemini_account').length,1);
  assert.ok(!calls.some(c=>['set_permission','set_read_only','folder_share'].includes(c.command)));
});

test('idle polling backs off to five seconds while a running job keeps the fast cadence', async t => {
  let running = [];
  const { poll, pollDelays } = await setup(t, false, false, { responses: {
    activity_list: () => ({ running, history: [], revision: 1 }),
  } });
  assert.equal(pollDelays.at(-1), 5000);
  running = [{ id: 'job-live', kind: 'command', state: 'running', created_at: 1000, started_at: 1000, preview: 'work', command: 'work' }];
  await poll();
  assert.equal(pollDelays.at(-1), 2000);
  running = [];
  await poll();
  assert.equal(pollDelays.at(-1), 5000);
});
