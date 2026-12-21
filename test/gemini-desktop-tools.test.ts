import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import type { DesktopActionRequest, DesktopDriver } from '../src/main/desktop/driver.js';
import type { GeminiDesktopGrant } from '../src/main/gemini-desktop-tools.js';
// This isolated suite can run without native GUI, Vitest, or installed app dependencies.
const test: (title: string, body: () => Promise<void>) => unknown =
  process.env.VITEST ? (await import('vitest')).test : (await import('node:test')).test;
const adapterPath = '../src/main/gemini-desktop-tools.ts';
const { createGeminiDesktopTools } = await import(adapterPath) as typeof import('../src/main/gemini-desktop-tools.js');
const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/aFEAAAAASUVORK5CYII=';
const windowIdentity = '123:638090000000000000:456';
function setup() {
  const env = { time: 1001, grant: { id:'g', principal:'p', issuedAt:1000, expiresAt:61000, control:true, observe:true, windowId:7, windowIdentity } as GeminiDesktopGrant | null, active:7, owner:windowIdentity, mode:'window', beforeCapture:()=>{}, beforeDispatch:async()=>{}, duringAct:()=>{}, capability:true };
  const seen: unknown[] = [], acts: unknown[] = [];
  const window = () => ({ id:env.active,identity:env.owner,state:'foreground',title:'Demo',process:'app',x:0,y:0,width:1,height:1 });
  const driver = {
    capabilities: async () => ({ available:env.capability,windows:true,capture:true,pointer:true,keyboard:true,uiElements:true }),
    observe: async (req: {kind:string}) => {
      seen.push(req);
      if (req.kind === 'active') return {kind:'active',window:window()};
      env.beforeCapture();
      return {kind:'state',window:window(),elements:[{ref:'a',enabled:true,offscreen:false,role:'Edit',name:'name',imageCenter:{x:0,y:0}}], screenshot:{data:png,frameId:99,windowId:env.active,captureMode:env.mode,focused:true,width:1,height:1}};
    },
    act: async ({revalidate,...req}:DesktopActionRequest) => {
      await env.beforeDispatch();
      revalidate?.();
      acts.push(req); env.duringAct(); return {completedCount:1,clipboard:['MUST_NOT_LEAK']};
    },
  } as unknown as DesktopDriver;
  const factory = () => createGeminiDesktopTools({driver:()=>driver,grant:()=>env.grant,now:()=>env.time});
  const adapter = factory();
  const observe = () => adapter.callTool('observe',{});
  async function frame() { const res = await observe(); assert.ok(!res.isError); const block = res.content[0]; assert.ok(block?.type==='text'); return JSON.parse(block.text).frameId; }
  const act = (frameId:unknown, action:unknown={type:'click',x:0,y:0})=>adapter.callTool('computer',{frameId,actions:[action]});
  return {env,seen,acts,adapter,observe,frame,act,factory};
}

test('discovery always lists both tools; null, future, too-long, expired grants never capture', async () => {
  const s=setup(), g=s.env.grant!;
  assert.deepEqual(s.adapter.listTools().map(t=>t.name), ['observe','computer']);
  for(const bad of [null,{...g,issuedAt:1002},{...g,expiresAt:1001},{...g,expiresAt:1000+16*60*1000}]) {
    s.env.grant=bad; assert.ok((await s.observe()).isError);
  }
  assert.deepEqual(s.seen,[]);
});
test('returns native PNG plus an opaque frame; routes a single action to exactly that backend frame', async () => {
  const s=setup(), obs=await s.observe(); assert.ok(!obs.isError);
  assert.deepEqual(obs.content[1],{type:'image',mimeType:'image/png',data:png});
  const block=obs.content[0]; assert.ok(block?.type==='text'); const token=JSON.parse(block.text).frameId;
  assert.equal(typeof token,'string');
  const success=await s.act(token); assert.ok(!success.isError); assert.ok(!JSON.stringify(success).includes('MUST_NOT_LEAK'));
  assert.deepEqual(s.acts,[{frameId:99,strictWindowId:7,strictWindowIdentity:windowIdentity,actions:[{type:'click',x:0,y:0}]}]);
  assert.ok((await s.act(token)).isError); assert.equal(s.acts.length,1);
});
test('read-only, wrong principal, second session, expiry, changed foreground and disconnect cannot reuse a frame',async()=>{
  for(const condition of ['read','principal','pair','expire','focus','invalidate']){
    const s=setup(), token=await s.frame();
    if(condition==='read') s.env.grant!.control=false;
    if(condition==='principal') s.env.grant!.principal='other';
    if(condition==='expire') s.env.time+=30001;
    if(condition==='focus') s.env.active=8;
    if(condition==='invalidate') s.adapter.invalidate();
    const result=condition==='pair' ? await s.factory().callTool('computer',{frameId:token,actions:[{type:'click',x:0,y:0}]}) : await s.act(token);
    assert.ok(result.isError,condition); assert.deepEqual(s.acts,[],condition);
  }
});
test('rejects raw/native op, wrong point, unobserved refs and multi-action requests before any input',async()=>{
  const s=setup();
  for(const action of [{type:'shell',cmd:'whoami'},{type:'click',x:1,y:0},{type:'click_ref',ref:'other'},{type:'click',x:0,y:0,window:99}]){
    assert.ok((await s.act(await s.frame(),action)).isError);
  }
  assert.ok((await s.adapter.callTool('computer',{frameId:await s.frame(),actions:[{type:'click',x:0,y:0},{type:'click',x:0,y:0}]})).isError);
  assert.deepEqual(s.acts,[]);
});
test('scope-constrained visible UI edit and observe reject unauthorized window, fallback pixels and mid-capture revocation',async()=>{
  const s=setup();
  assert.ok(!(await s.act(await s.frame(),{type:'set_value',ref:'a',text:'hello'})).isError);
  s.env.active=8; assert.ok((await s.observe()).isError);
  s.env.active=7; s.env.mode='screen_fallback'; let res=await s.observe(); assert.ok(res.isError); assert.ok(!JSON.stringify(res).includes(png));
  s.env.mode='window'; s.env.beforeCapture=()=>{s.env.grant=null;}; res=await s.observe(); assert.ok(res.isError); assert.ok(!JSON.stringify(res).includes(png));
});
test('unavailable native backend never produces synthetic data',async()=>{
  const s=setup();s.env.capability=false;assert.ok((await s.observe()).isError);assert.deepEqual(s.seen,[]);
});
test('parallel calls do not double dispatch, and revocation after dispatch never encourages a retry',async()=>{
  const s=setup(), token=await s.frame();
  s.env.duringAct=()=>{s.env.grant=null;};
  const [first,second]=await Promise.all([s.act(token),s.act(token)]);
  assert.match(JSON.stringify(first),/ACTION_UNCERTAIN/);
  assert.match(JSON.stringify(second),/DESKTOP_BUSY/);
  assert.ok(!JSON.stringify(first).includes('MUST_NOT_LEAK'));
  assert.equal(s.acts.length,1);
});
test('revocation, disabled control, and old screenshot are checked again after waiting for dispatch',async()=>{
  for(const stop of ['revoke','disable','stale']){
    const s=setup(), token=await s.frame();
    s.env.beforeDispatch=async()=>{
      if(stop==='revoke') s.adapter.invalidate();
      if(stop==='disable') s.env.grant!.control=false;
      if(stop==='stale') s.env.time+=30_001;
    };
    assert.match(JSON.stringify(await s.act(token)),stop==='stale'?/STALE_FRAME/:/LOCAL_GRANT_REQUIRED/);
    assert.equal(s.acts.length,0);
  }
});
test('a grant never follows the same HWND to another process instance, even with the same app name',async()=>{
  const s=setup();
  const old=await s.frame();
  s.env.owner='123:638091000000000000:456'; // PID and HWND reused by a restarted app
  assert.match(JSON.stringify(await s.act(old)),/WINDOW_CHANGED/);
  assert.match(JSON.stringify(await s.observe()),/WINDOW_CHANGED/);
  assert.equal(s.acts.length,0);
  s.env.grant={...s.env.grant!,id:'new',windowIdentity:s.env.owner};
  const next=await s.frame(); assert.notEqual(next,old);
  assert.ok((await s.act(old)).isError); assert.ok(!(await s.act(next)).isError);
  assert.ok(!(await s.act(await s.frame())).isError); // intentional same-point repeat, not a retransmit
  assert.equal(s.acts.length,2);
});
test('native strict dispatch checks actual pixel ownership, never activates a window, and refuses semantic fallback',async()=>{
  const script=await readFile(new URL('../src/main/computer/helper.ts',import.meta.url),'utf8');
  const pointChecks=script.split('static void AssertStrictPoint')[1]?.split('public static void PointStrict')[0];
  assert.ok(pointChecks);
  assert.match(pointChecks,/WindowFromPoint\(p\)/);
  assert.match(pointChecks,/GetAncestor\(hit, GA_ROOT\) != target/);
  const point=script.split('public static void PointStrict')[1]?.split('public static void Drag')[0];
  assert.match(point??'',/AssertStrictPoint\(id, identity, intended,[\s\S]+Move\(x, y\);[\s\S]+AssertStrictPoint\(id, identity, actual,[\s\S]+Send\(events\);/);
  const frame=script.split('function Assert-CoordinateFrame')[1]?.split('function Invoke-')[0];
  assert.match(frame??'',/\[Clf\]::AssertStrictForeground\(\$strictWindowId, \$strictWindowIdentity\)\s+return\s+}\s+Assert-Focused \$id/);
  const ui=script.split('function Act-UiElement')[1]?.split('function Find-UiElements')[0];
  assert.match(ui??'',/AssertStrictForeground\(\$strict, \$identity\) }\s+\$value.SetValue/);
  assert.match(ui??'',/AssertStrictForeground\(\$strict, \$identity\) }\s+\(\[System.Windows.Automation.InvokePattern\]\$pattern\).Invoke/);
  assert.match(ui??'',/if \(\$strict -gt 0\) { throw "UI_INVOKE_UNSUPPORTED:[\s\S]+Assert-Focused \$id/);
});
