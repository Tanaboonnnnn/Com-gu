import { isGeminiIssuer, PairingDenied } from './pairing.mjs';

// The desktop owns this candidate descriptor. Do not construct it from IPC or
// MCP input: its pairing object belongs to the separately scoped candidate.
export async function prepareDesktopPairing(candidate, options = {}) {
  const fail = () => new Error('GEMINI_CANDIDATE_NOT_READY');
  const issuer = candidate?.issuer;
  const workspaceLabel = candidate?.workspaceLabel;
  if (!isGeminiIssuer(issuer) ||
      typeof workspaceLabel !== 'string' || !workspaceLabel.trim() ||
      typeof candidate.loopbackReady !== 'function' || typeof candidate.pairing?.arm !== 'function') {
    throw fail();
  }
  const ready = await Promise.resolve().then(() => candidate.loopbackReady()).catch(() => false);
  if (ready !== true) throw fail();
  const add = options?.add === true;
  if (!add && await candidate.pairing.canResume?.()) {
    return { mcpUrl: issuer + '/mcp', workspaceLabel, reused: true };
  }
  try {
    const { pin, client, secret } = await candidate.pairing.arm({ manual: true, ...(add ? { add: true } : {}) });
    return { mcpUrl: issuer + '/mcp', workspaceLabel, pin, clientId: client, clientSecret: secret };
  } catch (error) {
    if (error instanceof PairingDenied && error.reason === 'pairingLimit') throw new Error('GEMINI_PAIRING_LIMIT');
    throw error;
  }
}
