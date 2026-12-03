import {test} from 'node:test';
import assert from 'node:assert/strict';
import {once} from 'node:events';
import {createServer} from 'node:http';

test('Core handshake is reused and a failed mutation is never automatically replayed',async t=>{
 const {createLocalSession}=await import('./local-session.mjs');
 let discoveries=0, initialized=0, notified=0, toolCalls=0, fail=false;
 const server=createServer(async(req,res)=>{
  const chunks=[];for await(const c of req)chunks.push(c);
  const q=JSON.parse(Buffer.concat(chunks));
  if(q.method==='initialize'){initialized++;res.writeHead(200,{'content-type':'application/json','mcp-session-id':'session-'+initialized});return res.end(JSON.stringify({jsonrpc:'2.0',id:q.id,result:{protocolVersion:'2025-06-18'}}));}
  assert.equal(req.headers['mcp-session-id'],'session-'+initialized);
  if(q.method==='notifications/initialized'){notified++;res.writeHead(202);return res.end();}
  if(q.method==='tools/call')toolCalls++;
  if(fail){res.writeHead(404);return res.end();}
  res.writeHead(200,{'content-type':'application/json'});return res.end(JSON.stringify({jsonrpc:'2.0',id:q.id,result:q.method==='tools/list'?{tools:[{name:'read'}]}:{content:[]}}));
 });
 server.listen(0,'127.0.0.1');await once(server,'listening');t.after(()=>server.close());
 const c=createLocalSession({resolveEndpoint:async()=>{discoveries++;return 'http://127.0.0.1:'+server.address().port+'/mcp/core/'+'a'.repeat(43);}});
 assert.deepEqual(await c.listTools(),[{name:'read'}]);
 await Promise.all([c.callTool('read',{}),c.callTool('read',{})]);
 assert.deepEqual([discoveries,initialized,notified,toolCalls],[1,1,1,2]);
 fail=true; await assert.rejects(c.callTool('apply_patch',{}));
 assert.deepEqual([discoveries,initialized,notified,toolCalls],[1,1,1,3]);
 fail=false;await c.callTool('read',{});
 assert.deepEqual([discoveries,initialized,notified,toolCalls],[2,2,2,4]);
});
