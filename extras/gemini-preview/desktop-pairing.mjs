// The desktop owns this candidate descriptor. Do not construct it from IPC or
// MCP input: its pairing object belongs to the separately scoped candidate.
export async function prepareDesktopPairing(candidate) {
  const fail = () => new Error('GEMINI_CANDIDATE_NOT_READY');
  let issuer;
  try {
    issuer = new URL(candidate?.issuer);
  } catch {
    throw fail();
  }
  const workspaceLabel = candidate?.workspaceLabel;
  if (issuer.protocol !== 'https:' || issuer.origin !== candidate.issuer ||
      typeof workspaceLabel !== 'string' || !workspaceLabel.trim() ||
      typeof candidate.loopbackReady !== 'function' || typeof candidate.pairing?.arm !== 'function') {
    throw fail();
  }
  const ready = await Promise.resolve().then(() => candidate.loopbackReady()).catch(() => false);
  if (ready !== true) throw fail();
  if (await candidate.pairing.canResume?.()) {
    return { mcpUrl: issuer.origin + '/mcp', workspaceLabel, reused: true };
  }
  const { pin, client, secret } = await candidate.pairing.arm({ manual: true });
  return { mcpUrl: issuer.origin + '/mcp', workspaceLabel, pin, clientId: client, clientSecret: secret };
}
