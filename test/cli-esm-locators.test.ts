import { execFileSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { expect, it } from 'vitest';
import { build } from 'vite';
import { makeTempDir, removeTempDir } from './helpers.js';

it('resolves CLI resources from real Node ESM without Electron or a CommonJS module directory', async () => {
  const dir = await makeTempDir('comgu-cli-esm-');
  try {
    // Match the CLI build target, then run the emitted code outside Vitest's
    // module wrapper: that wrapper can hide unbound CommonJS globals.
    await build({
      configFile: false, logLevel: 'error',
      build: {
        ssr: true, target: 'node22', outDir: dir, emptyOutDir: false,
        rollupOptions: {
          input: { rg: 'src/main/ripgrep.ts', tunnel: 'src/main/tunnel/locate.ts' },
          output: { format: 'es', entryFileNames: '[name].mjs' }
        }
      }
    });
    const tools = path.join(dir, 'test tools');
    await mkdir(tools);
    const suffix = process.platform === 'win32' ? '.exe' : '';
    for (const name of ['rg', 'tunnel-client']) {
      await writeFile(path.join(tools, name + suffix), 'fixture only; never launched', { mode: 0o700 });
    }
    const stdout = execFileSync(process.execPath, ['--input-type=module', '-e', `
      import { locateRipgrep, locateBundledRipgrep } from './rg.mjs';
      import { locateBinary, bundledVersion } from './tunnel.mjs';
      const probe = fn => { try { return fn(); } catch (error) { return error.message; } };
      console.log(JSON.stringify([
        probe(locateBundledRipgrep), probe(locateRipgrep), probe(bundledVersion),
        probe(() => locateBinary('tunnel-client'))
      ]));
    `], { cwd: dir, encoding: 'utf8', env: { PATH: tools, SystemRoot: process.env.SystemRoot } });
    expect(JSON.parse(stdout)).toEqual([null, path.join(tools, 'rg' + suffix), null, path.join(tools, 'tunnel-client' + suffix)]);
  } finally {
    await removeTempDir(dir);
  }
});
