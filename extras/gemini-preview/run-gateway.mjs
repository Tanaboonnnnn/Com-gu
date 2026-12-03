import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {join} from 'node:path';
import {mkdir,readFile} from 'node:fs/promises';
import {once} from 'node:events';
import {createGateway} from './gateway.mjs';
const exec=promisify(execFile);
const args=process.argv.slice(2);
const opt=k=>args[args.indexOf(k)+1];
const issuer=args.includes('--issuer')?opt('--issuer'):'';
const port=args.includes('--port')?Number(opt('--port')):0;
const expected='COMGU_GEMINI_SYNTHETIC_CHECK_715b';
const fixture=args.includes('--fixture')?opt('--fixture'):'';
const work=join(process.env.LOCALAPPDATA,'ComGuGeminiPreview');
const ps=join(process.env.SystemRoot,'System32','WindowsPowerShell','v1.0','powershell.exe');
const discovery="$ids=@(Get-Process -Name ComGu -ErrorAction Stop|Select-Object -ExpandProperty Id);$p=@(Get-NetTCPConnection -State Listen -LocalAddress 127.0.0.1 -ErrorAction Stop|Where-Object{ $_.OwningProcess -in $ids -and $_.LocalPort -notin (8765..8769) }|Sort-Object LocalPort -Unique|Select-Object -ExpandProperty LocalPort);if($p.Count -ne 1){exit 2};[Console]::Write($p[0])";
async function coreEndpoint(){
 const r=await exec(ps,['-NoLogo','-NoProfile','-NonInteractive','-Command',discovery],{windowsHide:true,timeout:8000,maxBuffer:4096});
 const corePort=Number(r.stdout.trim());
 if(!Number.isInteger(corePort)||corePort<1||corePort>65535)throw Error('listener');
 for(const d of ['chat-on-steroids','comgu']){
  try{
   const x=JSON.parse((await readFile(join(process.env.APPDATA,d,'mcp-credentials.json'),'utf8')).replace(/^\uFEFF/,''));
   if(/^[A-Za-z0-9_-]{43}$/.test(x.core))return 'http://127.0.0.1:'+corePort+'/mcp/core/'+x.core;
  }catch{}
 }
 throw Error('profile');
}
async function rpc(url,id,method,params,headers={}){
 const r=await fetch(url,{method:'POST',redirect:'error',signal:AbortSignal.timeout(6500),headers:{...headers,'content-type':'application/json',accept:'application/json, text/event-stream'},body:JSON.stringify({jsonrpc:'2.0',...(id===null?{}:{id}),method,params})});
 if(id===null){if(r.status!==202)throw Error('notify');return;}
 if(!r.ok)throw Error('upstream');
 const reader=r.body.getReader();
 let f=[],len=0;
 for(;;){const x=await reader.read();if(x.done)break;len+=x.value.byteLength;if(len>131072){await reader.cancel();throw Error('size');}f.push(x.value);}
 const body=Buffer.concat(f).toString('utf8');
 const data=body.startsWith('{')?body:body.split(/\r?\n/).find(x=>x.startsWith('data: '))?.slice(6);
 const result=JSON.parse(data)?.result;
 if(!result||result.isError)throw Error('upstream');
 return {result,session:r.headers.get('mcp-session-id')};
}
async function readFixture(){
 const url=await coreEndpoint();
 const {result,session}=await rpc(url,1,'initialize',{protocolVersion:'2025-06-18',capabilities:{},clientInfo:{name:'comgu-gemini-sidecar',version:'0.0.1'}});
 const headers={'MCP-Protocol-Version':result.protocolVersion,...(session?{'Mcp-Session-Id':session}:{})};
 await rpc(url,null,'notifications/initialized',{},headers);
 const v=await rpc(url,2,'tools/call',{name:'read',arguments:{paths:[fixture],max_bytes:256}},headers);
 if(!v.result?.content?.some(x=>x.type==='text'&&x.text.includes(expected)))throw Error('fixture');
 return expected;
}
let app;
try{
 if(!Number.isInteger(port)||port<0||port>65535)throw Error('port');
 if(!/^\/[A-Za-z0-9][A-Za-z0-9_-]{0,79}\/\.comgu-gemini-fixture\.txt$/.test(fixture))throw Error('fixture');
 await mkdir(work,{recursive:true});
 const g=await createGateway({issuer,db:join(work,'pairing.json'),readFixture});
 app=g.app;
 app.listen(port,'127.0.0.1');await once(app,'listening');
 console.log('Listening on 127.0.0.1:'+app.address().port);
 if(args.includes('--pair')){
  if(!process.stdout.isTTY)throw Error('pairing requires a local interactive terminal');
  const {pin}=await g.pairing.arm();
  console.log('One-time pairing code (5 minutes; do not share): '+pin);
 }
 if(args.includes('--smoke')){
  const x=await fetch('http://127.0.0.1:'+app.address().port+'/mcp',{method:'POST',headers:{'content-type':'application/json'},body:'{}'});
  if(x.status!==401||await readFixture()!==expected)throw Error('smoke');
  console.log('PASS unauthenticated gateway rejected; actual ComGu fixture read');
  app.close();
 }
}catch{console.error('Gateway did not start or verify. No credential details emitted.');app?.close();process.exitCode=1;}
