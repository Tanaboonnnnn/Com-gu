import { readFile } from 'node:fs/promises';
import { JSDOM } from 'jsdom';
import { expect, it, vi } from 'vitest';
import { EN, TH } from '../src/shared/i18n/catalog.js';
import type { AppApi } from '../src/preload/index.js';
import type { Root } from '../src/shared/types.js';

const approved: Root = { name: 'repo', path: '/tmp/only-a-fixture', enabled: true, gemini: 'read' };
const host = 'https://comgu-ui-fixture.shares.zrok.io';
const route = { issuer: host, selectedRoot: approved.name };
const tick = async () => { for (let i = 0; i < 12; i++) await Promise.resolve(); };

async function fixture(t: { onTestFinished: (action: () => void) => void }, locale: 'en' | 'th' = 'en') {
  const dom = new JSDOM(await readFile('src/renderer/index.html', 'utf8'));
  t.onTestFinished(() => dom.window.close());
  const document = dom.window.document;
  const file = '../src/renderer/gemini-zrok-editor.js';
  const mod = await import(file).catch(() => null);
  expect(mod?.createGeminiZrokEditor, 'Setup needs a dedicated optional zrok control').toBeTypeOf('function');
  const get = vi.fn().mockResolvedValue({ ok: true, data: { listening: false } });
  const connect = vi.fn();
  const stop = vi.fn().mockResolvedValue({ ok: true });
  const editor = mod.createGeminiZrokEditor({
    document, api: { getGeminiZrokStatus: get, connectGeminiZrok: connect, stopGeminiZrok: stop } satisfies Pick<AppApi,
      'getGeminiZrokStatus' | 'connectGeminiZrok' | 'stopGeminiZrok'>,
    tr: (key: keyof typeof EN) => (locale === 'th' ? TH : EN)[key],
    changed() {}, tailscaleActive: () => false,
    copyRow: (_label: string, value: string, _what: string, options: { id: string; privateValue?: boolean }) => {
      const box = document.createElement('input');
      box.id = options.id;
      box.type = options.privateValue ? 'password' : 'text';
      box.value = value;
      return box;
    }
  });
  const $ = <E extends HTMLElement>(id: string): E => document.getElementById(id) as E;
  editor.sync(true, [approved], 'scope1');
  async function open() {
    const panel = $<HTMLDetailsElement>('geminiZrokSetup');
    panel.open = true;
    panel.dispatchEvent(new dom.window.Event('toggle'));
    await tick();
  }
  function enter() {
    const input = $<HTMLInputElement>('geminiZrokIssuer');
    input.value = host;
    input.dispatchEvent(new dom.window.Event('input'));
    const folder = $<HTMLSelectElement>('geminiZrokFolder');
    folder.value = approved.name;
    folder.dispatchEvent(new dom.window.Event('change'));
  }
  return { $, get, connect, stop, open, enter, editor };
}

it('opts in only by explicit click and shows masked setup details only after the verified route result', async t => {
  const f = await fixture(t);
  expect(f.$<HTMLDetailsElement>('geminiZrokSetup').open).toBe(false);
  expect(f.connect).not.toHaveBeenCalled();
  expect(f.get).not.toHaveBeenCalled();
  await f.open();
  expect(f.connect).not.toHaveBeenCalled();
  expect(f.get).toHaveBeenCalledOnce();
  f.enter();
  f.connect.mockResolvedValueOnce({ ok: true, data: { mcpUrl: host + '/mcp', workspaceLabel: 'repo',
    clientId: 'fixture-id', clientSecret: 'fixture-secret', pin: 'fixture-pin',
    setup: { saved: route, listening: true, paired: false } } });
  f.$<HTMLButtonElement>('geminiZrokVerify').click();
  await tick();
  expect(f.connect).toHaveBeenCalledExactlyOnceWith(route);
  expect(f.$('geminiZrokDetails').hidden).toBe(false);
  expect(f.$<HTMLInputElement>('geminiZrokSecret').type).toBe('password');
  expect(f.$<HTMLInputElement>('geminiZrokPin').type).toBe('password');
  expect(f.$('geminiZrokFeedback').textContent).toMatch(/approve|authorization/i);
  expect(f.$('geminiZrokFeedback').textContent).not.toMatch(/successfully read/i);
});

it('warning states explain that the route is blocked and do not expose setup credentials or retry', async t => {
  const f = await fixture(t, 'th');
  await f.open();
  f.enter();
  f.connect.mockResolvedValueOnce({ ok: false, error: 'GEMINI_ZROK_INTERSTITIAL' });
  f.$<HTMLButtonElement>('geminiZrokVerify').click();
  await tick();
  expect(f.$('geminiZrokFeedback').textContent).toMatch(/หน้าเตือน/);
  expect(f.$('geminiZrokDetails').hidden).toBe(true);
  expect(f.connect).toHaveBeenCalledOnce();
});

it('discards late credentials after a change to approved folders', async t => {
  const f = await fixture(t);
  await f.open();
  f.enter();
  let resolve!: (reply: unknown) => void;
  f.connect.mockImplementationOnce(() => new Promise(r => { resolve = r; }));
  f.$<HTMLButtonElement>('geminiZrokVerify').click();
  f.editor.sync(true, [], 'scope2');
  resolve({ ok: true, data: { mcpUrl: host + '/mcp', workspaceLabel: 'repo', clientSecret: 'fixture-stale',
    setup: { saved: route, listening: true } } });
  await tick();
  expect(f.$('geminiZrokDetails').hidden).toBe(true);
  expect(f.$('geminiZrokSecret')).toBeNull();
});

it('offers a Gemini-only folder without enabling its GPT access', async t => {
  const f = await fixture(t);
  f.editor.sync(true, [{ ...approved, enabled: false }], 'gemini-only');
  await f.open();
  f.enter();
  expect(f.$<HTMLSelectElement>('geminiZrokFolder').value).toBe('repo');
  expect(f.$<HTMLButtonElement>('geminiZrokVerify').disabled).toBe(false);
  expect(f.connect).not.toHaveBeenCalled();
});

for (const paired of [false, true]) it(`keeps a running listener until explicitly stopped (paired: ${paired})`, async t => {
  const f = await fixture(t);
  f.get.mockResolvedValue({ ok: true, data: { saved: route, listening: true, paired } });
  await f.open();
  expect(f.$<HTMLButtonElement>('geminiZrokVerify').disabled).toBe(true);
  expect(f.$<HTMLButtonElement>('geminiZrokStop').hidden).toBe(false);
  if (!paired) expect(f.$('geminiZrokFeedback').textContent).toMatch(/stop.*then verify/i);
  f.$('geminiZrokVerify').click();
  expect(f.connect).not.toHaveBeenCalled();
  f.get.mockResolvedValue({ ok: true, data: { saved: route, listening: false } });
  f.$('geminiZrokStop').click();
  await tick();
  expect(f.stop).toHaveBeenCalledOnce();
  expect(f.$<HTMLButtonElement>('geminiZrokVerify').disabled).toBe(false);
  expect(f.$<HTMLInputElement>('geminiZrokIssuer').value).toBe(host);
  expect(f.connect).not.toHaveBeenCalled();
});
