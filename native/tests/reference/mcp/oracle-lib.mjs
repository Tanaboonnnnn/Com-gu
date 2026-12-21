import { isDeepStrictEqual } from 'node:util';
export function compare(fixture,capture) {
 if(!capture||typeof capture!=='object'||Array.isArray(capture)) throw TypeError('expected observation object');
 const rows=fixture.observations, ids=new Set(rows.map(r=>r.id));
 if(ids.size!==rows.length)throw Error('duplicate fixture id');
 const problems=[];
 for(const r of rows) {
   if(!Object.hasOwn(capture,r.id))problems.push(r.id+': missing');
   else if(!isDeepStrictEqual(r.expect,capture[r.id]))problems.push(r.id+': mismatch');
 }
 for(const id of Object.keys(capture))if(!ids.has(id))problems.push(id+': unexpected');
 return problems;
}
