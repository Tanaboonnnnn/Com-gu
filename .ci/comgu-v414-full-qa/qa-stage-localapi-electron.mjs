// Build only the disposable real Electron ASAR test application. It never ships.
import { cpSync, copyFileSync, lstatSync, mkdirSync, realpathSync, renameSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import { build } from 'esbuild';
import { createPackage } from '@electron/asar';
import {
  archiveRelative, explicitlyExpected, fileDigest, helperExe, helperNotice, metadataName, readExactQAFile,
  stageDirectory, verifyArchived, verifyStage
} from './qa-localapi-binding.mjs';

const fail = () => new Error('Exact disposable native Electron archive staging failed');
const entry = createRequire(import.meta.url);
const [root, arch, other] = process.argv.slice(2);
const tmp = process.env.RUNNER_TEMP ?? '';
if (other || !path.isAbsolute(root ?? '') || !path.isAbsolute(tmp) ||
    path.dirname(root).toLowerCase() !== tmp.toLowerCase() ||
    !/^comgu-native-[a-f0-9]{10}$/.test(path.basename(root)) ||
    !lstatSync(root).isDirectory() || lstatSync(root).isSymbolicLink() ||
    realpathSync(root).toLowerCase() !== root.toLowerCase() ||
    arch !== process.arch || !['x64','arm64'].includes(arch)) throw fail();
const trusted = explicitlyExpected(verifyStage(arch),
  process.env.COMGU_QA_EXPECT_HELPER_SHA256, process.env.COMGU_QA_EXPECT_PIN_SHA256);
const runtime = path.join(root, 'native-electron');
const runtimeSource = path.dirname(entry('electron')); // actual installed target runtime; never PATH
if (path.basename(entry('electron')).toLowerCase() !== 'electron.exe') throw fail();
cpSync(runtimeSource, runtime, {
  recursive: true, errorOnExist: true, force: false, dereference: false,
  filter(file) { return !['default_app.asar', 'app.asar', 'app.asar.unpacked'].includes(path.basename(file)); }
});
renameSync(path.join(runtime, 'electron.exe'), path.join(runtime, 'ComGu-QA-Native.exe'));

const resources = path.join(runtime, 'resources');
const loose = path.join(resources, 'tailscale-localapi');
const content = path.join(root, 'qa-asar-source');
const main = path.join('out', 'main', 'qa-native-launch.cjs');
const bodyMain = path.join('out', 'main', 'qa-native-fixture.cjs');
mkdirSync(path.dirname(path.join(content, main)), { recursive: true });
mkdirSync(path.join(content, ...archiveRelative.slice(0, -1)), { recursive: true });
mkdirSync(loose, { recursive: true });
// Production source modules are actual bundled imports. Electron and its
// original-fs are real runtime-provided APIs, not test replacements.
await build({
  entryPoints: [path.resolve('test', 'gemini-native-localapi-ci.test.ts')],
  bundle: true, platform: 'node', target: 'node22', format: 'cjs', logLevel: 'silent',
  external: ['electron', 'node:original-fs', 'original-fs'], outfile: path.join(content, bodyMain)
});
copyFileSync(path.join(import.meta.dirname, 'qa-native-launch.cjs'), path.join(content, main));
writeFileSync(path.join(content, 'package.json'),
  JSON.stringify({ name: 'comgu-qa-native', version: '0.0.0', main: main.split(path.sep).join('/') }) + '\n');
copyFileSync(path.join(stageDirectory(arch), helperExe), path.join(loose, helperExe));
copyFileSync(path.join(stageDirectory(arch), helperNotice), path.join(loose, helperNotice));
copyFileSync(path.join(stageDirectory(arch), metadataName), path.join(content, ...archiveRelative));
await createPackage(content, path.join(resources, 'app.asar'));
explicitlyExpected(await verifyArchived(resources, arch), trusted.sha256, trusted.manifestSha256);

if (arch === 'arm64') {
  const alt = explicitlyExpected(verifyStage('x64'),
    process.env.COMGU_QA_LOCALAPI_X64_SHA256, process.env.COMGU_QA_LOCALAPI_X64_PIN_SHA256);
  copyFileSync(path.join(stageDirectory('x64'), helperExe), path.join(root, 'negative-reviewed-x64.exe'));
  if (fileDigest(readExactQAFile(path.join(root, 'negative-reviewed-x64.exe'), 32 * 1024 * 1024)) !== alt.sha256)
    throw fail();
}
process.stdout.write('Prepared a physical same-byte Electron QA fixture archive.\n');
