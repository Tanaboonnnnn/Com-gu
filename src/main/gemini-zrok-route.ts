import { z } from 'zod';
// @ts-expect-error The standalone gateway uses this same strict hosted-issuer allowlist.
import { isZrokIssuer, ZROK_COMGU_PORT } from '../../extras/gemini-preview/zrok-ingress.mjs';

export { isZrokIssuer, ZROK_COMGU_PORT };
export const zrokRouteSchema = z.object({
  issuer: z.string().max(100).refine((value): boolean => isZrokIssuer(value)),
  selectedRoot: z.string().max(32).regex(/^[a-z0-9][a-z0-9._-]*$/)
}).strict();

// Keep the saved route and IPC shape byte-compatible with older versions.
const digest = z.string().regex(/^[0-9a-f]{64}$/);
export const zrokResumeSchema = z.discriminatedUnion('active', [
  z.object({ schema: z.literal(1), active: z.literal(false) }).strict(),
  zrokRouteSchema.extend({
    schema: z.literal(1), active: z.literal(true), routeIdentity: digest, scope: digest,
    capabilities: z.number().int().min(1).max(7).refine(mask => (mask & 3) !== 0)
  }).strict()
]);
export type ZrokResume = z.infer<typeof zrokResumeSchema>;
