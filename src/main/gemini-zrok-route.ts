import { z } from 'zod';
// @ts-expect-error The standalone gateway uses this same strict hosted-issuer allowlist.
import { isZrokIssuer, ZROK_COMGU_PORT } from '../../extras/gemini-preview/zrok-ingress.mjs';

export { isZrokIssuer, ZROK_COMGU_PORT };
export const zrokRouteSchema = z.object({
  issuer: z.string().max(100).refine((value): boolean => isZrokIssuer(value)),
  selectedRoot: z.string().max(32).regex(/^[a-z0-9][a-z0-9._-]*$/)
}).strict();
