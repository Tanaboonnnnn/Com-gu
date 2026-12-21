import { EventEmitter } from 'node:events';
import { promises as fs } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFile, type ChildProcess } from 'node:child_process';
import { promisify } from 'node:util';
import { pathToFileURL } from 'node:url';
import { PassThrough } from 'node:stream';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const native = vi.hoisted(()=>({spawn: vi.fn(), stop: vi.fn(), preflight: vi.fn()}));
vi.mock('../src/main/run/command-sandbox.js',()=>({spawnSandboxedCommand:native.spawn,requireCommandSandbox:native.preflight}));
vi.mock('../src/main/exec.js',()=>({terminateProcessTree:native.stop}));
import { runGeminiProjectTask } from '../src/main/gemini-project-runner.js';

function child() {
  return Object.assign(new EventEmitter(), {pid:4781, exitCode:null, signalCode:null, stdout:new PassThrough(),stderr:new PassThrough(),stdin:Object.assign(new EventEmitter(),{end:vi.fn()})}) as unknown as ChildProcess;
}
let root:string;
beforeEach(async()=>{
  vi.resetAllMocks();native.stop.mockResolvedValue(undefined);
  vi.stubEnv('SystemRoot','C:\\Windows'); vi.stubEnv('ProgramFiles','C:\\Program Files');
  vi.stubEnv('HTTP_PROXY','private-proxy-credential');
  root=await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(),'comgu-project-run-')));
  await fs.writeFile(path.join(root,'package.json'),'{"scripts":{"build":"local fixture"}}');
});
afterEach(async()=>{ vi.unstubAllEnvs();await fs.rm(root,{recursive:true,force:true}); });
function input() {return {root,scope:{principal:'pair-a',grantId:'permission-1'}, task:'build' as const,signal:new AbortController().signal,authorize:vi.fn(async()=>true),onOutput:vi.fn()};}
function deferred<T>() { let resolve!:(v:T)=>void; const promise=new Promise<T>(r=>{resolve=r;}); return {resolve,promise}; }

describe('Gemini authorized workspace project runner',()=>{
  it('uses only the bounded MXC backend with one canonical root, fixed task and no inherited secrets',async()=>{
    const i=input(), p=child();native.spawn.mockResolvedValue({kind:'child',process:p});
    const done=runGeminiProjectTask(i);
    await vi.waitFor(()=>expect(p.listenerCount('exit')).toBe(1));
    const req=native.spawn.mock.calls[0]![0];
    expect(req).toMatchObject({roots:[root],cwd:root,tty:false});expect(req.command.join(' ')).not.toContain(root);
    expect(req.env.HTTP_PROXY).toBeUndefined();expect(req.nodeRuntimeDirectory).toBe('C:\\Program Files\\nodejs');
    expect(req.command.join(' ')).toContain('build');
    p.stdout!.emit('data',Buffer.from('private-project-secret'));
    p.emit('exit',17,null);
    expect(await done).toEqual({exitCode:17});expect(JSON.stringify(i.onOutput.mock.calls)).not.toContain('private-project-secret');
  });
  it('rejects unsupported names, missing/live-denied permission and symlinked project before spawn',async()=>{
    await expect(runGeminiProjectTask({...input(),task:'custom task' as 'build'})).rejects.toThrow();
    await expect(runGeminiProjectTask({...input(),authorize:async()=>false})).rejects.toThrow();
    await fs.unlink(path.join(root,'package.json'));
    const other=path.join(root,'elsewhere');await fs.mkdir(other);
    await fs.symlink(other,path.join(root,'package.json'),process.platform==='win32'?'junction':'dir');
    await expect(runGeminiProjectTask(input())).rejects.toThrow();expect(native.spawn).not.toHaveBeenCalled();
  });
  it('does not launch an unrestricted fallback after backend unavailability',async()=>{
    native.spawn.mockRejectedValue(new Error('no supported sandbox'));
    await expect(runGeminiProjectTask(input())).rejects.toThrow();expect(native.spawn).toHaveBeenCalledTimes(1);
  });
  it('handles revocation while the original native handle is pending and waits for real exit',async()=>{
    const i=input(),ctrl=new AbortController(),p=child(),opening=deferred<unknown>();
    native.spawn.mockReturnValue(opening.promise); let settled=false;
    const done=runGeminiProjectTask({...i,signal:ctrl.signal}).finally(()=>{settled=true;});
    await vi.waitFor(()=>expect(native.spawn).toHaveBeenCalledTimes(1));ctrl.abort();
    opening.resolve({kind:'child',process:p});
    await vi.waitFor(()=>expect(native.stop).toHaveBeenCalledWith(p.pid,true));
    expect(settled).toBe(false);p.emit('exit',null,'SIGKILL');expect(await done).toEqual({exitCode:null,cancelled:true});
  });
  it('revalidates inside the native launch boundary after async setup; no launch on revoked grant',async()=>{
    const i=input();native.spawn.mockImplementation(async req=>{i.authorize.mockResolvedValue(false);await req.revalidate();throw new Error('unexpected launch');});
    await expect(runGeminiProjectTask(i)).rejects.toThrow('DENIED');expect(native.stop).not.toHaveBeenCalled();
  });
  it('detects a revoked live grant without another client message and withholds output',async()=>{
    const i=input(),p=child();native.spawn.mockResolvedValue({kind:'child',process:p});const done=runGeminiProjectTask(i);
    await vi.waitFor(()=>expect(p.listenerCount('exit')).toBe(1));
    i.authorize.mockResolvedValue(false);await vi.waitFor(()=>expect(native.stop).toHaveBeenCalledWith(p.pid,true),{timeout:2500});
    p.emit('exit',null,'SIGTERM');expect((await done).exitCode).toBeNull();
  });
  it('preserves a numeric nonzero native exit after a stop request without cancellation evidence',async()=>{
    const i=input(),ctrl=new AbortController(),p=child();
    native.spawn.mockResolvedValue({kind:'child',process:p});
    const done=runGeminiProjectTask({...i,signal:ctrl.signal});
    await vi.waitFor(()=>expect(p.listenerCount('exit')).toBe(1));
    ctrl.abort();await vi.waitFor(()=>expect(native.stop).toHaveBeenCalledWith(p.pid,true));
    p.emit('exit',7,null);expect(await done).toEqual({exitCode:7});
  });
  it('does not claim cancelled when a completed native process wins a pending stop',async()=>{
    const i=input(),ctrl=new AbortController(),p=child(),opening=deferred<unknown>();
    native.spawn.mockReturnValue(opening.promise);
    const done=runGeminiProjectTask({...i,signal:ctrl.signal});
    await vi.waitFor(()=>expect(native.spawn).toHaveBeenCalledTimes(1));ctrl.abort();
    Object.defineProperty(p,'exitCode',{value:0});opening.resolve({kind:'child',process:p});
    expect(await done).toEqual({exitCode:0});expect(native.stop).not.toHaveBeenCalled();
  });
  it('cannot infer successful completion or cancellation from an unknown native close',async()=>{
    const i=input(),p=child();native.spawn.mockResolvedValue({kind:'child',process:p});const done=runGeminiProjectTask(i);
    await vi.waitFor(()=>expect(p.listenerCount('close')).toBe(1));
    p.emit('close',null,null);expect(await done).toEqual({exitCode:null});
  });
  it.skipIf(process.platform!=='win32')('runs a fixed Node script in a real prepared Windows MXC container',async ctx=>{
    vi.unstubAllEnvs();
    const backend=await vi.importActual<typeof import('../src/main/run/command-sandbox.js')>('../src/main/run/command-sandbox.js');
    const exec=await vi.importActual<typeof import('../src/main/exec.js')>('../src/main/exec.js');
    const capability=backend.commandSandboxCapability({roots:[root],cwd:root});
    if(!capability.available){ctx.skip();return;}
    native.preflight.mockImplementation(backend.requireCommandSandbox);
    native.spawn.mockImplementation(backend.spawnSandboxedCommand);native.stop.mockImplementation(exec.terminateProcessTree);
    await fs.writeFile(path.join(root,'package.json'),JSON.stringify({name:'local-fixture',version:'1.0.0',scripts:{test:'node fixture.cjs'}}));
    await fs.writeFile(path.join(root,'fixture.cjs'),"require('node:fs').writeFileSync('task-ran.txt','ok')");
    const done=await runGeminiProjectTask({...input(),task:'test',signal:AbortSignal.timeout(40000)});
    expect(done).toEqual({exitCode:0});expect(await fs.readFile(path.join(root,'task-ran.txt'),'utf8')).toBe('ok');
  },60000);
  it.skipIf(process.platform==='win32')('mirrors are pinned to each requested runtime and drive even across simultaneous calls; absent required source has no fallback',async()=>{
    // On POSIX, a Windows drive mirror name is a relative filename in this
    // private temporary cwd. Only inert text fixtures are copied, never executed.
    for (const name of ['alpha','beta']) {
      const dir=path.join(root,name);await fs.mkdir(dir);
      await fs.writeFile(path.join(dir,'node.exe'),name);
    }
    const module=pathToFileURL(path.resolve('src/main/run/command-sandbox.ts')).href;
    const source=`
      import {prepareNodeRuntimeMirror as prepare} from ${JSON.stringify(module)};
      import {readFile} from 'node:fs/promises'; import path from 'node:path';
      const a=path.resolve('alpha'),b=path.resolve('beta');
      const same={Path:a,SystemDrive:'Q:'};
      await prepare(same);
      const [x,y,z]=await Promise.all([prepare(same),prepare(same,b),prepare({...same,SystemDrive:'V:'},b)]);
      const bytes=await Promise.all([x,y,z].map(dir=>readFile(path.join(dir,'node.exe'),'utf8')));
      let denied=false;try{await prepare(same,path.resolve('missing'));}catch{denied=true;}
      console.log(JSON.stringify({unique:new Set([x,y,z]).size,bytes,denied}));
    `;
    const {stdout}=await promisify(execFile)(process.execPath,['--input-type=module','-e',source],{cwd:root});
    expect(JSON.parse(stdout)).toEqual({unique:3,bytes:['alpha','beta','beta'],denied:true});
  });

});
