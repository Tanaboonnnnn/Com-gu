import {test} from 'node:test';
import assert from 'node:assert/strict';
import { once } from 'node:events';

test('default route fails closed and the authenticated surface is read-only',async(t)=>{
  const {makeServer}=await import('./boundary.mjs');
  const calls=[];
  const valid='f'.repeat(43);
  const s=makeServer({verify:async x=>x===valid,readFixture:async()=>{calls.push('read');return 'ComGu fixture 715b';}});
  s.listen(0,'127.0.0.1');
  t.after(()=>s.close());
  await once(s,'listening');
  const base='http://127.0.0.1:'+s.address().port;
  async function rpc(method,params={},auth,endpoint='/mcp'){
    return fetch(base+endpoint,{method:'POST',headers:{'content-type':'application/json',...(auth?{authorization:'Bearer '+auth}:{})},body:JSON.stringify({jsonrpc:'2.0',id:7,method,params})});
  }
  assert.equal((await rpc('initialize')).status,401);
  assert.equal((await rpc('tools/list',{},'wrong')).status,401);
  assert.equal((await rpc('tools/list',{},valid,'/mcp/desktop')).status,404);
  const pathToken=await fetch(base+'/mcp?token='+valid,{method:'POST',body:'{}'});
  assert.equal(pathToken.status,404);
  for (const name of ['exec_command','computer','apply_patch']){
    assert.equal((await (await rpc('tools/call',{name,arguments:{}},valid)).json()).error.code,-32602);
  }
  assert.equal((await (await rpc('tools/call',{name:'read_fixture',arguments:{path:'C:/Users'}},valid)).json()).error.code,-32602);
  assert.equal(calls.length,0);
  assert.equal((await (await rpc('initialize',{protocolVersion:'2025-06-18'},valid)).json()).result.protocolVersion,'2025-06-18');
  const list=await (await rpc('tools/list',{},valid)).json();
  assert.deepEqual(list.result.tools.map(x=>x.name),['read_fixture']);
  assert.equal(list.result.tools[0].annotations.readOnlyHint,true);
  assert.equal((await (await rpc('tools/call',{name:'read_fixture',arguments:{}},valid)).json()).result.content[0].text,'ComGu fixture 715b');
  assert.equal(calls.length,1);
});
