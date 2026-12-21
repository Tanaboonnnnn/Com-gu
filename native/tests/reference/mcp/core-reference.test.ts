// Test-only. Run in an isolated archive of the pinned tree via capture-reference.py.
import {it,expect} from 'vitest';
import http from 'node:http';
import {promises as fs} from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {createHash} from 'node:crypto';
function normalized(v:any):any{
 if(Array.isArray(v))return v.map(normalized);
 if(v!==null&&typeof v==='object')return Object.fromEntries(Object.keys(v).sort().map(k=>[k,normalized(v[k])]));
 return v;
}
function schemaDigests(tools:any[]){
 const order=tools.map(t=>t.name);
 if(new Set(order).size!==tools.length)throw Error('duplicate tools');
 return {order,byName:Object.fromEntries(tools.map(t=>[t.name,createHash('sha256').update(JSON.stringify(normalized(t))).digest('hex')]))};
}
import {defaultConfig,initConfigPath,saveConfig} from '../src/main/config.js';
import {startMcpServer} from '../src/main/mcp/server.js';
import {DEFAULT_CAPABILITIES} from '../src/shared/types.js';
import {coreWire} from './wire.mjs';
import fixture from './fixture.json';
function post(url:URL,wire:any):Promise<any>{
 if(url.hostname!=='127.0.0.1'||url.protocol!=='http:')throw Error('fixture requires IPv4 loopback');
 const data=JSON.stringify(wire.body);
 return new Promise((resolve,reject)=>{
 const req=http.request(url,{method:'POST',headers:{'content-type':'application/json',
    'accept':'application/json, text/event-stream',...wire.headers}},res=>{
   const chunks:Buffer[]=[];let count=0;
   res.on('data',(c:Buffer)=>{count+=c.length;if(count>1024*1024){res.destroy(new Error('over fixture limit'));return}chunks.push(c)});
   res.on('error',reject);
   res.on('end',()=>{try{
     const raw=Buffer.concat(chunks).toString().trim(),line=raw.split(/\r?\n/).filter(l=>l.startsWith('data:')).at(-1);
     resolve({status:res.statusCode,body:JSON.parse(line?line.slice(5).trim():raw)});
    }catch{reject(new Error('non-JSON RPC result'))}});
 });
 req.setTimeout(5000,()=>req.destroy(new Error('loopback timeout')));req.on('error',reject);req.end(data);
 });
}
it('collects generic client observations from the real legacy listener under an isolated read-only profile',async()=>{
 // Non-network data URL: if the loopback-only setup is missing, native fetch succeeds and this test fails.
 await expect(Promise.resolve().then(()=>fetch('data:text/plain,fixture-only'))).rejects.toThrow('Non-loopback fetch prohibited in native QA');
 const base=await fs.mkdtemp(path.join(os.tmpdir(),'oracle-core-'));initConfigPath(base);
 const roots=[{name:'workspace',path:base}];await saveConfig({...defaultConfig(),roots,readOnly:true});
 const ep=await startMcpServer(()=>({roots,caps:{...DEFAULT_CAPABILITIES},readOnly:true,sessionTools:false,agentTools:false})); 
 try{
 const obs:Record<string,unknown>={};
 const core=new URL(ep.urls.core),desktop=new URL(ep.urls.desktop);
 for(const row of fixture.observations.filter(x=>x.source==='local-core-wire')){
  if(!row.operation){obs[row.id]={distinct:core.pathname.split('/').at(-1)!==desktop.pathname.split('/').at(-1),oneLoopbackOrigin:core.origin===desktop.origin&&core.hostname==='127.0.0.1'};continue}
  const role=row.role as 'core'|'desktop',url=new URL(ep.urls[role]);
  const [blank,mcp,actualRole,token,...extra]=url.pathname.split('/');
  if(blank||mcp!=='mcp'||actualRole!==role||extra.length||!/^[A-Za-z0-9_-]{43}$/.test(token||''))throw Error('unexpected endpoint shape (redacted)');
  const {status,body:d}=await post(url,coreWire(row));
  if(!d.result)throw Error('missing result (all details redacted)');
  obs[row.id]=row.operation==='initialize'?{status,jsonrpc:d.jsonrpc,id:d.id,
    protocolVersion:d.result.protocolVersion,name:d.result.serverInfo.name,path:'/mcp/'+role+'/{'+role+'-secret}'}:
    {status,jsonrpc:d.jsonrpc,id:d.id,names:d.result.tools.map((x:any)=>x.name).sort(),descriptors:schemaDigests(d.result.tools)};
 }
 await fs.writeFile(process.env.ORACLE_OBSERVATIONS!,JSON.stringify(obs),{mode:0o600});
 expect(Object.keys(obs)).toHaveLength(5);
 }finally{await ep.stop();await fs.rm(base,{recursive:true,force:true})}
});
