// compare consumes only sanitized projection objects, never a live URL/profile.
import {readFileSync} from 'node:fs';
import {compare} from './oracle-lib.mjs';
import {collectLocal} from './local-reference.mjs';
const f=JSON.parse(readFileSync(new URL('./fixture.json',import.meta.url)));
const [mode,a,b]=process.argv.slice(2);
if(mode==='reference-partial'&&a&&!b){
 const result=await collectLocal(a,f);
 const subset={observations:f.observations.filter(r=>r.source!=='local-core-wire')};
 const errors=compare(subset,result);
 if(errors.length){console.error(errors.join('\n'));process.exitCode=1;}else console.log(JSON.stringify(result,null,2));
}else if(mode==='compare'&&a&&!b){
 const result=compare(f,JSON.parse(readFileSync(a)));
 if(result.length){console.error(result.join('\n'));process.exitCode=1;}
 else console.log('PASS: '+f.observations.length+' selected observation projections match');
}else{console.error('usage: node oracle.mjs reference-partial <local-v4-git> | compare <sanitized-observations.json>');process.exitCode=2;}
