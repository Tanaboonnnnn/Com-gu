import {test,expect} from 'vitest';
import {spawn,spawnSync,type ChildProcess} from 'node:child_process';
import {mkdtemp,mkdir,readdir,readFile,writeFile,rm} from 'node:fs/promises';
import {createHash,randomBytes} from 'node:crypto';
import {once} from 'node:events';
import {createServer} from 'node:net';
import {tmpdir} from 'node:os';
import path from 'node:path';
// @ts-expect-error Standalone JavaScript harness.
import {coreSmokeConfig} from '../scripts/smoke-packaged-core.mjs';
// @ts-expect-error Standalone JavaScript harness.
import {createLocalSession} from '../extras/gemini-preview/local-session.mjs';
import {initConfigPath,loadConfig,updateConfig} from '../src/main/config.js';
import {startGeminiConnection} from '../src/main/gemini-connection.js';

const executable=process.env.COMGU_TEST_PACKAGED_EXE;
const sleep=(ms:number)=>new Promise(r=>setTimeout(r,ms));
async function takeTestPort():Promise<number>{
 const socket=createServer();
 socket.listen(0,'127.0.0.1');
 await once(socket,'listening');
 const address=socket.address();
 if(!address||typeof address==='string')throw new Error('No assigned test port');
 await new Promise<void>((resolve,reject)=>socket.close(err=>err?reject(err):resolve()));
 return address.port;
}
test.skipIf(process.platform!=='win32'||!executable)('local OAuth gateway operates on real Windows workspace, then revokes the test client',async()=>{
 const dir=await mkdtemp(path.join(tmpdir(),'comgu-gemini-oauth-workspace-'));
 const root=path.join(dir,'workspace'), profile=path.join(dir,'profile'), marker=path.join(dir,'ready.json');
 const oldPath=process.env.Path;
 const system=process.env.SystemRoot??'C:\\Windows';
 process.env.Path=[path.join(system,'System32'),system].join(';');
 // Both variants exercise only a loopback gateway; no Tailscale or Google network call.
 const mounted=process.env.COMGU_TEST_GEMINI_PATH==='1';
 const issuer=mounted?'https://fixture.tailnet.ts.net/comgu':'https://workspace-acceptance.example.test';
 const redirect='https://oauth-redirect.googleusercontent.com/r/local-workspace-acceptance';
 let child:ChildProcess|undefined;
 let connection:Awaited<ReturnType<typeof startGeminiConnection>>|undefined;
 try{
  await mkdir(root); await mkdir(profile);
  // This case exercises an explicit Gemini edit grant, not an inherited GPT permission.
  await writeFile(path.join(profile,'config.json'),JSON.stringify(coreSmokeConfig(root,true)));
  initConfigPath(profile);await loadConfig();
  await updateConfig(config=>({...config,roots:config.roots.map(r=>({...r,gemini:'edit' as const}))}));
  await writeFile(path.join(root,'note.txt'),'before candidate check');
  await writeFile(path.join(root,'pixel.png'),Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=','base64'));
  await writeFile(path.join(dir,'outside.txt'),'external fixture not exposed');
  child=spawn(executable!,['--user-data-dir='+profile],{env:{...process.env,COMGU_PERF_MCP_ENDPOINT_FILE:marker},stdio:'ignore',windowsHide:true});
  let endpoint:string|undefined;
  for(let i=0;i<300&&!endpoint;i++){
   try{endpoint=JSON.parse(await readFile(marker,'utf8')).url;}
   catch(e){if(!(e&&typeof e==='object'&&'code' in e&&e.code==='ENOENT')&&!(e instanceof SyntaxError))throw e;}
   if(!endpoint)await sleep(100);
  }
  expect(typeof endpoint).toBe('string');
  const workspaceCore=createLocalSession({resolveEndpoint:async()=>endpoint});
  initConfigPath(profile);await loadConfig();
  const port=await takeTestPort();
  connection=await startGeminiConnection({issuer,port,profileDirectory:profile,selectedRoot:'fixture'});
  const base='http://127.0.0.1:'+port;
  if(mounted){
   // Tailscale strips each mount before forwarding to its loopback target.
   expect((await fetch(base+'/comgu/mcp',{redirect:'error'})).status).toBe(404);
   const metadata=await fetch(base+'/.well-known/oauth-protected-resource/mcp',{redirect:'error'});
   expect(metadata.status).toBe(200);
   expect(await metadata.json()).toMatchObject({resource:issuer+'/mcp',authorization_servers:[issuer]});
   const authority=await fetch(base+'/.well-known/oauth-authorization-server',{redirect:'error'});
   expect(authority.status).toBe(200);
   expect(await authority.json()).toMatchObject({issuer,authorization_endpoint:issuer+'/authorize',token_endpoint:issuer+'/token'});
  }
  const post=(p:string,b:object|URLSearchParams,auth?:string)=>fetch(base+p,{method:'POST',redirect:'manual',headers:{...(mounted&&p==='/authorize'?{origin:new URL(issuer).origin}:{}),'content-type':b instanceof URLSearchParams?'application/x-www-form-urlencoded':'application/json',...(auth?{authorization:'Bearer '+auth}:{})},body:b instanceof URLSearchParams?b:JSON.stringify(b)});
  let id=0;
  const rpc=(method:string,params:object,auth?:string)=>post('/mcp',{jsonrpc:'2.0',id:++id,method,params},auth);
  expect((await rpc('tools/list',{})).status).toBe(401);
  expect((await rpc('tools/list',{},'b'.repeat(43))).status).toBe(401);
  const {pin,clientId:client,clientSecret:secret,mcpUrl,workspaceLabel}=await connection.begin();
  expect(mcpUrl).toBe(issuer+'/mcp');
  expect(workspaceLabel).toBe('fixture');
  const verifier=randomBytes(32).toString('base64url');
  const state=randomBytes(32).toString('base64url');
  const values={client_id:client,redirect_uri:redirect,response_type:'code',code_challenge:createHash('sha256').update(verifier).digest('base64url'),code_challenge_method:'S256',state,resource:issuer+'/mcp'};
  const consent=await fetch(base+'/authorize?'+new URLSearchParams(values));
  expect(consent.status).toBe(200);
  const consentHtml=await consent.text();
  expect(consentHtml.includes('Workspace: <strong>fixture</strong>')).toBe(true);
  if(mounted)expect(consentHtml).toContain('action="/comgu/authorize"');
  const confirmation=consentHtml.match(/name="confirmation" value="([^"]+)"/)?.[1];
  expect(confirmation).toBeTruthy();
  const rejected=await post('/authorize',new URLSearchParams({...values,pin:secret,confirmation:confirmation!}));
  expect(rejected.status).toBe(400);
  expect((await rejected.text()).includes('Pairing code, not the Client Secret')).toBe(true);
  const approved=await post('/authorize',new URLSearchParams({...values,pin:pin.toLowerCase().replaceAll('-',' '),confirmation:confirmation!}));
  expect(approved.status).toBe(200);
  const href=(await approved.text()).match(/id="continue" href="([^"]+)"/)?.[1]?.replaceAll('&amp;','&');
  const callback=new URL(href!);
  expect(callback.origin+callback.pathname).toBe(redirect);
  expect(callback.searchParams.get('state')===state).toBe(true);
  const exchange=await post('/token',new URLSearchParams({grant_type:'authorization_code',client_id:client,client_secret:secret,redirect_uri:redirect,code:callback.searchParams.get('code')!,code_verifier:verifier}));
  expect(exchange.status).toBe(200);
  const {access_token:token}=await exchange.json();
  const listNames=async()=>{
   const response=await rpc('tools/list',{},token);
   expect(response.status).toBe(200);
   return (await response.json()).result.tools.map((tool:{name:string})=>tool.name);
  };
  const fileTools=['read','view_image','apply_patch','files_patch_v1','exec_command','write_stdin'];
  const jobTools=['run_project_task','job_status','job_logs','cancel_job'];
  // The editable fixture enables Command but leaves Screen and Control off.
  expect(await listNames()).toEqual([...fileTools,...jobTools]);
  const doTool=async(name:string,args:object)=>(await (await rpc('tools/call',{name,arguments:args},token)).json()).result;
  expect(JSON.stringify((await doTool('read',{paths:['/fixture/note.txt']})).content)).toContain('before candidate check');
  {
   const found=await doTool('read',{paths:['/fixture/*.txt']});
   expect(JSON.stringify(found.content)).toContain('/fixture/note.txt');
   const primary=await workspaceCore.callTool('read',{paths:['/fixture/note.txt']});
   expect(JSON.stringify(primary.content)).toContain('before candidate check');
   const primaryTools=(await workspaceCore.listTools()).map((tool:{name:string})=>tool.name);
   expect(primaryTools).not.toContain('session');
   expect(primaryTools).not.toContain('agents');
  }
  expect((await doTool('read',{paths:['/fixture/pixel.png']})).isError).toBe(true);
  const expected_sha256=createHash('sha256').update('before candidate check').digest('hex');
  const patch=await doTool('files_patch_v1',{path:'note.txt',expected_sha256,patch:{old_text:'before',new_text:'after'}});
  expect(patch.isError??false).toBe(false);
  expect(patch.structuredContent.sha256).toBe(createHash('sha256').update('after candidate check').digest('hex'));
  expect(await readFile(path.join(root,'note.txt'),'utf8')).toBe('after candidate check');
  const returned=await doTool('read',{paths:[path.join(dir,'outside.txt')]});
  expect(JSON.stringify(returned.content)).not.toContain('external fixture not exposed');
  for(const name of ['observe','computer','agents','session']){
   expect((await (await rpc('tools/call',{name,arguments:{}},token)).json()).error.code).toBe(-32602);
  }
  expect((await doTool('run_project_task',{})).isError).toBe(true);
  expect((await readdir(profile)).some(name=>name.includes('.jobs.sqlite'))).toBe(false);
  if(connection){
   await connection.close();
   connection=await startGeminiConnection({issuer,port,profileDirectory:profile,selectedRoot:'fixture'});
   const reused=await connection.begin();
   expect(Object.keys(reused).sort()).toEqual(['mcpUrl','reused','workspaceLabel']);
   expect(reused.reused).toBe(true);
   expect(reused.mcpUrl).toBe(issuer+'/mcp');
   expect(reused.workspaceLabel).toBe('fixture');
   expect(await listNames()).toEqual([...fileTools,...jobTools]);
  }
  await updateConfig(config=>({...config,capabilities:{...config.capabilities,command:false}}));
  // The endpoint's surface is frozen at creation, the same rule GPT Core follows: `find`
  // only joins a connection that started with Command off, never a live one.
  expect(await listNames()).toEqual(['read','view_image','apply_patch','files_patch_v1']);
  for(const name of jobTools){
   const args=name==='run_project_task'?{task:'test',request_id:'packaged-command-disabled'}:{job_id:'00000000-0000-4000-8000-000000000001'};
   expect((await (await rpc('tools/call',{name,arguments:args},token)).json()).error.code).toBe(-32602);
  }
  expect((await readdir(profile)).some(name=>name.includes('.jobs.sqlite'))).toBe(false);
  await connection.revoke();
  expect((await rpc('tools/list',{},token)).status).toBe(401);
 }finally{
  if(connection)await connection.close();
  if(child?.pid&&child.exitCode===null){
   spawnSync('taskkill.exe',['/PID',String(child.pid),'/T','/F'],{stdio:'ignore',windowsHide:true});
   const running=child; await Promise.race([new Promise(r=>running.once('exit',r)),sleep(4000)]);
  }
  if(oldPath===undefined)delete process.env.Path;else process.env.Path=oldPath;
  await rm(dir,{recursive:true,force:true,maxRetries:10,retryDelay:200});
 }
},65_000);
