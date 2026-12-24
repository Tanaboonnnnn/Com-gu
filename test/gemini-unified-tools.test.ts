import {mkdtemp,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {setTimeout as wait} from 'node:timers/promises';
import {expect,test,vi} from 'vitest';
import {createGeminiUnifiedTools} from '../src/main/gemini-unified-tools.js';
import type {DesktopDriver} from '../src/main/desktop/driver.js';

async function fixture(confirm:Parameters<typeof createGeminiUnifiedTools>[0]['confirm'] = vi.fn(async()=>true)){
  const dir=await mkdtemp(join(tmpdir(),'comgu-gemini-unified-'));
  let pinned=true;
  let actor='pair-one';
  const caps={job:true,observe:true,computer:true};
  let readOnly=false;
  const auth=(principal=actor)=>({principal,stillAuthorized:async()=>principal===actor});
  const runner=vi.fn(async()=>({exitCode:0}));
  const driver=vi.fn(()=>({
    observe:async()=>({window:{id:17,state:'foreground',title:'Test fixture',process:'TestFixture',identity:'fixture-window-instance'}})
  } as unknown as DesktopDriver));
  const api=createGeminiUnifiedTools({
    driver,confirm,runner,workspaceNames:['repo','another'],workspaceKey:'pinned-scope',
    journal:join(dir,'job.sqlite'),writable:()=>!readOnly,capability:name=>caps[name],
    workspace:async name=>{if(!pinned)throw new Error('no grant');return {name:name!,path:join(dir,name!)};},
    principalCurrent:value=>value===actor
  });
  const value=(x:Awaited<ReturnType<typeof api.callTool>>)=>JSON.parse((x.content[0] as {text:string}).text);
  const start={workspace:'repo',task:'test',request_id:'stable-tests-01'};
  const cleanup=async()=>{await api.close();await rm(dir,{recursive:true,force:true});};
  return {api,confirm,runner,driver,auth,value,start,cleanup,caps,setReadOnly:()=>{readOnly=true;},change:()=>{actor='pair-two';},unpin:()=>{pinned=false;}};
}

test('advertises both desktop capabilities and scoped jobs without invoking or approving anything',async()=>{
  const f=await fixture();
  try{
    expect((await f.api.listTools()).map(x=>x.name)).toEqual(['observe','computer','run_project_task','job_status','job_logs','cancel_job']);
    expect(f.confirm).not.toHaveBeenCalled();
    expect(f.driver).not.toHaveBeenCalled();
    expect((await f.api.callTool('computer',{frameId:'bad',actions:[]},f.auth())).isError).toBe(true);
    expect(f.confirm).not.toHaveBeenCalled();
    expect((await f.api.callTool('run_project_task',{...f.start,command:'not an allowed field'},f.auth())).isError).toBe(true);
    expect((await f.api.callTool('run_project_task',{...f.start,workspace:'not-approved'},f.auth())).isError).toBe(true);
    f.caps.job=false;
    f.caps.observe=false;
    expect((await f.api.callTool('run_project_task',f.start,f.auth())).isError).toBe(true);
    expect((await f.api.callTool('observe',{},f.auth())).isError).toBe(true);
    expect(f.runner).not.toHaveBeenCalled();
    expect(f.confirm).not.toHaveBeenCalled();
  }finally{await f.cleanup();}
});

test('same-workspace replay keeps one receipt across calls and other OAuth pair cannot read it',async()=>{
  const f=await fixture();
  try{
    const j=f.value(await f.api.callTool('run_project_task',f.start,f.auth()));
    const again=f.value(await f.api.callTool('run_project_task',f.start,f.auth()));
    expect(again.job_id).toBe(j.job_id);
    await vi.waitFor(()=>expect(f.runner).toHaveBeenCalledTimes(1),{timeout:1500});
    await wait(10);
    const p={workspace:'repo',job_id:j.job_id};
    expect(f.value(await f.api.callTool('job_status',p,f.auth()))).toMatchObject({state:'succeeded',exit_code:0});
    await expect(f.api.callTool('job_status',{...p,workspace:'another'},f.auth())).rejects.toThrow('JOB_NOT_FOUND');
    f.change();
    await expect(f.api.callTool('job_status',p,f.auth())).rejects.toThrow('JOB_NOT_FOUND');
    expect(f.confirm).toHaveBeenCalledTimes(1);
    expect(f.runner).toHaveBeenCalledWith(expect.objectContaining({root:expect.stringMatching(/[/\\]repo$/),task:'test'}));
  }finally{await f.cleanup();}
});

test('locally denied task stays blocked; retry returns its receipt without re-prompting',async()=>{
  const f=await fixture(vi.fn(async()=>false));
  try {
    const j=f.value(await f.api.callTool('run_project_task',f.start,f.auth()));
    const params={workspace:'repo',job_id:j.job_id};
    await vi.waitFor(async()=>expect(f.value(await f.api.callTool('job_status',params,f.auth())).state).toBe('blocked'));
    expect(f.value(await f.api.callTool('run_project_task',f.start,f.auth())).job_id).toBe(j.job_id);
    expect(f.confirm).toHaveBeenCalledTimes(1);
    expect(f.runner).not.toHaveBeenCalled();
  }finally{await f.cleanup();}
});

test('disconnect aborts an open native desktop approval without granting control',async()=>{
  let show!:()=>void; const shown=new Promise<void>(resolve=>{show=resolve;});
  const confirm=vi.fn(async(_req:unknown,signal?:AbortSignal)=>new Promise<boolean>(resolve=>{
    signal!.addEventListener('abort',()=>resolve(true),{once:true});
    show();
  }));
  const f=await fixture(confirm);
  try {
    const observed=f.api.callTool('observe',{},f.auth());
    await shown;
    f.api.revoke();
    expect((await observed).isError).toBe(true);
    expect((await f.api.callTool('computer',{frameId:'guess',actions:[]},f.auth())).isError).toBe(true);
  }finally{await f.cleanup();}
});

test('read-only connections expose no enhanced tools and cannot prompt, even with default host capabilities',async()=>{
  const f=await fixture();
  try{
    f.setReadOnly();
    expect(await f.api.listTools()).toEqual([]);
    expect((await f.api.callTool('observe',{},f.auth())).isError).toBe(true);
    expect((await f.api.callTool('run_project_task',f.start,f.auth())).isError).toBe(true);
    expect(f.confirm).not.toHaveBeenCalled();
    expect(f.runner).not.toHaveBeenCalled();
  }finally{await f.cleanup();}
});

test('desktop discovery follows separate host capabilities; no project tools on read-only roots',async()=>{
  const f=await fixture();
  try{
    f.unpin();
    f.caps.computer=false;
    expect((await f.api.listTools()).map(x=>x.name)).toEqual(['observe']);
  }finally{await f.cleanup();}
});
