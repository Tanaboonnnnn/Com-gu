// Check the actual emitted module graph, including *lazy* chunks. A static entry
// audit alone can't catch a dynamic import that still ships the retired network client.
const retiredModule = /(?:^|\/)src\/main\/(?:agents|bridge|goal|runtime\/desktop-features|mcp\/(?:desktop-app-runtime|session-tool)|session\/(?:continuation|correlation|recorder|store))\.ts$/;
const retiredEndpoint = /https?:\/\/openrouter\.ai(?:\/|["'])|chrome-extension:\/\/|["']\/goal\/draft["']/i;

export function assertLeanChunk(chunk) {
  for (const id of chunk.moduleIds) {
    const source = id.replaceAll('\\', '/').split('?')[0];
    const match = source.match(retiredModule);
    if (match) throw new Error('Retired browser/Goal runtime in ' + chunk.fileName + ': ' + match[0]);
  }
  if (retiredEndpoint.test(chunk.code)) {
    throw new Error('Retired browser/Goal endpoint in ' + chunk.fileName);
  }
}

export function leanRuntimeBoundary() {
  return {
    name: 'comgu-lean-runtime-boundary',
    generateBundle(_options, bundle) {
      for (const output of Object.values(bundle)) {
        if (output.type === 'chunk') assertLeanChunk(output);
      }
    }
  };
}
