// Developer-owned ephemeral loopback fixture: read-only capabilities and inert window metadata only.
import {it,expect} from 'vitest';
import http from 'node:http';
import {promises as fs} from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import {defaultConfig,initConfigPath,saveConfig} from '../src/main/config.js';
import {startMcpServer,type McpEndpoint} from '../src/main/mcp/server.js';
import {DEFAULT_CAPABILITIES} from '../src/shared/types.js';
import type {DesktopDriver} from '../src/main/desktop/driver.js';

const marker='COMGU_AUTHORITY_SYNTHETIC_FILE_V1';
const windowTitle='ComGu Authority Synthetic Window';
const prm='/.well-known/oauth-protected-resource';
const initialize={method:'initialize',params:{protocolVersion:'2025-06-18',capabilities:{},clientInfo:{name:'offline-authority',version:'1'}}};
const discover={method:'tools/list',params:{}};
const read={method:'tools/call',params:{name:'read',arguments:{paths:['/workspace/fixture.txt']}}};
const observe={method:'tools/call',params:{name:'observe',arguments:{what:'windows'}}};

type Rpc={method:string;params:object};
type Response={status:number|undefined;body:any};
function request(url:URL,rpc?:Rpc):Promise<Response>{
 if(url.protocol!=='http:'||url.hostname!=='127.0.0.1'||url.username||url.password)throw Error('no non-loopback requests');
 const data=rpc?JSON.stringify({jsonrpc:'2.0',id:7,...rpc}):null;
 return new Promise((resolve,reject)=>{
 const req=http.request(url,{method:rpc?'POST':'GET',headers:data?{'content-type':'application/json','content-length':Buffer.byteLength(data),'accept':'application/json, text/event-stream'}:{}},res=>{
   const chunks:Buffer[]=[];let received=0;
   res.on('data',(c:Buffer)=>{received+=c.length;if(received>1024*1024){res.destroy(new Error('fixture response too large'));return}chunks.push(c)});
   res.on('error',()=>reject(new Error('fixture response I/O failure')));
   res.on('end',()=>{try{
     const raw=Buffer.concat(chunks).toString().trim(),line=raw.split(/\r?\n/).filter(l=>l.startsWith('data:')).at(-1);
     resolve({status:res.statusCode,body:raw?JSON.parse(line?line.slice(5).trim():raw):null});
   }catch{reject(new Error('fixture received non-JSON response'))}});
 });
 req.setTimeout(5000,()=>req.destroy(new Error('loopback timeout')));
 req.on('error',()=>reject(new Error('loopback request failure')));
 req.end(data??undefined);
 });
}
function surface(base:URL, pathname:string):URL {
 const u=new URL(base);u.pathname=pathname;return u;
}
const names=(r:Response):string[]=>r.body.result.tools.map((t:{name:string})=>t.name);
function contents(r:Response):string {
 const content=r.body?.result?.content;
 return Array.isArray(content)?content.filter((x:{type:string})=>x.type==='text').map((x:{text:string})=>x.text).join('\n'):'';
}
function callProjection(r:Response, syntheticMarker:string){
 return {status:r.status,rpcError:r.body?.error?.code??null,
   toolError:r.body?.result?.isError===true,toolDisabled:contents(r).includes('TOOL_DISABLED'),
   syntheticPayloadReturned:contents(r).includes(syntheticMarker)};
}
function deniedRoute(r:Response){
 return {status:r.status,notFound:r.body?.error==='not_found',resultPresent:Object.hasOwn(r.body??{},'result')};
}
const statusNames=(r:Response)=>({status:r.status,names:names(r)});
const token=(u:URL)=>u.pathname.split('/').at(-1)!;
function metadata(r:Response, expected:URL){
 // Keep only booleans; never persist values from an unexpected metadata list.
 const emptyArray=(value:unknown)=>Array.isArray(value)&&value.length===0;
 return {status:r.status,exactResource:r.body?.resource===expected.href,
   oauthServersEmpty:emptyArray(r.body?.authorization_servers),scopesEmpty:emptyArray(r.body?.scopes_supported)};
}
it('captures the exact local Core/Desktop authority and cached revocation behavior',async()=>{
 await expect(Promise.resolve().then(()=>fetch('data:text/plain,fixture-only'))).rejects.toThrow('Non-loopback fetch prohibited in native QA');
 const profile=await fs.mkdtemp(path.join(os.tmpdir(),'comgu-authority-'));
 const root=path.join(profile,'workspace');
 let ep:McpEndpoint|undefined;
 try{
   await fs.mkdir(root);await fs.writeFile(path.join(root,'fixture.txt'),marker+'\n',{mode:0o600});
   initConfigPath(profile);
   const roots=[{name:'workspace',path:root}];
   let caps={...DEFAULT_CAPABILITIES,screen:true};
   // Injected driver has one synthetic window. No native screen, capture, input,
   // clipboard, background app interaction, or real desktop access is possible.
   let observeCount=0,actCount=0;
   const driver={
     capabilities:async()=>({
       available:true,capture:false,pointer:false,keyboard:false,clipboardRead:false,clipboardWrite:false,windows:true,uiElements:false,focus:false
     }),
     observe:async(query:{kind:string})=>{
       if(query.kind!=='windows')throw Error('unexpected synthetic observation');
       observeCount++;
       return {screen:{width:320,height:240},windows:[
         {id:'authority-fixture',process:'inert-fixture',x:0,y:0,width:80,height:60,state:'normal',title:windowTitle}
       ]};
     },
     act:async()=>{actCount++;throw Error('no action permitted in this fixture')},
     dispose:async()=>{}
   } as unknown as DesktopDriver;
   const persist=async()=>saveConfig({...defaultConfig(),roots,readOnly:true,capabilities:caps});
   await persist();
   const start=()=>startMcpServer(()=>({roots,caps,readOnly:true,sessionTools:false,agentTools:false}),undefined,'desktop-app',driver);
   ep=await start();
   const core=new URL(ep.urls.core),desktop=new URL(ep.urls.desktop);
   const log:Record<string,unknown>=Object.create(null);
   log.credentials={independent:token(core)!==token(desktop),sameOrigin:core.origin===desktop.origin,
     bothShapes:core.pathname==='/mcp/core/'+token(core)&&desktop.pathname==='/mcp/desktop/'+token(desktop)
       &&[core,desktop].every(u=>/^[A-Za-z0-9_-]{43}$/.test(token(u)))};
   for(const [role,url] of [['core',core],['desktop',desktop]] as const){
     const accepted=await request(url,initialize);
     log[role+'Initialize']={status:accepted.status,name:accepted.body?.result?.serverInfo?.name};
     log[role+'Metadata']=metadata(await request(surface(url,prm+url.pathname)),url);
     log[role+'MissingCredential']=deniedRoute(await request(surface(url,'/mcp/'+role),discover));
   }
   log.coreWithDesktopCredential=deniedRoute(await request(surface(core,'/mcp/core/'+token(desktop)),discover));
   log.desktopWithCoreCredential=deniedRoute(await request(surface(desktop,'/mcp/desktop/'+token(core)),discover));
   log.coreMetadataWithDesktopCredential=deniedRoute(await request(surface(core,prm+'/mcp/core/'+token(desktop))));
   log.desktopMetadataWithCoreCredential=deniedRoute(await request(surface(desktop,prm+'/mcp/desktop/'+token(core))));
   log.coreDiscovery= statusNames(await request(core,discover));
   log.desktopDiscovery= statusNames(await request(desktop,discover));
   log.coreRead=callProjection(await request(core,read),marker);
   log.desktopObserve=callProjection(await request(desktop,observe),windowTitle);
   log.desktopRead=callProjection(await request(desktop,read),marker);
   log.coreObserve=callProjection(await request(core,observe),windowTitle);
   caps={...caps,browse:false,read:false,metadata:false,search:false};
   await persist();
   log.cachedCoreDiscovery= statusNames(await request(core,discover));
   log.cachedCoreRead=callProjection(await request(core,read),marker);
   log.desktopUnaffectedByCoreRevocation=callProjection(await request(desktop,observe),windowTitle);
   caps={...caps,screen:false};
   await persist();
   log.cachedDesktopDiscovery= statusNames(await request(desktop,discover));
   log.cachedDesktopObserve=callProjection(await request(desktop,observe),windowTitle);
   await ep.stop();ep=undefined;
   ep=await start();
   const freshCore=new URL(ep.urls.core),freshDesktop=new URL(ep.urls.desktop);
   log.credentialsAfterRestart={coreUnchanged:token(freshCore)===token(core),desktopUnchanged:token(freshDesktop)===token(desktop)};
   log.freshCoreDiscovery= statusNames(await request(freshCore,discover));
   log.freshDesktopDiscovery= statusNames(await request(freshDesktop,discover));
   log.driverCalls={observe:observeCount,act:actCount};
   // Returned only through a trusted location under the capture script's owned temp.
   // No raw payloads, credentials, paths, contents or timestamps are serialized.
   await fs.writeFile(process.env.ORACLE_OBSERVATIONS!,JSON.stringify(log,null,2)+'\n',{mode:0o600});
 }finally{await ep?.stop();await fs.rm(profile,{recursive:true,force:true})}
});
