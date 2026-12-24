import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createPackageWithOptions } from '@electron/asar';
import { expect, it, type TestContext } from 'vitest';
// @ts-expect-error Build-only JavaScript module has no declarations.
import { LOCALAPI_ASAR_PIN, LOCALAPI_EXE, LOCALAPI_GO, LOCALAPI_INVOKER_MANIFEST, LOCALAPI_MANIFEST, LOCALAPI_NOTICES, LOCALAPI_TAILSCALE, fileHash, readPackagedLocalAPIPin, verifyLocalAPIResources } from '../scripts/tailscale-localapi-resource.mjs';

function fixture(t: TestContext, arch: 'x64'|'arm64') {
  const dir = mkdtempSync(path.join(tmpdir(),'comgu-localapi-resource-'));
  t.onTestFinished(() => rmSync(dir,{recursive:true,force:true}));
  const binary=Buffer.alloc(256);
  binary.writeUInt16LE(0x5a4d,0);
  binary.writeUInt32LE(128,0x3c);
  binary.writeUInt32LE(0x00004550,128);
  binary.writeUInt16LE(arch==='x64'?0x8664:0xaa64,132);
  const notices=Buffer.from('synthetic fixture notice');
  const executable=path.join(dir,LOCALAPI_EXE);
  const metadata={
    protocol:1,platform:'win32',arch,go:LOCALAPI_GO,tailscale:LOCALAPI_TAILSCALE,
    size:binary.length,sha256:fileHash(binary),
    manifest_sha256:LOCALAPI_INVOKER_MANIFEST,notices_sha256:fileHash(notices)
  };
  writeFileSync(executable,binary);
  writeFileSync(path.join(dir,LOCALAPI_NOTICES),notices);
  const format=(meta:object)=>Buffer.from(JSON.stringify(meta));
  return { dir,binary,executable,metadata,format,pin:format(metadata) };
}

for(const arch of ['x64','arm64'] as const) it(`checks the ${arch} executable only against application-archive metadata`,t=>{
  const f=fixture(t,arch);
  expect(verifyLocalAPIResources(f.dir,arch,f.pin)).toBe(f.executable);
  f.binary.writeUInt8(42,200);
  writeFileSync(f.executable,f.binary);
  writeFileSync(path.join(f.dir,LOCALAPI_MANIFEST),
    f.format({...f.metadata,sha256:fileHash(f.binary)}));
  expect(()=>verifyLocalAPIResources(f.dir,arch,f.pin)).toThrow('provenance mismatch');
});

it('rejects a missing archive pin, another PE machine, or changed execution-manifest assertion',t=>{
  const f=fixture(t,'x64');
  expect(()=>verifyLocalAPIResources(f.dir,'x64')).toThrow('Invalid packaged LocalAPI pin');
  expect(()=>verifyLocalAPIResources(f.dir,'arm64',f.pin)).toThrow('executable target');
  expect(()=>verifyLocalAPIResources(f.dir,'x64',f.format({
    ...f.metadata,manifest_sha256:'0'.repeat(64)
  }))).toThrow('provenance mismatch');
});

it('extracts the exact pin from real ASAR bytes, rejecting an unpacked pin',async t=>{
  const f=fixture(t,'arm64');
  const app=path.join(f.dir,'fixture-app');
  const pinPath=path.join(app,LOCALAPI_ASAR_PIN);
  mkdirSync(path.dirname(pinPath),{recursive:true});
  writeFileSync(pinPath,f.pin);
  const packed=path.join(f.dir,'packed.asar');
  await createPackageWithOptions(app,packed,{});
  expect(readPackagedLocalAPIPin(packed)).toEqual(f.pin);
  expect(verifyLocalAPIResources(f.dir,'arm64',readPackagedLocalAPIPin(packed))).toBe(f.executable);
  const unpacked=path.join(f.dir,'unpacked.asar');
  await createPackageWithOptions(app,unpacked,{unpack:'**/build.json'});
  expect(existsSync(path.join(unpacked+'.unpacked',LOCALAPI_ASAR_PIN))).toBe(true);
  expect(()=>readPackagedLocalAPIPin(unpacked)).toThrow('Invalid packaged LocalAPI pin');
});

it('ships only the executable and notices loose, and puts the Windows pin into the app archive',()=>{
  const pkg='resources/packaging/tailscale-localapi/win32/${arch}';
  expect(existsSync('scripts/build-tailscale-localapi.mjs')).toBe(true);
  const yml=readFileSync('electron-builder.yml','utf8');
  const files=yml.slice(yml.indexOf('win:'),yml.indexOf('nsis:'));
  expect(files).toContain(`- from: ${pkg}
      to: out/main/tailscale-localapi
      filter: ['build.json']`);
  expect(files).toContain(`- from: ${pkg}
      to: tailscale-localapi
      filter: ['comgu-tailscale-localapi.exe', 'THIRD-PARTY-NOTICES.txt']`);
  expect(readFileSync('scripts/package.mjs','utf8')).toContain("if (platform === 'win32') run(node, ['scripts/build-tailscale-localapi.mjs', '--arch', arch]);");
  expect(readFileSync('scripts/smoke-packaged-runtime.mjs','utf8')).toContain('verifyLocalAPIResources(localAPIDirectory, targetArch, readPackagedLocalAPIPin(appAsar))');
});
