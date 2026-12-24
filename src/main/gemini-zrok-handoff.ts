import { isZrokIssuer } from './gemini-zrok-route.js';

/** The browser handles zrok's own warning. Opening a tab is not route proof. */
export async function offerZrokBrowserHandoff(
  issuer: string, stillCurrent: () => Promise<boolean>,
  ask: (origin: string) => Promise<boolean>, open: (origin: string) => Promise<void>
): Promise<void> {
  if (!isZrokIssuer(issuer) || !await stillCurrent() || !await ask(issuer) || !await stillCurrent()) return;
  // Open just the approved origin, not a Location, form URL, proof path or credential.
  await open(issuer);
}
