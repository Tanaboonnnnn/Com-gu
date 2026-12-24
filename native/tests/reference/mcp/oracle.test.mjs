import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { coreWire } from './wire.mjs';
import { compare } from './oracle-lib.mjs';
const fixture=JSON.parse(readFileSync(new URL('./fixture.json',import.meta.url)));
const fake=()=>Object.fromEntries(fixture.observations.map(r=>[r.id,structuredClone(r.expect)]));
test('strict comparator accepts exact synthetic projection (not runtime proof)',()=>assert.deepEqual(compare(fixture,fake()),[]));
test('missing, extra and scope-swapped observations fail',()=>{
 const d=fake();delete d['gemini.workspace.notification'];d['unknown']={};
 d['chatgpt.desktop.initialize'].path='/mcp/core/{core-secret}';
 assert.deepEqual(compare(fixture,d).sort(),['chatgpt.desktop.initialize: mismatch','gemini.workspace.notification: missing','unknown: unexpected'].sort());
});
test('provider list cannot conflate ingress with core and retain passing result',()=>{
 const d=fake();d['core.provider-kinds'].type.push('zrok2');
 assert.deepEqual(compare(fixture,d),['core.provider-kinds: mismatch']);
});
test('changed protocol, string status, unexpected property all fail',()=>{
 const d=fake();d['gemini.workspace.initialize.2025-03-26'].protocolVersion='2025-11-25';
 d['gemini.workspace.path'].status='200';d['gemini.workspace.notification'].unexpected=true;
 assert.equal(compare(fixture,d).length,3);
});
test('modern request mirrors body; legacy initialize has no modern metadata',()=>{
 const legacy=coreWire(fixture.observations[0]);const m=coreWire(fixture.observations.find(x=>x.operation==='tools/list'));
 assert.equal(legacy.body.params._meta,undefined);
 assert.equal(m.headers['MCP-Protocol-Version'],m.body.params._meta['io.modelcontextprotocol/protocolVersion']);
 assert.equal(m.headers['Mcp-Method'],m.body.method);
});

test('descriptor changed with unchanged tools/list names is not parity',()=>{
 const d=fake();d['chatgpt.core.modern-list'].descriptors.byName.read='0'.repeat(64);
 assert.deepEqual(compare(fixture,d),['chatgpt.core.modern-list: mismatch']);
});
