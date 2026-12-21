// Pinned v4 loopback probe: only successful initialize/list, no provider or tool calls.
import {it,expect} from 'vitest';
import http from 'node:http';
import {promises as fs} from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {defaultConfig,initConfigPath,saveConfig} from '../src/main/config.js';
import {startMcpServer,type McpEndpoint} from '../src/main/mcp/server.js';
import {DEFAULT_CAPABILITIES} from '../src/shared/types.js';

const legacy='2025-06-18',modern='2026-07-28';
const init={jsonrpc:'2.0',id:7,method:'initialize',params:{
 protocolVersion:legacy,capabilities:{},clientInfo:{name:'read-only-test-fixture',version:'1'}
}};
const list={jsonrpc:'2.0',id:'discover',method:'tools/list',params:{}};
const modernList={...list,params:{_meta:{'io.modelcontextprotocol/protocolVersion':modern,'io.modelcontextprotocol/clientCapabilities':{}}}};
const mirrors={'MCP-Protocol-Version':modern,'Mcp-Method':'tools/list'};
function post(url:URL,payload:object,extra:Record<string,string>={}):Promise<any>{
 if(url.protocol!=='http:'||url.hostname!=='127.0.0.1'||url.username||url.password)throw Error('test only permits IPv4 loopback');
 const bytes=JSON.stringify(payload);
 return new Promise((resolve,reject)=>{
  const req=http.request(url,{method:'POST',headers:{'Content-Type':'application/json','Content-Length':Buffer.byteLength(bytes),'Accept':'application/json, text/event-stream',...extra}},res=>{
    const chunks:Buffer[]=[];let n=0;
    res.on('data',(c:Buffer)=>{n+=c.length;if(n>1024*1024){res.destroy(new Error('safe fixture body bound'));return}chunks.push(c)});
    res.on('error',()=>reject(new Error('loopback response failed')));
    res.on('end',()=>{try{
      const raw=Buffer.concat(chunks).toString('utf8');
      const media=res.headers['content-type']?.split(';')[0];
      const lines=raw.split(/\r?\n/);
      const frames=lines.filter(line=>line.startsWith('data:'));
      const frameEvents=lines.filter(line=>line.startsWith('event:')).map(line=>line.slice(6).trim());
      const eventIds=lines.some(line=>line.startsWith('id:'));
      const d=JSON.parse(media==='text/event-stream'?frames.at(-1)!.slice(5).trim():raw);
      resolve({status:res.statusCode,media,frameCount:frames.length,frameEvents,hasEventId:eventIds,
        hasMcpSessionId:Object.hasOwn(res.headers,'mcp-session-id'),jsonrpc:d.jsonrpc,id:d.id,result:d.result});
    }catch{reject(new Error('invalid fixture framing'))}});
  });
  req.setTimeout(5000,()=>req.destroy(new Error('loopback fixture timeout')));
  req.on('error',()=>reject(new Error('loopback request failed')));
  req.end(bytes);
 });
}
function projection(reply:any,method:'initialize'|'tools/list'){
 expect(reply.status).toBe(200);
 expect(reply.jsonrpc).toBe('2.0');
 const {result,...wire}=reply;
 if(method==='initialize'){
  return {...wire,projected:{
    protocolVersion:result.protocolVersion,serverInfo:result.serverInfo,
    capabilities:result.capabilities,hasInstructions:typeof result.instructions==='string'&&result.instructions.length>0
  }};
 }
 // Public descriptors only. No user/project path, instruction text, URL or key.
 const {tools,_meta,...hints}=result;
 const serverInfo=_meta?.['io.modelcontextprotocol/serverInfo'];
 return {...wire,projected:{tools,metaShape:Object.keys(_meta??{}).sort(),hints,
   ...(serverInfo?{metaServerInfo:{name:serverInfo.name,version:serverInfo.version}}:{})}};
}
it('captures selected successful MCP Streamable HTTP requests',async()=>{
 await expect(Promise.resolve().then(()=>fetch('data:text/plain,fixture-only'))).rejects.toThrow('Non-loopback fetch prohibited in native QA');
 const profile=await fs.mkdtemp(path.join(os.tmpdir(),'read-only-mcp-wire-'));
 let ep:McpEndpoint|undefined;
 try{
  const workspace=path.join(profile,'workspace');await fs.mkdir(workspace);
  initConfigPath(profile);
  const roots=[{name:'workspace',path:workspace}];
  const caps={...DEFAULT_CAPABILITIES};
  await saveConfig({...defaultConfig(),roots,readOnly:true,capabilities:caps});
  ep=await startMcpServer(()=>({roots,caps,readOnly:true,sessionTools:false,agentTools:false}));
  const core=new URL(ep.urls.core),desktop=new URL(ep.urls.desktop);
  const out={
   coreInitialize:projection(await post(core,init),'initialize'),
   desktopInitialize:projection(await post(desktop,init),'initialize'),
   coreLegacyList:projection(await post(core,list),'tools/list'),
   desktopLegacyList:projection(await post(desktop,list),'tools/list'),
   coreModernList:projection(await post(core,modernList,mirrors),'tools/list'),
   desktopModernList:projection(await post(desktop,modernList,mirrors),'tools/list'),
  };
  await fs.writeFile(process.env.ORACLE_OBSERVATIONS!,JSON.stringify(out,null,2)+'\n',{mode:0o600});
 }finally{await ep?.stop();await fs.rm(profile,{recursive:true,force:true})}
});
