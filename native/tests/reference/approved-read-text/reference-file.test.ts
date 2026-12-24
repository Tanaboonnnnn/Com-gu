// Execute the v4 local regular-file backend on explicitly owned fixture bytes.
// No MCP tool, socket, installed profile, subprocess backend or external service.
import {it,expect} from 'vitest';
import {readFile,writeFile,mkdir,mkdtemp,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import path from 'node:path';
import {resolvePath} from '../src/main/sandbox.js';
import {readTextFile} from '../src/main/codex/read-backend.js';
import {DEFAULT_READ_BYTES,MAX_READ_BYTES} from '../src/main/fsops.js';
type Vector={label:string;relative:string;requested:string;bytesHex:string};
it('collects exact bounded v4 UTF-8 backend projections',async()=>{
 await expect(Promise.resolve().then(()=>fetch('data:text/plain,fixture-only'))).rejects.toThrow('Non-loopback fetch prohibited in native QA');
 const root=await mkdtemp(path.join(tmpdir(),'v4-file-fixture-'));
 try{
  const cases:Vector[]=JSON.parse(await readFile(new URL('./fixture-bytes.json',import.meta.url),'utf8'));
  const found=[];
  for(const v of cases){
   const real=path.join(root,v.relative);
   await mkdir(path.dirname(real),{recursive:true});
   await writeFile(real,Buffer.from(v.bytesHex,'hex'),{flag:'wx',mode:0o600});
   const res=await resolvePath([{name:'fixture',path:root}],v.requested);
   const read=await readTextFile(res.real);
   expect(read.truncated).toBe(false);expect(read.hasMore).toBe(false);
   found.push({label:v.label,virtualPath:res.virtual,dataHex:Buffer.from(read.text).toString('hex'),
      fileBytes:read.fileBytes,chargedTextBytes:read.bytesReturned,firstLine:read.firstLine,lastLine:read.lastLine,totalLines:read.totalLines});
  }
  await writeFile(process.env.ORACLE_OBSERVATIONS!,JSON.stringify({defaultMaxBytes:DEFAULT_READ_BYTES,maxBytes:MAX_READ_BYTES,found},null,2)+'\n',{mode:0o600});
 }finally{await rm(root,{recursive:true,force:true})}
});
