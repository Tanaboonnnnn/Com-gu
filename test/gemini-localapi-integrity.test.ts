import { createHash } from 'node:crypto';
import { EventEmitter } from 'node:events';
import { mkdtempSync, mkdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, expect, it, type TestContext, vi } from 'vitest';
import { serveConfig } from '../src/main/gemini-serve-client.js';

const fixture = vi.hoisted(() => ({
  archive: '',
  pin: Buffer.alloc(0),
  enabled: true,
  arch: 'x64',
  launcher: vi.fn()
}));
vi.mock('electron', () => ({ app: { get isPackaged() { return fixture.enabled; }, getAppPath: () => fixture.archive } }));
vi.mock('node:original-fs', async () => {
  const real = await vi.importActual<typeof import('node:fs')>('node:fs');
  return { promises: real.promises };
});
vi.mock('node:os', async original => ({
  ...await original<typeof import('node:os')>(), platform: ()=>'win32', arch: () => fixture.arch
}));
vi.mock('node:child_process', async original => ({
  ...await original<typeof import('node:child_process')>(), spawn: fixture.launcher
}));
vi.mock('node:fs', async original => {
  const fs = await original<typeof import('node:fs')>();
  const isPin = (file: unknown) => typeof file === 'string' &&
    file.replaceAll('\\','/') === fixture.archive.replaceAll('\\','/') + '/out/main/tailscale-localapi/build.json';
  // Stub only Electron's virtual archive entry. Physical archive/resource
  // lstat, realpath, open, read, and stat use the actual fixture filesystem.
  return { ...fs, promises: { ...fs.promises,
    lstat: (file: string) => isPin(file)
      ? Promise.resolve({ isFile: ()=>true, isSymbolicLink: ()=>false, size:fixture.pin.length }) : fs.promises.lstat(file),
    readFile: (file: string) => isPin(file) ? Promise.resolve(fixture.pin) : fs.promises.readFile(file)
  }};
});

const digest=(b: Buffer|string)=>createHash('sha256').update(b).digest('hex');
const manifest='34cc988093cb6f50b6b92470955e8231aa1cc5acdc746a88fe80a270cb6d5ca7';
const originalResources=Object.getOwnPropertyDescriptor(process,'resourcesPath');

function candidateFile(machine=0x8664) {
  const body=Buffer.alloc(256);
  body.writeUInt16LE(0x5a4d,0);
  body.writeUInt32LE(128,0x3c);
  body.writeUInt32LE(0x00004550,128);
  body.writeUInt16LE(machine,132);
  return body;
}

function setup(t:TestContext, options: {
  payload?:Buffer; expected?:Buffer; arch?:'x64'|'arm64'; junction?:boolean; pin?:Record<string,unknown>;
}={}) {
  const created=mkdtempSync(path.join(tmpdir(),'comgu-localapi-trust-'));
  t.onTestFinished(()=>rmSync(created,{recursive:true,force:true}));
  // Match the native resolver behind original-fs.promises.realpath. In
  // particular, Windows' temporary directory can start at a path alias.
  const tmp=realpathSync.native(created);
  const resources=path.join(tmp,'resources');
  const archive=path.join(resources,'app.asar');
  mkdirSync(resources);
  writeFileSync(archive,'synthetic physical archive object for the mock Electron archive entry');
  Object.defineProperty(process,'resourcesPath',{configurable:true,value:resources});
  fixture.archive=archive;
  fixture.arch=options.arch??'x64';
  fixture.enabled=true;

  const directory=path.join(resources,'tailscale-localapi');
  if(options.junction) {
    const target=path.join(tmp,'elsewhere');
    mkdirSync(target);
    symlinkSync(target,directory,'junction');
  } else mkdirSync(directory);
  const executable=path.join(directory,'comgu-tailscale-localapi.exe');
  if(options.payload) writeFileSync(executable,options.payload);
  const expected=options.expected??options.payload??candidateFile();
  const expectedPin={
    protocol:1, platform:'win32', arch:fixture.arch, go:'go1.27.5', tailscale:'v1.106.6',
    size:expected.length,sha256:digest(expected),manifest_sha256:manifest,notices_sha256:'a'.repeat(64),
    ...options.pin
  };
  fixture.pin=Buffer.from(JSON.stringify(expectedPin));
  // The loose sibling is untrusted, even if it consistently describes a replacement.
  writeFileSync(path.join(directory,'build.json'),JSON.stringify({...expectedPin,
    sha256:digest(options.payload??expected),manifest_sha256:manifest}));
  return { executable };
}

function mockSuccess(write=false) {
  fixture.launcher.mockImplementationOnce(()=>{
    const stdout=new EventEmitter();
    const child=Object.assign(new EventEmitter(),{stdout,kill:vi.fn()});
    const stdin=Object.assign(new EventEmitter(),{end:()=>{
      if(!write) stdout.emit('data',Buffer.from(digest('null')+'\nnull'));
      child.emit('close',0,null);
    }});
    return Object.assign(child,{stdin});
  });
}

afterEach(()=>{
  fixture.launcher.mockReset();
  fixture.pin=Buffer.alloc(0);
  if(originalResources) Object.defineProperty(process,'resourcesPath',originalResources);
  else Reflect.deleteProperty(process,'resourcesPath');
});

async function rejectBeforeSpawn() {
  mockSuccess();
  await expect(serveConfig.read()).rejects.toThrow(/^GEMINI_ROUTE_NOT_READY$/);
  expect(fixture.launcher).not.toHaveBeenCalled();
}

it('does not spawn when the exact packaged helper is absent',async t=>{
  setup(t);
  await rejectBeforeSpawn();
});

it('does not spawn an altered same-architecture helper even when loose build.json matches it',async t=>{
  const expected=candidateFile();
  const changed=Buffer.from(expected);
  changed.writeUInt8(99,200);
  setup(t,{payload:changed,expected});
  await rejectBeforeSpawn();
});

it('does not spawn an x64 PE on ARM64 even when bytes match a supplied ARM64-labeled pin',async t=>{
  setup(t,{payload:candidateFile(0x8664),arch:'arm64'});
  await rejectBeforeSpawn();
});

it('does not spawn through a junction to matching helper bytes',async t=>{
  setup(t,{payload:candidateFile(),junction:true});
  await rejectBeforeSpawn();
});

it('does not spawn if the trusted archive pin is malformed despite a valid loose sidecar',async t=>{
  setup(t,{payload:candidateFile(),pin:{sha256:'malformed'}});
  await rejectBeforeSpawn();
});

it('verifies every operation rather than caching the helper across a replacement',async t=>{
  const payload=candidateFile();
  const {executable}=setup(t,{payload});
  mockSuccess();
  const {etag}=await serveConfig.read();
  expect(fixture.launcher).toHaveBeenCalledOnce();
  const stale=Buffer.from(payload);
  stale.writeUInt8(1,220);
  writeFileSync(executable,stale);
  mockSuccess(true);
  await expect(serveConfig.write({},etag)).rejects.toThrow(/^GEMINI_ROUTE_NOT_READY$/);
  expect(fixture.launcher).toHaveBeenCalledOnce();
});

it('starts only after both actual ARM64 PE and its packaged pin match',async t=>{
  const state=setup(t,{payload:candidateFile(0xaa64),arch:'arm64'});
  mockSuccess();
  await expect(serveConfig.read()).resolves.toMatchObject({config:null});
  expect(fixture.launcher).toHaveBeenCalledExactlyOnceWith(state.executable,['read'],
    expect.objectContaining({shell:false,windowsHide:true,cwd:path.dirname(state.executable)}));
});

it('does not trust staged or loose resources as an unpackaged dev fallback',async t=>{
  setup(t,{payload:candidateFile()});
  fixture.enabled=false;
  await rejectBeforeSpawn();
});

it('does not accept a physical directory masquerading as the application archive',async t=>{
  setup(t,{payload:candidateFile()});
  rmSync(fixture.archive);
  mkdirSync(fixture.archive);
  await rejectBeforeSpawn();
});


it('does not spawn if a physically unpacked metadata copy is present',async t=>{
  setup(t,{payload:candidateFile()});
  const bogus=path.join(fixture.archive+'.unpacked','out','main','tailscale-localapi','build.json');
  mkdirSync(path.dirname(bogus),{recursive:true});
  writeFileSync(bogus,fixture.pin);
  await rejectBeforeSpawn();
});
