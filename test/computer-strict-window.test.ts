import { afterAll, describe, expect, it, vi } from 'vitest';

const fake = vi.hoisted(() => ({
  requests: [] as Array<Record<string, unknown>>,
  captureMode: 'window',
  activeGate: undefined as Promise<void> | undefined,
  child: undefined as undefined | { exitCode: number | null; emit(event: string): void }
}));

vi.mock('node:child_process', async () => {
  const { EventEmitter } = await import('node:events');
  const { writeFile } = await import('node:fs/promises');
  return {
    spawn() {
      const child = Object.assign(new EventEmitter(), {
        pid: 10480,
        exitCode: null as number | null,
        stdout: new EventEmitter(),
        stderr: new EventEmitter(),
        stdin: {
          write(line: string, _encoding: string, callback: (error?: Error|null) => void) {
            const request = JSON.parse(line) as Record<string, unknown>;
            fake.requests.push(request);
            callback(null);
            void (async () => {
              if (request.op === 'active') {
                await fake.activeGate;
                return {ok:true,window:null,screen:{x:0,y:0,width:60,height:40}};
              }
              if (request.op === 'snapshot') {
                await writeFile(String(request.file), 'mock pixel data');
                return {
                  ok: true, region:{x:10,y:10,width:60,height:40}, image:{width:60,height:40},
                  focused:true, captureMode:fake.captureMode,
                  window: {
                    id: request.id, identity:'12:638090000000000000:34',
                    state:'foreground',title:'App',process:'app',x:10,y:10,width:60,height:40
                  },
                  snapshotId: 4, elements: []
                };
              }
              return { ok:true,routes:['sendinput'],cursor:{x:10,y:10},completed_count:1 };
            })().then(reply=>child.stdout.emit('data',Buffer.from(JSON.stringify(reply)+'\n')));
            return true;
          },
          end() {}
        }
      });
      fake.child=child;
      queueMicrotask(()=>child.emit('spawn'));
      return child;
    }
  };
});
vi.mock('../src/main/env.js',()=>({
  ensureUsablePath:vi.fn(),
  normalizeEnvironment:(env:NodeJS.ProcessEnv)=>({...env}),
  setEnvValue:(env:NodeJS.ProcessEnv,key:string,value:string)=>{env[key]=value;}
}));
vi.mock('../src/main/exec.js',()=>({
  findWindowsPowerShell:()=> 'powershell.exe',
  async terminateProcessTree() {
    if (fake.child) { fake.child.exitCode=0; fake.child.emit('close'); }
  }
}));
vi.mock('../src/main/logger.js',()=>({logInfo:vi.fn(),logWarn:vi.fn()}));

import { createWindowsDesktopDriver } from '../src/main/desktop/windows.js';
const driver = createWindowsDesktopDriver();
const only = { strictWindowId:70, strictWindowIdentity:'12:638090000000000000:34', revalidate:()=>{} };
const click = { type:'click',x:2,y:3 } as const;
async function frame(window:number) {
  const state=await driver.observe({kind:'state',window,includeUi:false,withIdentity:true});
  return state.screenshot!.frameId;
}
afterAll(async()=>driver.dispose());

describe('native strict-window adapter protocol',()=>{
  it('binds the trusted options to the exact capture and sends them to the Windows helper',async()=>{
    const frameId=await frame(70);
    await expect(driver.act({frameId,...only,actions:[click]})).resolves.toMatchObject({completedCount:1});
    expect(fake.requests.at(-1)).toMatchObject({
      op:'act',strictWindowId:only.strictWindowId,strictWindowIdentity:only.strictWindowIdentity,
      frame:{id:frameId,window:70,captureMode:'window',windowIdentity:only.strictWindowIdentity},
      actions:[{type:'click',x:12,y:13}]
    });
    // Callers on the old GPT surface do not use or inherit the Gemini scope.
    await expect(driver.act({frameId,actions:[click]})).resolves.toMatchObject({completedCount:1});
    expect(fake.requests.at(-1)).not.toHaveProperty('strictWindowId');
    expect(fake.requests.at(-1)).not.toHaveProperty('strictWindowIdentity');
    expect(fake.requests.at(-1)).not.toHaveProperty('revalidate');
  });
  it('rejects stale, mismatched, fallback, unscoped capture, and unrelated input before invoking the helper',async()=>{
    const otherFrame=await frame(71);
    const good=await frame(70);
    fake.captureMode='screen_fallback';
    const fallback=await frame(70);
    fake.captureMode='window';
    const tried=fake.requests.length;
    for(const request of [
      {...only,frameId:otherFrame,actions:[click]},
      {...only,frameId:fallback,actions:[click]},
      {...only,frameId:999999,actions:[click]},
      {...only,frameId:good,strictWindowIdentity:'12:10:34',actions:[click]},
      {...only,frameId:good,strictWindowIdentity:undefined,actions:[click]},
      {...only,frameId:good,revalidate:undefined,actions:[click]},
      {...only,frameId:good,capture:{full:true},actions:[click]},
      {...only,frameId:good,actions:[{type:'focus' as const,window:70}]}
    ]) {
      await expect(driver.act(request)).rejects.toThrow(/WINDOW_SCOPE/);
    }
    expect(fake.requests).toHaveLength(tried);
  });
  it('checks a trusted grant after the preceding helper call, before writing the native request',async()=>{
    const frameId=await frame(70);
    let release=()=>{};
    fake.activeGate=new Promise<void>(resolve=>{release=resolve;});
    const preceding=driver.observe({kind:'active'});
    await vi.waitFor(()=>expect(fake.requests.at(-1)?.op).toBe('active'));
    const sent=fake.requests.length;
    let allowed=true;
    const revalidate=vi.fn(()=>{
      if (!allowed) throw new Error('LOCAL_GRANT_REQUIRED: revoked while queued');
    });
    const action=driver.act({...only,frameId,revalidate,actions:[click]});
    const denied=expect(action).rejects.toThrow(/revoked while queued/);
    await Promise.resolve();
    expect(revalidate).not.toHaveBeenCalled();
    allowed=false;
    fake.activeGate=undefined;
    release();
    await preceding;
    await denied;
    expect(revalidate).toHaveBeenCalledOnce();
    expect(fake.requests).toHaveLength(sent);
    // The cancellation did not write to the pipe or poison a later authorized request.
    await expect(driver.act({...only,frameId,actions:[click]})).resolves.toMatchObject({completedCount:1});
  });
});
