# Hosted zrok owner lifecycle candidate

The preceding hosted verifier is now callable from the trusted in-process
Linux/Ubuntu and qualified ordinary-user Windows Core owner. Native desktop confirmation must identify the exact
existing user-owned Reserved Name and the selected already approved Gemini
folder, acknowledging public HTTPS sign-in. The owner handle is not a local
control-token RPC, an MCP tool, a provider account manager or a raw Gemini
route. Reading state never initiates a request. Only a previously proved native-confirmed persistent connection can be reproved automatically.

The candidate requires at least one explicitly Gemini-enabled workspace, a current
immutable read/find grant, and an actual exclusive profile lease. Choose one primary workspace if several are enabled. Native confirmation lists **all** Gemini-enabled aliases and existing modes; the primary is not a claim that only one folder is reachable. GPT-only folders are never added. Changing any bound folder/permission invalidates old consent and credentials without widening them. It refuses
if an active/selected legacy gateway or zrok fixture is configured, if any
MCP-approved folder overlaps the private profile, or if storage is unsafe.
The Linux owner state resides in the fixed `gemini-zrok-native` child of the
held profile directory: no-follow descriptor admission, exact current
user/mode 0700, fixed record opens relative to that held directory, mode 0600
single-link regular records, exclusive fresh stages and bounded reads.
Windows admits only the actual committed installed-profile holder, with
ordinary primary-token subject and exact protected local NTFS profile
identity. It uses four closed records directly under that held profile:
`zrok-native-pairing.json`, `zrok-native-route.json`,
`zrok-native-resume.json`, and `zrok-native-log.jsonl`. Every operation
pins the existing owner, compares the observed profile ID and checks the
actual record owner, private ACL, normalized name, bounded size, and
single-link regular-file identity. A shared gate for that same physical
profile serializes all record operations and log rotation. Fresh private
stages use exact TokenUser and the original restrictive DACL; a successful
replacement is flushed and read back via the same handle. Only a definite
synchronous refusal permits cleanup of the verified original stage. The
actual held NTFS ancestor identities of approved roots must be disjoint
from the protected appdata owner; an unqualified root refuses the route.
Neither platform reuses or changes the legacy gateway directory or ACLs.

The listener binds the actual fixed 43829 loopback port. During HTTPS route
verification only the one-shot anonymous challenge is available. Even a
successful local challenge and HTTPS proof cannot publish OAuth until the
specific route and scope-bound active intent have been atomically written,
read back, synced, and rechecked. Route/intent-file identity, owner lease,
workspace grant and native owner consent remain live for the listener.
Only current verified routes can display the exact MCP URL and issue a
one-shot local OAuth manual client ID/secret/PIN via an explicit native
dialog; these values are not exposed through polled status, logs, MCP or
the control token protocol.

Stop closes the publication gate first, persists and verifies the stopped
intent and closes only the ComGu-owned listener. It does not stop, release
or modify the user's external share. Quit closes the same listener and
revokes stale owner handle clones but preserves an existing active intent.
**Restart behavior (5.0.3 candidate).** Without the optional native-confirmed
“verify on startup” preference, old or new one-time approvals are inert on
restart. If the owner enables it, an active schema-2 intent with explicit
`verifyOnStartup: true` is committed only after successful proof. On a
subsequent start the owner proves the reserved name again after checking
the held private profile, issuer, route-file identity, primary, immutable
all-folder grant, capabilities and exact active consent. **Startup does not
rewrite the intent or rotate pairing credentials.** The listener serves only
the anonymous challenge until proof and revalidation finish. A transient
network/upstream failure pauses with cancellable backoff (2s, 10s, 30s, 2m,
10m, 30m), then at most hourly, with up to 30 days of retry delays per Core launch.
The delay budget does not change a token’s own expiry. This is
not an uptime guarantee. Wrong-target, TLS, redirect, security and consent
failures stay closed without retries. Stop or Quit wakes a sleeping worker.
For an already verified local listener, temporary unavailability of the
external share does not itself invalidate its route or pairing.
Normal access expiry is handled by the existing refresh verifier; revoked
or actually expired refresh credentials require owner action. No paid API
or account/share management is involved.

Stop suppresses the next startup and writes a stopped record. When the
active intent carried explicit `verifyOnStartup: true`, Stop retains that
consent together with the exact bound route, scope and capabilities in a
stopped schema-2 record (`active: false`); it never starts a route by itself,
and a later explicit Verify for the same route/scope/capabilities reuses the
preference after native confirmation. A one-shot schema-1 intent stops as a
plain stopped schema-1 record and never gains consent. To turn the preference
off on an already proven route, Verify with the startup choice unchecked.
An older 5.0.2 binary refuses schema-2 intent rather than guessing its
meaning: Stop on 5.0.3 before downgrading. Never delete profile or pairing
state to fix a connection. Changing the saved issuer/root remains a distinct
owner decision and is not silently authorized or overwritten.

## Verification and platform limits

The owner workflow is tested entirely with a synthetic local 43829
listener/challenge; the real hosted transport never contacts a provider
during tests. Tests include failed proof/no active intent, exact challenge
service before intent commit with OAuth still closed, successful persistence,
native pairing artifact creation, Stop, stale handle, same-route restart
without automatic publication, different route refusal, and private
directory/file symlink/hardlink/mode refusal without changing the target.
Independent live zrok, Google accounts and real desktop interactions remain
NOT_RUN.

The Windows owner uses the same explicit approval, fixed-loopback proof,
closed-publication commit and live immutable grant as Linux, via typed
owner storage operations. An unqualified/elevated/noninteractive Windows
profile or unsafe private records remain unavailable. There is no generic
path, chmod/icacls, marker, old-file adoption, or raw Gemini token fallback.
A synthetic typed gateway backend exercises the actual fixed 43829
listener, failed intent commit, pre-publication OAuth refusal, same-route
restart/reproof with expired access, durable complete refresh verifier,
refresh rotation and authenticated list/call without a new PIN, and stale,
wrong or expired refresh refusal and Stop without touching generic files. Disposable native NTFS
fixtures separately exercise the four fixed records, exact conditional
readback, pairing verifier bytes preserved through reopen and rotation,
refusal of hardlinks, shared-handle rename refusal cleanup, and
inherited/protected private ACL verification. Native Windows compile and
fixture execution require the existing hosted Windows CI; the complete
ordinary-user desktop approval workflow and live hosted-provider pairing
remain NOT_RUN unless independently exercised on a suitable fixture.
