import { promises as fs } from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

const root = process.cwd();
const text = (file: string) => fs.readFile(path.join(root, file), 'utf8');

describe('Setup startup and extension-free settings', () => {
  it('shows an OS launch-at-login control and wires it through the dedicated IPC API', async () => {
    const [html, renderer, preload] = await Promise.all([
      text('src/renderer/index.html'),
      text('src/renderer/main.ts'),
      text('src/preload/index.ts')
    ]);
    expect(html).toContain('id="launchAtLogin"');
    expect(html).toContain('data-i18n="setup.launchAtLogin"');
    expect(renderer).toContain('api.getLaunchAtLogin()');
    expect(renderer).toContain('api.setLaunchAtLogin(');
    expect(preload).toContain("getLaunchAtLogin: () => call<LaunchAtLoginState>('startup:get')");
    expect(preload).toContain("setLaunchAtLogin: (enabled: boolean) => call<LaunchAtLoginState>('startup:set'");
  });

  it('removes browser selection and detection across Setup, preload and IPC', async () => {
    const [html, renderer, preload, ipc] = await Promise.all([
      text('src/renderer/index.html'),
      text('src/renderer/main.ts'),
      text('src/preload/index.ts'),
      text('src/main/ipc.ts')
    ]);
    expect(html).not.toContain('browserPreference');
    expect(renderer).not.toMatch(/browserPreference|getBrowserFamilies/);
    expect(preload).not.toMatch(/getBrowserFamilies|browser:list/);
    expect(ipc).not.toMatch(/browser:list|installedBrowserFamilies/);
  });

  it('keeps the active UI settings merge but does not write legacy browser preferences', async () => {
    const [preload, ipc, renderer] = await Promise.all([
      text('src/preload/index.ts'),
      text('src/main/ipc.ts'),
      text('src/renderer/main.ts')
    ]);
    expect(preload).toContain("ui: Config['ui'];");
    expect(ipc).toContain('autoConnect: z.boolean()');
    expect(renderer).toContain("autoConnect: $<HTMLInputElement>('autoConnect').checked");
    expect(renderer).toContain('ui: previous.ui');
    expect(preload).not.toContain("browser: Config['browser'];");
    expect(ipc).not.toMatch(/browser:\s*z\.object|current\.browser\.preference/);
    expect(renderer).not.toMatch(/browser:\s*(?:\{|previous\.browser)/);
  });
});
