import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

const root = process.cwd();
const text = (file: string) => readFile(path.join(root, file), 'utf8');

describe('ComGu branding', () => {
  it('uses ComGu on the desktop and connector surfaces', async () => {
    const [builder, renderer, surfaces, main] = await Promise.all([
      text('electron-builder.yml'),
      text('src/renderer/index.html'),
      text('src/main/mcp/surfaces.ts'),
      text('src/main/index.ts')
    ]);

    expect(builder).toContain('productName: ComGu');
    expect(renderer).toContain('<title>ComGu</title>');
    expect(renderer).toMatch(/<span class="title">\r?\n\s+ComGu\r?\n/);
    expect(surfaces).toContain("export const CONNECTOR_BRAND = 'ComGu'");
    expect(main).toContain("title: 'ComGu'");
    expect(main).toContain('tray.setToolTip(`ComGu');
  });

  it('uses the ComGu application identity while preserving protocol compatibility identifiers', async () => {
    const [builder, surfaces] = await Promise.all([
      text('electron-builder.yml'),
      text('src/main/mcp/surfaces.ts'),
    ]);

    expect(builder).toContain('appId: com.comgu.app');
    expect(surfaces).toContain("serverName: 'chat-on-steroids-core'");
    expect(surfaces).toContain("serverName: 'chat-on-steroids-desktop'");
  });

  it('packages with the ComGu npm and desktop identity', async () => {
    const [pkgText, builder] = await Promise.all([text('package.json'), text('electron-builder.yml')]);
    const pkg = JSON.parse(pkgText) as { name: string; author: string; desktopName: string };
    expect(pkg.name).toBe('comgu');
    expect(pkg.author).toBe('ComGu');
    expect(pkg.desktopName).toBe('com.comgu.app.desktop');
    expect(builder).toContain('shortcutName: ComGu');
    expect(builder).toContain('uninstallDisplayName: ComGu');
    expect(builder).toContain('artifactName: ComGu-Setup-${arch}.${ext}');
    expect(builder).toContain('artifactName: ComGu-macOS-${arch}.${ext}');
    expect(builder).toContain('artifactName: ComGu-Linux-${env.COS_PACKAGE_ARCH}.${ext}');
  });

  it('points public project metadata at the ComGu repository', async () => {
    const [pkgText, version, goal] = await Promise.all([
      text('package.json'),
      text('src/main/version.ts'),
      text('src/main/goal.ts')
    ]);
    const pkg = JSON.parse(pkgText) as { homepage: string };
    expect(pkg.homepage).toBe('https://github.com/Tanaboonnnnn/Com-gu');
    expect(version).not.toContain('ComGu-Extension.zip');
    expect(goal).toContain("'HTTP-Referer': 'https://github.com/Tanaboonnnnn/Com-gu'");
  });

  it('routes public security reports to the ComGu repository', async () => {
    const issueConfig = await text('.github/ISSUE_TEMPLATE/config.yml');
    expect(issueConfig).toContain('https://github.com/Tanaboonnnnn/Com-gu/security/advisories/new');
    expect(issueConfig).not.toContain('totec448-spec/chat-on-steroids');
  });

  it('keeps runtime and release metadata free of the previous upstream owner identity', async () => {
    const files = [
      'electron-builder.yml',
      'package.json',
      'src/main/version.ts',
      'src/main/goal.ts',
      '.github/workflows/ci.yml',
      '.github/workflows/publish.yml'
    ];
    for (const file of files) {
      const source = await text(file);
      expect(source, file).not.toContain('totec448-spec');
      expect(source, file).not.toContain('227782719+totec448-spec@users.noreply.github.com');
    }
  });

  it('generates shipped icons from the full-colour ComGu logo source', async () => {
    const iconScript = await text('scripts/make-icon.mjs');
    expect(iconScript).toContain("import sharp from 'sharp'");
    expect(iconScript).toContain("artwork', 'comgu-logo.jpg'");
    expect(iconScript).not.toContain('const INK =');
    expect(iconScript).not.toContain('const PAPER =');
  });
});
