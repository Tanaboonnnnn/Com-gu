import { spawnSync } from 'node:child_process';
import { makeTempDir, removeTempDir, writeTree } from './helpers.js';
import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { CLI_FORBIDDEN_SOURCE_FRAGMENTS, CLI_TARGETS, cliArtifactName } from '../scripts/cli-package.mjs';
import rootPackage from '../package.json';
import bootstrapPackage from '../packages/comgu-cli/package.json';

describe('CLI packaging contract', () => {
  it('publishes exactly the four V1 artifact names', () => {
    expect(CLI_TARGETS).toEqual({
      'win32-x64': 'ComGu-CLI-windows-x64.zip',
      'win32-arm64': 'ComGu-CLI-windows-arm64.zip',
      'linux-x64': 'ComGu-CLI-linux-x64.tar.gz',
      'linux-arm64': 'ComGu-CLI-linux-arm64.tar.gz'
    });
    expect(() => cliArtifactName('darwin', 'arm64')).toThrow(/unsupported/i);
  });

  it('defines a packaging boundary that excludes Electron frontend/browser/session implementations', () => {
    expect(CLI_FORBIDDEN_SOURCE_FRAGMENTS).toEqual(expect.arrayContaining([
      '/src/main/index.ts', '/src/main/bridge.ts', '/src/main/agents.ts',
      '/src/main/session/recorder.ts', '/src/main/session/store.ts', '/src/main/goal.ts',
      '/src/renderer/', '/src/preload/'
    ]));
  });

  it('wires each qualified CLI artifact through candidate packaging and release publishing', () => {
    const release = readFileSync('.github/workflows/release.yml', 'utf8');
    const publish = readFileSync('.github/workflows/publish.yml', 'utf8');
    const previousReleaseOnly = 'ComGu-CLI-windows-arm64.zip';
    expect(Object.values(CLI_TARGETS)).toContain(previousReleaseOnly); // The local build target remains.
    expect(release).not.toContain(previousReleaseOnly);
    expect(publish).not.toContain(previousReleaseOnly);
    for (const artifact of Object.values(CLI_TARGETS).filter(name => name !== previousReleaseOnly)) {
      expect(release).toContain(artifact);
      expect(publish).toContain(artifact);
    }
    expect(release).toContain('needs: [package, cli-package]');
    expect(release).toContain('node scripts/smoke-cli.mjs --dir .cli-build/${{ matrix.platform }}-${{ matrix.arch }}/ComGu-CLI');
    expect(release).toContain('node scripts/smoke-cli-installer-channel.mjs --artifact ${{ matrix.file }}');
  });

  it('keeps the public npm bootstrapper thin and version-aligned', () => {
    expect(bootstrapPackage.name).toBe('comgu-cli');
    expect(bootstrapPackage.version).toBe(rootPackage.version);
    expect(bootstrapPackage.bin).toEqual({ comgu: 'bin/comgu-bootstrap.mjs' });
    expect(bootstrapPackage.engines).toEqual({ node: '>=22' });
    expect(bootstrapPackage).not.toHaveProperty('dependencies');
    expect(bootstrapPackage).not.toHaveProperty('scripts');
    expect(bootstrapPackage.files).toEqual(['bin/', 'lib/', 'README.md']);
  });

  it('locks the staged production tree and checks the bootstrap contract before candidate assembly', () => {
    const build = readFileSync('scripts/build-cli.mjs', 'utf8');
    expect(build).toContain("fs.copyFile(path.join(root, 'package-lock.json'), path.join(stage, 'package-lock.json'))");
    expect(build).toContain("['ci', '--omit=dev'");
    expect(build).not.toContain('--package-lock=false');
    const release = readFileSync('.github/workflows/release.yml', 'utf8');
    const assemble = release.indexOf('  assemble:');
    const verify = release.indexOf('run: node scripts/verify-cli-installers.mjs', assemble);
    const upload = release.indexOf('- name: Upload release candidate', assemble);
    expect(assemble).toBeGreaterThan(-1);
    expect(verify).toBeGreaterThan(assemble);
    expect(upload).toBeGreaterThan(verify);
  });

  it('publishes npm through GitHub OIDC without a long-lived registry token', () => {
    const publish = readFileSync('.github/workflows/publish.yml', 'utf8');
    const npmJobStart = publish.indexOf('  npm-publish:');
    expect(npmJobStart).toBeGreaterThan(-1);
    const npmJob = publish.slice(npmJobStart);
    expect(npmJob).toContain('id-token: write');
    expect(npmJob).toContain('node-version: 24');
    expect(npmJob).toContain('actions/setup-node@249970729cb0ef3589644e2896645e5dc5ba9c38');
    expect(npmJob).toContain('registry-url: https://registry.npmjs.org');
    expect(npmJob).toContain("npm install --global 'npm@^11.15.0'");
    expect(npmJob).toContain('npm publish ./packages/comgu-cli --access public --provenance');
    expect(npmJob).not.toContain('NPM_TOKEN');
    expect(npmJob).not.toContain('NODE_AUTH_TOKEN');
    expect(npmJob).not.toContain('secrets.NPM_TOKEN');
  });

  it('supports an npm-only recovery publish without recreating an existing GitHub Release', () => {
    const publish = readFileSync('.github/workflows/publish.yml', 'utf8');
    expect(publish).toContain('npm_only:');
    expect(publish).toContain('version:');
    expect(publish).toContain("github.event_name == 'workflow_dispatch' && inputs.npm_only");
    expect(publish).toContain('gh release view \"v$VERSION\"');
    expect(publish).toContain('package_version=');
  });
});

const ready = { runtime: 'running', mode: 'cli', machine: { name: 'smoke-machine' } };
const starting = { runtime: 'starting', mode: 'cli', machine: null };

// Exercise the real smoke script with deterministic status replies, never a user's live profile.
async function smokeWith(replies: unknown[], exitCode = 0) {
  const stage = await makeTempDir('comgu-cli-probe-');
  try {
    await writeTree(stage, {
      'package.json': '{}',
      'bin/comgu.mjs': `
        import { existsSync, readFileSync, writeFileSync } from 'node:fs';
        const command = process.argv[2];
        if (command === 'start') {
          const timer = setInterval(() => {
            if (existsSync('stopped')) { clearInterval(timer); process.exitCode = ${exitCode}; }
          }, 20);
          setTimeout(() => process.exit(1), 15000).unref();
        } else if (command === 'status') {
          const replies = JSON.parse(readFileSync('replies.json', 'utf8'));
          console.log(JSON.stringify(replies.shift()));
          writeFileSync('replies.json', JSON.stringify(replies));
        } else if (command === 'stop') {
          if (JSON.parse(readFileSync('replies.json', 'utf8')).length) process.exit(2);
          writeFileSync('stopped', '');
        }
      `,
      'replies.json': JSON.stringify(replies)
    });
    return spawnSync(process.execPath, ['scripts/smoke-cli.mjs', '--dir', stage], { encoding: 'utf8', timeout: 20_000 });
  } finally {
    await removeTempDir(stage);
  }
}

describe('CLI owner smoke readiness', () => {
  it('waits for running through both phases of successful starting status', async () => {
    const probe = await smokeWith([starting, { ...starting, machine: ready.machine }, ready]);
    expect(probe.status, probe.stderr).toBe(0);
    expect(probe.stdout).toContain('comgu-cli-smoke-ok');
  }, 25_000);

  it('rejects a failed owner exit even if the stop request was accepted', async () => {
    const probe = await smokeWith([ready], 2);
    expect(probe.status).toBe(1);
    expect(probe.stderr).toContain('CLI owner did not exit cleanly');
  }, 25_000);

  it.each([
    { ...starting, mode: 'desktop' },
    { ...starting, machine: { name: 'unexpected' } },
    { ...ready, machine: { name: 'unexpected' } },
    { ...ready, machine: null },
    { ...ready, runtime: 'stopping' }
  ])('rejects invalid status immediately: %j', async (invalid) => {
    const probe = await smokeWith([invalid, ready]);
    expect(probe.status).toBe(1);
    expect(probe.stderr).toMatch(/wrong owner identity|unexpected runtime state/);
  }, 25_000);
});
