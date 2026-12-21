# Existing connection settings: v4.1.7 compatibility evidence

Reference: [v4.1.7 source at 11bcbf2](https://github.com/Tanaboonnnnn/Com-gu/tree/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6).
This is source-backed developer evidence, not an importer, credential reader,
router, probe, public schema change, new release gate, or rollout approval.

| Surface | v4.1.7 source behavior to preserve | v5 verification boundary |
| --- | --- | --- |
| OpenAI / ChatGPT Core and Desktop | One loopback listener keeps separate `/mcp/core/<saved-route-credential>` and `/mcp/desktop/<saved-route-credential>` endpoints and credential-scoped resource metadata. OpenAI's adapter uses the configured Core tunnel ID and an independent optional standalone Desktop ID. Linux may explicitly keep enabled Desktop tools on Core, subject to platform and actual grants. Whole-origin Cloudflared/manual routing is distinct from a per-ID Secure Tunnel. | Local path admission/envelope and isolated fixtures are not a connector. Offline config evidence reports finite stored preferences and ID grammar; no URL generation, credential reopen, tunnel or published mapping proved. |
| Dotmai | Existing compatibility target. No separate shipped v4 Dotmai provider/path was verified; do not invent a new surface name or silently change the existing endpoint to get a green test. | A Core contract fixture is not a Dotmai live account or migration result. |
| Gemini on Tailscale | Local route state is separate from Core's `tunnel.kind`. Recognize the canonical shared HTTPS `/comgu` issuer with scoped resource/server metadata, and distinguish existing dedicated HTTPS ports 8443/10000 and legacy bare 443. Preserve exact issuer, paired workspace and admitted route; a saved URL is not Funnel ownership, and private Serve is not public Funnel. | Existing reference issuer/mapping classification and inert migration labels are source/model evidence only. Same public URL, live listener, ACL/policy, paired scope, and provider operation are not proved. |
| Gemini on zrok2 | Separate hosted reserved-origin contract under `.shares.zrok.io`, fixed loopback port, separate route and resume files, explicit stopped intent. Previously active intent depends on current route-file identity, retained matching pair and current owner verification. Do not translate stopped, copied or stale route evidence into startup consent. | Reference classification and inherited inert labels do not perform route proof, resume, authorization, secret copying or launch. Reservation, continuity, proof and actual pairing are not verified. |

Code evidence:
- [Core MCP server and credentials](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/server.ts#L275-L295),
  [credential file behavior](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/credential.ts#L10-L34),
  [OpenAI and shared Core placement](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/connection.ts#L58-L66),
  [separate Desktop publication](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/connection.ts#L441-L471),
  [v4 configured ID pattern](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/tunnel/index.ts#L56-L58).
- [Tailscale issuer types](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/gemini-route.ts#L10-L32),
  [Gemini projected OAuth metadata](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/extras/gemini-preview/gateway.mjs#L34-L57),
  [separate stored route paths](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/gemini-setup.ts#L143-L149),
  [zrok2 resume evidence schema](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/gemini-zrok-route.ts#L5-L20),
  [v5 test-only provider classification](../../native/tests/reference/mcp/provider-classification/src/lib.rs).

## What the offline assessment adds

Before this slice the migration crate verified the `tunnel` envelope but
discarded provider, Core/Desktop ID shape, and the Linux co-location
preference. `Projection.stored_transport` now returns only enums and an
optional boolean: exact stored provider, missing/shape-matching/other
text per ID, same/distinct only for two syntactically valid stored IDs, and
omitted/false/true Linux preference. No trimming, rewrite, setting
normalization, grant inference, or provider selection is performed.
OpenAI IDs in a Cloudflared or manual profile stay inert; an equal pair is
a diagnostic for review, not a merged connector or a revoked one.
`PatternMatches` only compares the grammar, never the provider allocation.
No raw ID, credential, issuer, URL, executable path, or validation detail
is returned or logged. Config acceptance and limits remain unchanged.

Do not mistake byte preservation for connector continuity:
same-account validated endpoint credentials and provider reservation are
distinct requirements. A missing/unreadable credential on an existing
profile is a recovery condition, not permission to take the fresh-signup
path, mint a credential or generate a new issuer. Respect explicit Stop,
selected-root/capability boundaries, and provider-specific reauthorization.
The raw legacy profiles are untouched; no connection settings have been
persisted or activated by this slice.

## Existing Core/Desktop identity handoff

The v4.1.7 [credential writer and reader][route-record] create one
`mcp-credentials.json` record with independent Core and Desktop values;
`config.json` transport hints are not this record. The
[actual endpoint code][route-start] obtains the persisted pair before
forming the two MCP paths. The nearby comment about regenerating tokens
is stale for this code; it does not describe replacement of the pair.

The v5 migration crate now accepts an already authorized, current
read-only observation of that existing record from a future trusted
same-account selector. It does not find or open any file, collect a
secret, or decide that a profile is new. It accepts a bounded UTF-8
object in the shape written by v4 with exactly two distinct valid literal
values. Duplicate, unknown or malformed data and unsupported edited
shapes are recovery cases, not rewritten. Missing and unavailable
existing records are both recovery cases, not an invitation to enroll.
The only successful result is the existing redacted route matcher.
Accepted fields borrow from the supplied bytes. The JSON reader can
use temporary scratch to decode an escape before refusing a value it
cannot borrow; this is not a no-copy or memory-erasure guarantee.
Failure returns fixed labels, never raw values or parser text.

Synthetic fixtures verify that the same original Core and Desktop
values match their own MCP and protected resource metadata paths,
and do not cross. The selector, installed-profile migration, real
credential access and provider transport are unimplemented here.
This does not reopen the OpenAI tunnel key or Gemini pairing, validate
a reservation, derive or confirm a stable public URL, or verify a login.

[route-record]: https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/credential.ts#L9-L34
[route-start]: https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/server.ts#L280-L295
