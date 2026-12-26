import test from 'node:test';
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { makeServer } from './boundary.mjs';

test('Gemini workspace exposes only verified tools even if its provider offers more', async t => {
  const token = 'a'.repeat(43);
  const invoked = [];
  const tools = ['read','find','files_patch_v1','apply_patch','view_image','exec_command','write_stdin','computer','session','agents'];
  const allowed = ['read','find','files_patch_v1','apply_patch','view_image','exec_command','write_stdin'];
  const denied = ['computer','session','agents'];
  const server = makeServer({
    verify: async value => value === token,
    workspaceCore: {
      listTools: async () => tools.map(name => ({ name, inputSchema:{ type:'object' } })),
      callTool: async name => { invoked.push(name); return {content:[{type:'text',text:name}]}; }
    },
    workspaceGrant: {allowedTools:async () => tools, requireTool:async () => {}},
    workspaceTerminal: {run:async () => {throw Error('Unexpected command');}},
    imageWidgetPreview: true
  });
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  t.after(() => {server.closeAllConnections();server.close();});
  const rpc = (method, params, auth = token) => fetch('http://127.0.0.1:'+server.address().port+'/mcp', {
    method:'POST', headers:{'content-type':'application/json',...(auth?{authorization:'Bearer '+auth}:{})},
    body:JSON.stringify({jsonrpc:'2.0',id:1,method,params})
  });
  assert.equal((await rpc('tools/list',{},'')).status,401);
  assert.equal((await rpc('tools/list',{},'b'.repeat(43))).status,401);
  const listed=(await (await rpc('tools/list',{})).json()).result.tools;
  assert.deepEqual(listed.map(item=>item.name),allowed);
  for(const name of denied){
    assert.equal((await (await rpc('tools/call',{name,arguments:{}})).json()).error.code,-32602);
  }
  for(const name of allowed){
    assert.equal((await (await rpc('tools/call',{name})).json()).result.content[0].text,name);
  }
  assert.deepEqual(invoked,allowed);
});
