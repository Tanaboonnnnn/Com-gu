import { describe, expect, it, vi } from 'vitest';
import { offerZrokBrowserHandoff } from '../src/main/gemini-zrok-handoff.js';

const issuer = 'https://comgu-handoff-fixture.shares.zrok.io';

describe('explicit zrok browser handoff', () => {
  it('opens only the exact hosted HTTPS origin after the user chooses to open it', async () => {
    const show = vi.fn(async () => true);
    const open = vi.fn(async () => {});
    await offerZrokBrowserHandoff(issuer, async () => true, show, open);
    expect(show).toHaveBeenCalledExactlyOnceWith(issuer);
    expect(open).toHaveBeenCalledExactlyOnceWith(issuer);
    expect(show.mock.invocationCallOrder[0]).toBeLessThan(open.mock.invocationCallOrder[0]!);
  });

  it('does not open a browser on dismissal or if the approved scope changes while asking', async () => {
    const open = vi.fn(async () => {});
    await offerZrokBrowserHandoff(issuer, async () => true, async () => false, open);
    const current = vi.fn().mockResolvedValueOnce(true).mockResolvedValueOnce(false);
    const show = vi.fn(async () => true);
    await offerZrokBrowserHandoff(issuer, current, show, open);
    expect(show).toHaveBeenCalledOnce();
    expect(open).not.toHaveBeenCalled();
  });

  it('never prompts or opens URL impostors, path/query variants, or a retired setup', async () => {
    const current = vi.fn(async () => true);
    const show = vi.fn(async () => true);
    const open = vi.fn(async () => {});
    for (const malformed of [
      issuer + '.example.test', issuer + '/redirect', issuer + '?url=https://example.test',
      issuer + '/#warning', issuer + ':443', 'http://' + new URL(issuer).hostname,
      'https://user@' + new URL(issuer).hostname, 'https://fixture.share.zrok.io'
    ]) await offerZrokBrowserHandoff(malformed, current, show, open);
    expect(current).not.toHaveBeenCalled();
    await offerZrokBrowserHandoff(issuer, async () => false, show, open);
    expect(show).not.toHaveBeenCalled();
    expect(open).not.toHaveBeenCalled();
  });
});
