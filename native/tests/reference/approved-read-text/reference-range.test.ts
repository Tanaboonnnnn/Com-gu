// Pinned v4 backend I/O against fixture bytes, never a native user path or MCP server.
import { it, expect } from 'vitest';
import { mkdtemp, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { resolvePath } from '../src/main/sandbox.js';
import { readTextFile } from '../src/main/codex/read-backend.js';

const unicode = '\ufeffหัว\r\n\r\n中\t😀\r\nthird\r';
const english = Array.from({length:200},(_, i)=>'line '+(i+1)).join('\n')+'\n';
const cases = [
  ['inclusive-v4-5-through-7', english, 5, 7, undefined, 'EXACT'],
  ['end-is-eof', english, 199, 200, undefined, 'EXACT'],
  ['start-only', english, 198, undefined, undefined, 'EXACT'],
  ['end-only', english, undefined, 2, undefined, 'EXACT'],
  ['past-eof', english, 500, 510, undefined, 'EXACT'],
  ['utf8-bom-crlf-blank', unicode, 2, 3, undefined, 'EXACT'],
  ['utf8-whole-selected-first', unicode, 1, 1, undefined, 'EXACT'],
  ['trailing-cr-no-lf', unicode, 4, undefined, undefined, 'EXACT'],
  ['single-selected-blank', '\nsecond\n', 1, 1, undefined, 'EXACT'],
  ['empty-file-past-eof', '', 2, 3, undefined, 'EXACT'],
  ['selected-leading-embedded-bom', 'x\n\ufeffช\ny\n', 2, 2, undefined, 'EXACT'],
  ['inverted', 'a\nb\nc', 3, 2, undefined, 'INVERTED'],
  ['v4-streams-past-native-request-cap', 'a\nsecond-longer\n', 1, 1, 4, 'NATIVE_LIMIT'],
  ['v4-first-numbered-line-may-overrun', 'x\n', 1, 1, 2, 'NATIVE_LIMIT'],
  ['v4-budget-truncates-numbered-lines', '\n'.repeat(12), 1, 12, 12, 'NATIVE_LIMIT'],
] as const;

it('observes owned v4 ranges with fetch guard active', async () => {
  await expect(Promise.resolve().then(()=>fetch('data:text/plain,fixture-only'))).rejects.toThrow('Non-loopback fetch prohibited in native QA');
  const root = await mkdtemp(path.join(tmpdir(), 'v4-read-range-'));
  try {
    const observed = [];
    for (const [caseName, input, startLine, endLine, maxBytes, disposition] of cases) {
      const relative = caseName + '.txt';
      const requested = '/FIXTURE/' + relative;
      await writeFile(path.join(root, relative), input, {flag:'wx',mode:0o600});
      const resolved = await resolvePath([{name:'fixture',path:root}], requested);
      const request = {startLine:startLine ?? null, endLine:endLine ?? null, maxBytes:maxBytes ?? null};
      const caseInfo = {caseName, relative, requested, request, inputHex: Buffer.from(input).toString('hex'), disposition};
      if (disposition === 'INVERTED') {
        await expect(readTextFile(resolved.real,{startLine,endLine,maxBytes})).rejects.toThrow('endLine must be greater than or equal to startLine');
        observed.push({...caseInfo, error:'INVERTED'});
        continue;
      }
      const read = await readTextFile(resolved.real,{startLine,endLine,maxBytes});
      observed.push({...caseInfo, result:{virtualPath:resolved.virtual, textHex:Buffer.from(read.text).toString('hex'),
        fileBytes:read.fileBytes, chargedBytes:read.bytesReturned, firstLine:read.firstLine, lastLine:read.lastLine,
        totalLines:read.totalLines, hasMore:read.hasMore, truncated:read.truncated}});
    }
    await writeFile(process.env.ORACLE_OBSERVATIONS!,JSON.stringify(observed,null,2)+'\n',{mode:0o600});
  } finally {
    await rm(root,{recursive:true,force:true});
  }
});
