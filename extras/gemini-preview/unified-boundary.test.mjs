import test from 'node:test';
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { makeServer } from './boundary.mjs';

test('one authenticated endpoint keeps legacy files and explicitly scoped desktop/job tools', async t => {
  const token = 'a'.repeat(43);
  const seen = [];
  let principal = 'pair-fixture';
  const result = name => ({content:[{type:'text',text:name}]});
  const schema = name => ({name,inputSchema:{type:'object',properties:{}}});
  const app = makeServer({
    verify: async value => value === token,
    resolvePrincipal: async value => value === token ? principal : null,
    workspaceCore: {
      listTools: async () => ['read','view_image','find','apply_patch','files_patch_v1','exec_command','write_stdin'].map(schema),
      callTool: async name => result(name)
    },
    extendedTools: {
      listTools: async () => ['observe','computer','run_project_task','job_status','job_logs','cancel_job','unlisted_exec'].map(schema),
      callTool: async (name, args, auth) => {
        seen.push([name, auth.principal]);
        if (name === 'observe') {
          if (args.revoke === true) principal = null;
          return {content:[{type:'image',mimeType:'image/png',data:'dGVzdA=='}]};
        }
        return result(name);
      }
    }
  });
  app.listen(0,'127.0.0.1');
  await once(app,'listening');
  t.after(() => new Promise(resolve => app.close(resolve)));
  const url = 'http://127.0.0.1:'+app.address().port+'/mcp';
  const rpc = async (method, params, bearer = token) => {
    const res = await fetch(url,{method:'POST',headers:{'content-type':'application/json',authorization:'Bearer '+bearer},body:JSON.stringify({jsonrpc:'2.0',id:1,method,params})});
    return {status:res.status,...await res.json()};
  };
  assert.equal((await rpc('tools/list',{},'b'.repeat(43))).status,401);
  assert.deepEqual((await rpc('tools/list')).result.tools.map(x=>x.name),['read','view_image','find','apply_patch','files_patch_v1','exec_command','write_stdin','observe','computer','run_project_task','job_status','job_logs','cancel_job']);
  assert.equal((await rpc('tools/call',{name:'find'})).result.content[0].text,'find');
  assert.equal((await rpc('tools/call',{name:'observe'})).result.content[0].type,'image');
  assert.equal((await rpc('tools/call',{name:'job_status'})).result.content[0].text,'job_status');
  assert.equal((await rpc('tools/call',{name:'unlisted_exec'})).error.code,-32602);
  assert.equal((await rpc('tools/call',{name:'observe',arguments:{revoke:true}})).result.isError,true);
  assert.equal(seen.length,3);
  assert.equal(seen[0][1],'pair-fixture');
});
