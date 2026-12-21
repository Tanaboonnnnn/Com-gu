// Synthetic v4.1.7 Core wire probes; no tool calls or connection to real providers.
import {it,expect} from 'vitest';
import http from 'node:http';
import {promises as fs} from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {defaultConfig,initConfigPath,saveConfig} from '../src/main/config.js';
import {startMcpServer} from '../src/main/mcp/server.js';
import {DEFAULT_CAPABILITIES} from '../src/shared/types.js';
const recent='2026-07-28', future='2099-01-01', init='2025-06-18', cap='io.modelcontextprotocol/clientCapabilities', ver='io.modelcontextprotocol/protocolVersion';
type Row={label:string; method?: string; version?:string; claim?:string|number; caps?:unknown;header?:string;mirror?:string;jsonrpc?:string;id?:string|number;noId?:boolean;params?:object};
const rows:Row[]=[
 {label:'legacy-2024-10-07',method:'initialize',version:'2024-10-07'},
 {label:'legacy-2024-11-05',method:'initialize',version:'2024-11-05'},
 {label:'legacy-2025-03-26',method:'initialize',version:'2025-03-26'},
 {label:'legacy-2025-06-18',method:'initialize',version:init},
 {label:'legacy-2025-11-25',method:'initialize',version:'2025-11-25'},
 {label:'legacy-unknown-fallback',method:'initialize',version:'unknown'},
 {label:'legacy-modern-request-fallback',method:'initialize',version:recent},
 {label:'legacy-header-present',method:'initialize',version:init,header:'2025-03-26'},
 {label:'legacy-header-unsupported',method:'initialize',version:init,header:'2020-01-01'},
 {label:'legacy-header-modern-and-malformed-meta',method:'initialize',version:init,claim:recent,caps:'none',header:recent},
 {label:'legacy-header-modern',method:'initialize',version:init,header:recent},
 {label:'legacy-list-header-supported',header:init},
 {label:'legacy-list-header-unsupported',header:'2020-01-01'},
 {label:'legacy-list-header-no-claim',header:recent},
 {label:'legacy-list-no-handshake'},
 {label:'legacy-discover',method:'server/discover',header:init},
 {label:'legacy-bad-init-params',method:'initialize',params:{}},
 {label:'legacy-invalid-jsonrpc',jsonrpc:'1.0'},
 {label:'modern-discover',method:'server/discover',claim:recent,caps:{},header:recent,mirror:'server/discover',id:'discover'},
 {label:'modern-list',claim:recent,caps:{},header:recent,mirror:'tools/list'},
 {label:'modern-list-missing-header',claim:recent,caps:{},mirror:'tools/list'},
 {label:'modern-list-missing-method',claim:recent,caps:{},header:recent},
 {label:'modern-list-mismatched-version',claim:recent,caps:{},header:init,mirror:'tools/list'},
 {label:'modern-list-mismatched-method',claim:recent,caps:{},header:recent,mirror:'ping'},
 {label:'modern-list-future-and-method-mismatch',claim:future,caps:{},header:future,mirror:'ping'},
 {label:'modern-list-future',claim:future,caps:{},header:future,mirror:'tools/list'},
 {label:'modern-list-future-without-mirror-headers',claim:future,caps:{}},
 {label:'modern-list-invalid-meta-claim',claim:1,caps:{},header:recent,mirror:'tools/list'},
 {label:'modern-list-invalid-meta-caps',claim:recent,caps:'none',header:recent,mirror:'tools/list'},
 {label:'modern-list-missing-meta-caps',claim:recent,header:recent,mirror:'tools/list'},
 {label:'modern-list-legacy-claim',claim:init,caps:{},header:init,mirror:'tools/list'},
 {label:'modern-ping',method:'ping',claim:recent,caps:{},header:recent,mirror:'ping'},
 {label:'legacy-ping',method:'ping',header:'2025-03-26'},
 {label:'legacy-initialized',method:'notifications/initialized',noId:true},
 {label:'modern-bad-method-discovery-scope',method:'fixture/unknown',claim:recent,caps:{},header:recent,mirror:'fixture/unknown'},
 {label:'legacy-bad-method-discovery-scope',method:'fixture/unknown',header:init},
 {label:'legacy-initialize-falls-back-when-modern-meta-invalid',method:'initialize',claim:recent,caps:'none',version:init},
 {label:'modern-initialize-with-envelope',method:'initialize',claim:recent,caps:{},header:recent,mirror:'initialize',version:init},
];
function post(url:URL,row:Row):Promise<{status:number|undefined;json:any}>{
 if(url.hostname!=='127.0.0.1'||url.protocol!=='http:')throw Error('non-loopback request forbidden');
 const method=row.method??'tools/list';
 const p=row.params??(row.version?{protocolVersion:row.version,capabilities:{},clientInfo:{name:'synthetic',version:'1'}}:{});
 const payload=JSON.stringify({jsonrpc:row.jsonrpc??'2.0',...(row.noId?{}:{id:row.id??7}),method,
   params:{...p,...(row.claim===undefined?{}:{_meta:{[ver]:row.claim,...(row.caps===undefined?{}:{[cap]:row.caps})}})}});
 return new Promise((resolve,reject)=>{
 const req=http.request(url,{method:'POST',headers:{'content-type':'application/json','content-length':Buffer.byteLength(payload),
    'accept':'application/json, text/event-stream',...(row.header?{'MCP-Protocol-Version':row.header}:{}),...(row.mirror?{'Mcp-Method':row.mirror}:{})}},res=>{
   const chunks:Buffer[]=[];let count=0;
   res.on('data',(c:Buffer)=>{count+=c.length;if(count>1024*1024){res.destroy(new Error('response exceeded fixture limit'));return}chunks.push(c)});
   res.on('error',reject);
   res.on('end',()=>{try{
     const raw=Buffer.concat(chunks).toString().trim(),line=raw.split(/\r?\n/).filter(l=>l.startsWith('data:')).at(-1);
     resolve({status:res.statusCode,json:raw?JSON.parse(line?line.slice(5).trim():raw):null});
   }catch{reject(new Error('unexpected protocol reply'))}});
 });
 req.setTimeout(5000,()=>req.destroy(new Error('loopback timeout')));req.on('error',reject);req.end(payload);
 });
}
it('records selected protocol observations',async()=>{
 await expect(Promise.resolve().then(()=>fetch('data:text/plain,fixture-only'))).rejects.toThrow('Non-loopback fetch prohibited in native QA');
 const base=await fs.mkdtemp(path.join(os.tmpdir(),'envelope-core-'));initConfigPath(base);
 const roots=[{name:'workspace',path:base}];
 let ep;
 try{
   await saveConfig({...defaultConfig(),roots,readOnly:true});
   ep=await startMcpServer(()=>({roots,caps:{...DEFAULT_CAPABILITIES},readOnly:true,sessionTools:false,agentTools:false}));
   const url=new URL(ep.urls.core);
   const observations=[];
   for(const row of rows){
    const {status,json:r}=await post(url,row);
    observations.push({input:row,status,...(r?{jsonrpc:r.jsonrpc,returnId:r.id,...(r.error?{code:r.error.code}:{
      protocolVersion:r.result?.protocolVersion, supportedVersions:r.result?.supportedVersions, responseKeys:Object.keys(r.result??{}).sort()})}:{})});
   }
   await fs.writeFile(process.env.ORACLE_OBSERVATIONS!,JSON.stringify(observations,null,2)+'\n',{mode:0o600});
 }finally{await ep?.stop();await fs.rm(base,{recursive:true,force:true})}
});
