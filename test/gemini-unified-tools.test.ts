import {mkdtemp,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {setTimeout as wait} from 'node:timers/promises';
import {expect,test,vi} from 'vitest';
import {createGeminiUnifiedTools} from '../src/main/gemini-unified-tools.js';
import type {DesktopDriver} from '../src/main/desktop/driver.js';
import type {Capabilities} from '../src/shared/types.js';

const baseCaps:Capabilities={browse:false,search:false,read:false,metadata:false,create:false,edit:false,move:false,
  deleteFile:false,command:true,screen:true,control:true,clipboardRead:true,clipboardWrite:true};

async function fixture(confirm:Parameters<typeof createGeminiUnifiedTools>[0]['confirm'] = vi.fn(async()=>true),principals?:string[]){
  const dir=await mkdtemp(join(tmpdir(),'comgu-gemini-unified-'));
  let pinned=true;
  let actor='pair-one';
  const caps={...baseCaps};
  let readOnly=false;
  const auth=(principal=actor)=>({principal,stillAuthorized:async()=>principal===actor||!!principals?.includes(principal)});
  const runner=vi.fn(async()=>({exitCode:0}));
  const window={id:17,state:'foreground',title:'Test fixture',process:'TestFixture',identity:'fixture-window-instance',x:0,y:0,width:100,height:100};
  const screen={x:0,y:0,width:100,height:100};
  const driver=vi.fn(()=>({
    capabilities:async()=>({available:true,capture:true,pointer:true,keyboard:true,clipboardRead:true,clipboardWrite:true,windows:true,uiElements:true,focus:true}),
    observe:async(req:{kind:string})=>req.kind==='active'?{kind:'active',window,screen}:req.kind==='windows'?{kind:'windows',windows:[window],screen}:
      {kind:'state',window,snapshotId:1,elements:[],screenshot:null},
    act:async(req:{actions:unknown[]})=>({completedCount:req.actions.length,cursor:null,clipboard:[],routes:['local'],verification:null,screenshot:null}),
    dispose:async()=>{}
  } as unknown as DesktopDriver));
  const api=createGeminiUnifiedTools({
    driver,confirm,runner,workspaceNames:()=>['repo','another'],workspaceKey:'pinned-scope',
    journal:join(dir,'job.sqlite'),writable:()=>!readOnly,caps:()=>({...caps}),privacyScreenshots:()=>false,
    workspace:async name=>{if(!pinned)throw new Error('no grant');return {name:name!,path:join(dir,name!)};},
    principalCurrent:value=>value===actor||!!principals?.includes(value)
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
    expect((await f.api.callTool('computer',{frameId:'bad',actions:[]},f.auth())).isError).toBe(true);
    expect(f.confirm).not.toHaveBeenCalled();
    expect((await f.api.callTool('run_project_task',{...f.start,command:'not an allowed field'},f.auth())).isError).toBe(true);
    expect((await f.api.callTool('run_project_task',{...f.start,workspace:'not-approved'},f.auth())).isError).toBe(true);
    f.caps.command=false;
    f.caps.screen=false;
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

test('observe and computer need no local consent dialog and follow the host permissions',async()=>{
  const f=await fixture();
  try {
    const observed=await f.api.callTool('observe',{what:'windows'},f.auth());
    expect(observed.isError??false).toBe(false);
    expect(JSON.stringify(observed)).toContain('Test fixture');
    expect(f.confirm).not.toHaveBeenCalled();
    const acted=await f.api.callTool('computer',{actions:[{type:'keypress',keys:['ctrl','s']}]},f.auth());
    expect(acted.isError??false).toBe(false);
    f.caps.screen=false;
    expect((await f.api.callTool('observe',{},f.auth())).isError).toBe(true);
    f.caps.screen=true;
    f.change();
    expect((await f.api.callTool('observe',{},f.auth())).isError ?? false).toBe(false);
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
    f.caps.control=false;f.caps.clipboardRead=false;f.caps.clipboardWrite=false;
    expect((await f.api.listTools()).map(x=>x.name)).toEqual(['observe']);
  }finally{await f.cleanup();}
});

test('two paired Gemini accounts use desktop and job tools side by side without revoking each other',async()=>{
  const f=await fixture(vi.fn(async()=>true),['pair-one','pair-two']);
  try{
    const one=f.auth('pair-one'),two=f.auth('pair-two');
    expect((await f.api.callTool('observe',{what:'windows'},one)).isError??false).toBe(false);
    expect((await f.api.callTool('observe',{what:'windows'},two)).isError??false).toBe(false);
    expect((await f.api.callTool('computer',{actions:[{type:'keypress',keys:['ctrl','s']}]},two)).isError??false).toBe(false);
    const job=f.value(await f.api.callTool('run_project_task',f.start,one));
    await vi.waitFor(()=>expect(f.runner).toHaveBeenCalledTimes(1),{timeout:1500});
    await wait(10);
    expect(f.value(await f.api.callTool('job_status',{workspace:'repo',job_id:job.job_id},one))).toMatchObject({state:'succeeded'});
    await expect(f.api.callTool('job_status',{workspace:'repo',job_id:job.job_id},two)).rejects.toThrow('JOB_NOT_FOUND');
    expect(f.confirm).toHaveBeenCalledTimes(1);
  }finally{await f.cleanup();}
});
