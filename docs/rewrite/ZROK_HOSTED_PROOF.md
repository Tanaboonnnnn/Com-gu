# Hosted zrok2 proof boundary (v5 native)

Reference: v4.1.7, commit `11bcbf23d30b2332483e78bbcd29b3be6cebdbb6`.
The exact legacy sources are `src/main/gemini-zrok-proof.ts`,
`src/main/gemini-setup.ts` (owner consent, route file and resume lifecycle),
`src/main/index.ts` (consent disclosure), and
`extras/gemini-preview/zrok-ingress.mjs` (listener gate).

## What v4 actually supported

The owner already controls the reserved HTTPS name under `.shares.zrok.io`
and independently configures the zrok share to the ComGu OAuth listener on
loopback port 43829. ComGu did not manage the hosted account, reserve the
name, launch the share, or change the provider's configuration. The v5
`ZrokApiClient` reserve/share/stop/release interface is a loopback mock
contract, not a verified hosted zrok management API.

The proof is an anonymous, one-time GET to the selected exact issuer, only
after local owner consent. It must reach the current listener and return its
fresh challenge. It does not itself authorize Gemini, verify browser access,
or guarantee that another client can navigate the share. OAuth pairing,
permission and workspace grant checks are separate and remain required.

## Native candidate

`comgu_tunnel::verify_zrok_proof_hosted` uses the workspace's existing pinned
ureq 3.6.0, Rustls 0.23.49 (ring 0.17.14) and WebPKI roots 1.0.12, without
additional lockfile packages. No proxy, redirect, auth header, cookie,
decompression or provider-management request. Every OS DNS result is
validated against the v4 public-address policy before dialing a single
pinned IP, preserving original DNS host for Host, SNI and certificate
verification. DNS and request have a five-second total budget, one bounded
DNS worker, bounded headers and body, exact plaintext challenge and explicit
refusals for warning/interstitial/access/TLS errors.

`RunningGateway::zrok_verify_hosted` is a trusted owner-only operation on
the fixed zrok listener. It generates the challenge, requires independently
observed service of that exact challenge (no query, auth, cookie or origin),
checks current route and immutable workspace authority before completion,
and retains the same monotonic owner check at ingress. Failed/canceled and
stale attempts cannot consume a replacement or open OAuth routes; a legacy
local-test completion cannot complete an active hosted attempt.

Source dependency license metadata: ureq MIT/Apache-2.0, Rustls
Apache-2.0/ISC/MIT, ring Apache-2.0 AND ISC, WebPKI roots CDLA-Permissive-2.0.
These already exist in the workspace updater lock, not an added provider or
paid API. Distribution notices still follow the workspace's existing
dependency-review process.

## Still NOT_RUN / not a completed product route

No real zrok account, public route, external DNS/TLS request, credentials,
or real Gemini pairing was used in this change. Linux tests exercise policy,
response classification and synthetic local challenge service/revocation;
native Windows runtime is still NOT_RUN, and no live provider interoperability
is claimed.

The native desktop/owner control must still implement the consent and
configuration workflow: separately select exact user-owned reserved issuer
and approved workspace, bind route incarnation and current capability scope
to a monotonic owner check, start the gated listener on port 43829, call the
owner-only verifier, and only on successful current proof publish/persist
the authorized route and scoped resume intent. Restart is allowed only if the
exact retained pairing and scope plus saved active intent are current; it
must perform a new proof. Explicit Stop must persist stopped intent and
close the listener. Route-file presence, a generic enabled flag, a mock
reserve/share success, an ephemeral gateway port, and copied legacy state
are not sufficient authority. A provider interstitial remains an explicit
refusal; any user-operated browser handoff is separate from verification.

The existing loopback mock lifecycle should not be presented as a verified
public route. Do not point its mock management API at a hosted URL or expose
raw Gemini paths as a fallback.
