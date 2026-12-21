// No sockets, external services, files in real profiles, credential lookups or provider commands.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { stripTypeScriptTypes } from 'node:module';
import { Readable } from 'node:stream';
const read=(repo,pin,path)=>execFileSync('git',['-C',repo,'show',pin+':'+path],{encoding:'utf8'});
const load=text=>import('data:text/javascript;base64,'+Buffer.from(text).toString('base64'));
async function gemini(makeServer,row){
 const fake='x'.repeat(43); // deterministic verifier for this single in-process handler, not an OAuth or pairing test
 const server=makeServer({verify:async t=>t===fake,workspaceCore:{listTools:async()=>[],callTool:async()=>{throw Error('not part of fixture')}}});
 const body={jsonrpc:'2.0',...(row.method==='notifications/initialized'?{}:{id:'fixture'}),method:row.method,
  ...(row.method==='initialize'?{params:{protocolVersion:row.version,clientInfo:{name:'offline-fixture',version:'1'},capabilities:{}}}:{})};
 const req=Object.assign(Readable.from([Buffer.from(JSON.stringify(body))]),{
  url:'/mcp',method:'POST',headers:{'content-type':'application/json',...(row.id.endsWith('no-authorization')?{}:{authorization:'Bearer '+fake})}
 });
 let status, data;
 const res={writeHead(n){status=n;this.headersSent=true;},end(s){data=s},headersSent:false};
 const [listener]=server.listeners('request');
 await listener(req,res);
 if(data===undefined)return {status,noBody:true};
 const d=JSON.parse(data);
 if(d.error)return {status,error:d.error};
 if(row.method==='initialize')return {status,jsonrpc:d.jsonrpc,id:d.id,protocolVersion:d.result.protocolVersion,name:d.result.serverInfo.name};
 return {status,jsonrpc:d.jsonrpc,id:d.id,result:d.result};
}
export async function collectLocal(repo,f){
 const src=p=>read(repo,f.reference,p);
 const {makeServer}=await load(src('extras/gemini-preview/boundary.mjs'));
 const paths=await load(stripTypeScriptTypes(src('src/main/gemini-path.ts')));
 const zrok=await load(src('extras/gemini-preview/zrok-ingress.mjs'));
 const out={};
 for(const r of f.observations.filter(r=>r.source==='local-gemini-handler'))out[r.id]=await gemini(makeServer,r);
 const types=src('src/shared/types.ts'),config=src('src/main/config.ts'),dispatch=src('src/main/tunnel/index.ts');
 const quoted=s=>Array.from(s.matchAll(/'([^']+)'/g),m=>m[1]);
 const lock=(s,re)=>{const m=re.exec(s);assert.ok(m,'missing pinned source declaration');return m[1]};
 out['core.provider-kinds']={
  config:quoted(lock(config,/kind: z\.enum\(\[([^\]]+)\]\)/)),
  dispatch:[...lock(dispatch,/switch \(opts\.settings\.kind\) \{([\s\S]*?)default:/).matchAll(/case '([^']+)'/g)].map(m=>m[1]),
  type:quoted(lock(types,/export type TunnelKind = ([^;]+);/))
 };
 const host='unit.fixture.ts.net', k=host+':443', local=12345;
 const mounts=paths.GEMINI_SHARED_MOUNTS, base='http://127.0.0.1:'+local;
 const map={TCP:{443:{HTTPS:true}},Web:{[k]:{Handlers:{
  '/comgu':{Proxy:base},'/.well-known/oauth-protected-resource/comgu/mcp':{Proxy:base+'/.well-known/oauth-protected-resource/mcp'},
  '/.well-known/oauth-authorization-server/comgu':{Proxy:base+'/.well-known/oauth-authorization-server'}
 }}},AllowFunnel:{[k]:true}};
 const partial=structuredClone(map);delete partial.Web[k].Handlers['/comgu'];
 const privateMap=structuredClone(map);privateMap.AllowFunnel[k]=false;
 out['gemini.tailscale.shared443']={mounts,complete:paths.classifyPathMapping(map,host,local),
   partial:paths.classifyPathMapping(partial,host,local),private:paths.classifyPathMapping(privateMap,host,local)};
 const issuer='https://fixture.shares.zrok.io';
 const admission=zrok.createZrokAdmission(issuer,async()=>{throw Error('no proof, no network')});
 out['gemini.zrok2.reserved-origin']={reserved:zrok.isZrokIssuer(issuer),subpath:zrok.isZrokIssuer(issuer+'/comgu'),
  tailnet:zrok.isZrokIssuer('https://'+host),loopbackPort:zrok.ZROK_COMGU_PORT,readyBeforeProof:admission.ready()};
 admission.close();
 return out;
}
