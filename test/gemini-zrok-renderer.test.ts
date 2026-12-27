import { readFile } from 'node:fs/promises';
import { JSDOM } from 'jsdom';
import { expect, it, vi } from 'vitest';
import { EN, TH, translate } from '../src/shared/i18n/catalog.js';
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
  const renew = vi.fn();
  const addAccount = vi.fn();
  const stop = vi.fn().mockResolvedValue({ ok: true });
  const editor = mod.createGeminiZrokEditor({
    document, api: { getGeminiZrokStatus: get, connectGeminiZrok: connect, renewGeminiZrokPairing: renew,
      addGeminiZrokAccount: addAccount, stopGeminiZrok: stop } satisfies Pick<AppApi,
      'getGeminiZrokStatus' | 'connectGeminiZrok' | 'renewGeminiZrokPairing' | 'addGeminiZrokAccount' | 'stopGeminiZrok'>,
    tr: (key: keyof typeof EN, values?: Record<string, string | number>) => translate(locale, key, values),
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
  return { $, get, connect, renew, addAccount, stop, open, enter, editor,
    regainedFocus: () => dom.window.dispatchEvent(new dom.window.Event('focus')) };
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

it('offers an explicit new OAuth pairing button that reveals fresh ID, secret and approval PIN', async t => {
  const f = await fixture(t);
  await f.open();
  f.get.mockResolvedValueOnce({ ok: true, data: { saved: route, listening: true, paired: true } });
  f.$<HTMLButtonElement>('geminiZrokRefresh').click();
  await tick();
  const renew = f.$<HTMLButtonElement>('geminiZrokRenew');
  expect(renew.hidden).toBe(false);
  expect(f.$('geminiZrokDetails').hidden).toBe(true);
  f.get.mockResolvedValue({ ok: true, data: { saved: route, listening: true, paired: false } });
  f.renew.mockResolvedValueOnce({ ok: true, data: { mcpUrl: host + '/mcp', workspaceLabel: 'repo',
    clientId: 'new-id', clientSecret: 'new-secret', pin: 'NEW-PIN-CODE', reused: false,
    setup: { saved: route, listening: true, paired: false } } });
  renew.click();
  await tick();
  expect(f.renew).toHaveBeenCalledExactlyOnceWith();
  expect(f.connect).not.toHaveBeenCalled();
  expect(f.$('geminiZrokDetails').hidden).toBe(false);
  expect(f.$<HTMLInputElement>('geminiZrokClient').value).toBe('new-id');
  expect(f.$<HTMLInputElement>('geminiZrokSecret').value).toBe('new-secret');
  expect(f.$<HTMLInputElement>('geminiZrokPin').value).toBe('NEW-PIN-CODE');
  expect(f.$<HTMLInputElement>('geminiZrokSecret').type).toBe('password');
});

for (const locale of ['en', 'th'] as const) {
  it(`requires a deliberate new verification after a zrok warning (${locale})`, async t => {
    const f = await fixture(t, locale);
    const verify = f.$<HTMLButtonElement>('geminiZrokVerify');
    const feedback = f.$('geminiZrokFeedback');
    const assertNoDetails = () => {
      expect(f.$('geminiZrokDetails').hidden).toBe(true);
      for (const id of ['geminiZrokMcpUrl', 'geminiZrokClient', 'geminiZrokSecret', 'geminiZrokPin']) {
        expect(f.$(id)).toBeNull();
      }
    };
    await f.open();
    f.enter();
    f.connect.mockResolvedValue({ ok: false, error: 'GEMINI_ZROK_INTERSTITIAL' });
    verify.click();
    await tick();
    expect(feedback.textContent).toContain('Visit Share');
    expect(feedback.textContent).toMatch(locale === 'en' ? /warning.*not verified/i : /หน้าเตือน.*ยังไม่ผ่านการตรวจ/);
    expect(feedback.textContent).toMatch(locale === 'en' ? /recognize this as your own share/i : /แชร์ของคุณและรู้จักแชร์นี้/);
    expect(feedback.textContent).toMatch(locale === 'en' ? /return.*Verify again/i : /กลับมา.*ตรวจอีกครั้ง/);
    expect(feedback.textContent).toMatch(locale === 'en'
      ? /browser visit alone does not verify the link/i : /การเปิดในเบราว์เซอร์ไม่ใช่การยืนยันลิงก์/);
    assertNoDetails();

    // Returning from a browser is not a proof or a new opt-in.
    f.regainedFocus();
    await f.open();
    expect(f.connect).toHaveBeenCalledExactlyOnceWith(route);
    expect(verify.disabled).toBe(false);
    assertNoDetails();

    // Even an explicit new check can still see the provider's warning.
    verify.click();
    await tick();
    expect(f.connect).toHaveBeenCalledTimes(2);
    expect(f.connect).toHaveBeenNthCalledWith(2, route);
    expect(feedback.textContent).toContain('Visit Share');
    assertNoDetails();

    // Refusing the new native consent leaves the app idle and unpaired.
    f.connect.mockResolvedValueOnce({ ok: false, error: 'GEMINI_CANCELLED' });
    verify.click();
    await tick();
    f.regainedFocus();
    await tick();
    expect(f.connect).toHaveBeenCalledTimes(3);
    expect(feedback.textContent).toBe((locale === 'th' ? TH : EN)['setup.geminiCancelled']);
    assertNoDetails();

    // A successful proof is distinct from Gemini authorization or a file read.
    f.connect.mockResolvedValueOnce({ ok: true, data: { mcpUrl: host + '/mcp', workspaceLabel: 'repo',
      clientId: 'fixture-id', clientSecret: 'fixture-secret', pin: 'fixture-pin',
      setup: { saved: route, listening: true, paired: false } } });
    verify.click();
    await tick();
    expect(f.connect).toHaveBeenCalledTimes(4);
    expect(f.$('geminiZrokDetails').hidden).toBe(false);
    expect(feedback.textContent).toMatch(locale === 'en'
      ? /Public link routes to this ComGu listener.*Browser access and Gemini authorization are not yet verified/i
      : /ลิงก์นี้ชี้มาที่ ComGu เครื่องนี้.*ยังไม่ได้ยืนยันว่าเบราว์เซอร์เข้าได้หรือ Gemini อนุญาตแล้ว/);
    expect(feedback.textContent).toContain('Visit Share');
    expect(feedback.textContent).toMatch(locale === 'en' ? /your own share/i : /แชร์ของคุณ/);
  });
}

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


it('offers persistent Stop after a failed automatic resume without exposing credentials or retrying', async t => {
  const f = await fixture(t);
  f.get.mockResolvedValueOnce({ ok: true, data: { saved: route, autoResume: true, listening: false } });
  await f.open();
  expect(f.$('geminiZrokFeedback').textContent).toMatch(/did not resume/i);
  expect(f.$('geminiZrokDetails').hidden).toBe(true);
  const stop = f.$<HTMLButtonElement>('geminiZrokStop');
  expect(stop.hidden).toBe(false);
  expect(f.connect).not.toHaveBeenCalled();
  stop.click();
  await tick();
  expect(f.stop).toHaveBeenCalledOnce();
  expect(stop.hidden).toBe(true);
  expect(f.connect).not.toHaveBeenCalled();
});

it('offers an add-account action that shows fresh credentials without replacing existing accounts', async t => {
  const f = await fixture(t);
  await f.open();
  f.get.mockResolvedValueOnce({ ok: true, data: { saved: route, listening: true, paired: true,
    accounts: { paired: 1, pending: 0, limit: 8 } } });
  f.$<HTMLButtonElement>('geminiZrokRefresh').click();
  await tick();
  const add = f.$<HTMLButtonElement>('geminiZrokAdd');
  expect(add.hidden).toBe(false);
  expect(f.$('geminiZrokAccounts').textContent).toBe('Gemini accounts connected: 1 of 8');
  f.get.mockResolvedValue({ ok: true, data: { saved: route, listening: true, paired: true,
    accounts: { paired: 1, pending: 1, limit: 8 } } });
  f.addAccount.mockResolvedValueOnce({ ok: true, data: { mcpUrl: host + '/mcp', workspaceLabel: 'repo',
    clientId: 'second-id', clientSecret: 'second-secret', pin: 'SECOND-PIN', reused: false,
    setup: { saved: route, listening: true, paired: true, accounts: { paired: 1, pending: 1, limit: 8 } } } });
  add.click();
  await tick();
  expect(f.addAccount).toHaveBeenCalledExactlyOnceWith();
  expect(f.renew).not.toHaveBeenCalled();
  expect(f.$<HTMLInputElement>('geminiZrokClient').value).toBe('second-id');
  expect(f.$<HTMLInputElement>('geminiZrokSecret').value).toBe('second-secret');
  expect(f.$<HTMLInputElement>('geminiZrokPin').value).toBe('SECOND-PIN');
  expect(f.$('geminiZrokAccounts').textContent).toBe('Gemini accounts connected: 1 of 8');
});

it('hides the add-account action when all eight account slots are paired', async t => {
  const f = await fixture(t);
  await f.open();
  f.get.mockResolvedValueOnce({ ok: true, data: { saved: route, listening: true, paired: true,
    accounts: { paired: 8, pending: 0, limit: 8 } } });
  f.$<HTMLButtonElement>('geminiZrokRefresh').click();
  await tick();
  expect(f.$<HTMLButtonElement>('geminiZrokAdd').hidden).toBe(true);
  expect(f.$('geminiZrokAccounts').textContent).toContain('8');
});
