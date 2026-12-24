import { promises as fs } from 'node:fs';
import { expect, it } from 'vitest';

it('provides a separate Gemini setup card gated by platform, with pairing initially disabled', async () => {
  const [html, renderer, preload, ipc] = await Promise.all([
    'src/renderer/index.html', 'src/renderer/main.ts', 'src/preload/index.ts', 'src/main/ipc.ts'
  ].map(file => fs.readFile(file, 'utf8')));
  expect(html).toMatch(/id="geminiCandidateSetup"[^>]*hidden/);
  expect(html).toMatch(/id="geminiPair"[^>]*disabled/);
  expect(html).toContain('id="geminiCheck"');
  expect(renderer).toContain('api.getGeminiCandidateSetup()');
  expect(renderer).toContain('api.beginGeminiCandidateSetup()');
  expect(preload).toContain("'gemini-candidate:begin'");
  expect(ipc).toContain("handle('gemini-candidate:begin'");
});

it('reuses the connector copy row, keeps private fields masked and clears the credential rows', async () => {
  const [html, renderer] = await Promise.all([
    fs.readFile('src/renderer/index.html', 'utf8'), fs.readFile('src/renderer/main.ts', 'utf8')
  ]);
  expect(html).toMatch(/class="connector[^"]*" id="geminiCandidateDetails"/);
  expect(html).toContain('id="geminiCopyFields"');
  expect(renderer).toContain('copyRow(');
  expect(renderer).toContain("input.type = options.privateValue ? 'password' : 'text'");
  expect(renderer).toContain("privateValue: id === 'geminiClientSecret' || id === 'geminiPin'");
  expect(renderer).toContain("$('geminiCopyFields').replaceChildren()");
});
