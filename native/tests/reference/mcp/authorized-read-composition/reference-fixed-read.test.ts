// Pinned v4 built MCP handler with a Fetch Request object, never fetch()/bind/listen.
import { it, expect } from 'vitest';
import { createMcpHandler } from '@modelcontextprotocol/server';
import { mkdtemp, mkdir, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { defaultConfig, getConfig, initConfigPath, saveConfig } from '../src/main/config.js';
import { buildServer } from '../src/main/mcp/tools.js';
import { DEFAULT_CAPABILITIES } from '../src/shared/types.js';
const modern = '2026-07-28';
const fixturePath = '/fixture/owned.txt';
const data = '\ufeffstart\r\nไทย\r\n\r\nend\r\n';
const fixedId = 'fixed-owned-read';
const caps = {...DEFAULT_CAPABILITIES, command:false, read:true, browse:false, metadata:false,
  search:false, create:false, edit:false, move:false, delete:false};
function project(raw: Record<string,any>, expectedDenied: boolean, isModern: boolean) {
 expect(raw.jsonrpc).toBe('2.0');
 expect(raw.id).toBe(fixedId);
 expect(Object.keys(raw).sort()).toEqual(['id','jsonrpc','result']);
 const result=raw.result;
 expect(Object.keys(result).sort()).toEqual(expectedDenied ? ['content','isError'] : isModern?['_meta','content','resultType']:['content']);
 expect(result.content).toHaveLength(1);
 const item=result.content[0];
 expect(Object.keys(item).sort()).toEqual(['text','type']);
 expect(item.type).toBe('text');
 let extra;
 if(expectedDenied) {
  expect(result.isError).toBe(true);
  expect(item.text).toMatch(/^TOOL_DISABLED:/);
  expect(item.text).not.toContain('ไทย');
  extra={isError:true,hasBody:false};
 } else {
  const lines=item.text.split('\n');
  const match=lines.shift()?.match(/^--- (\/[^ ]+) — lines (\d+)-(\d+) of (\d+), .+ ---$/);
  expect(match).toBeTruthy();
  expect(lines.pop()).toBe('(more lines follow — continue from line 4)');
  expect(lines).toEqual(['2\tไทย','3\t']);
  extra={virtualPath:match![1],firstLine:Number(match![2]),lastLine:Number(match![3]),
      totalLines:Number(match![4]),more:true,numberedText:lines.join('\n')};
 }
 return {jsonrpc:raw.jsonrpc,id:raw.id,topKeys:Object.keys(raw).sort(),resultKeys:Object.keys(result).sort(),
   contentType:item.type,contentKeys:Object.keys(item).sort(),...(isModern?{resultType:result.resultType,metaKeys:Object.keys(result._meta).sort()}:{}),...extra};
}
it('captures v4 handler return over in-memory requests for one fixed local file',async()=>{
 await expect(Promise.resolve().then(()=>fetch('data:text/plain,fixture-only'))).rejects.toThrow('Non-loopback fetch prohibited in native QA');
 const dir=await mkdtemp(path.join(tmpdir(),'fixed-local-read-'));
 let close: (()=>Promise<void>) | undefined;
 try {
  const workspace=path.join(dir,'owned');await mkdir(workspace,{mode:0o700});
  await writeFile(path.join(workspace,'owned.txt'),data,{mode:0o600,flag:'wx'});
  initConfigPath(dir);
  const roots=[{name:'fixture',path:workspace}];
  await saveConfig({...defaultConfig(),roots,readOnly:true,capabilities:caps});
  const handle=createMcpHandler(()=>{
    const live=getConfig();
    return buildServer({roots:live.roots,caps:live.capabilities,readOnly:live.readOnly,
      exposedCaps:caps,sessionTools:false,agentTools:false},'core');
  });
  close=()=>handle.close();
  async function one(isModern:boolean,denied:boolean) {
    const params={name:'read',arguments:{paths:[fixturePath],start_line:2,end_line:3,max_bytes:1024},
       ...(isModern?{_meta:{'io.modelcontextprotocol/protocolVersion':modern,'io.modelcontextprotocol/clientCapabilities':{}}}:{})};
    const request=new Request('http://127.0.0.1/fixture-only',{
      method:'POST',headers:{'Content-Type':'application/json','Accept':'application/json, text/event-stream',
        ...(isModern?{'MCP-Protocol-Version':modern,'Mcp-Method':'tools/call','Mcp-Name':'read'}:{})},
      body:JSON.stringify({jsonrpc:'2.0',id:fixedId,method:'tools/call',params})
    });
    const response=await handle.fetch(request);
    expect(response.status).toBe(200);
    const media=response.headers.get('content-type')!.split(';')[0];
    const body=await response.text();
    expect(Buffer.byteLength(body)).toBeLessThan(2048);
    const frames=body.split(/\r?\n/).filter(line=>line.startsWith('data:'));
    const event=body.split(/\r?\n/).filter(line=>line.startsWith('event:')).map(line=>line.slice(6).trim());
    const raw=JSON.parse(media==='text/event-stream'?frames[0]!.slice(5).trim():body);
    return {status:response.status,media,frameCount:frames.length,event, projection:project(raw,denied,isModern)};
  }
  const legacy=await one(false,false);
  const current=await one(true,false);
  await saveConfig({...getConfig(),capabilities:{...caps,read:false}});
  const revoked=await one(false,true);
  await writeFile(process.env.ORACLE_OBSERVATIONS!,JSON.stringify({dataHex:Buffer.from(data).toString('hex'),legacy,current,revoked},null,2)+'\n',{mode:0o600});
 }finally{await close?.();await rm(dir,{recursive:true,force:true})}
});
