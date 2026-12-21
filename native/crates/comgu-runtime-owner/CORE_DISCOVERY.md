# Owner-scoped local Core discovery

This is an opt-in **internal Rust library** seam at development baseline
[ae8a6e1](https://github.com/Tanaboonnnnn/Com-gu/commit/ae8a6e1f4ebbc30e462f53575bbab1a2bdd5c6cc).
It does not replace or start an MCP endpoint, and should not be wired to
any endpoint as an admission mechanism. Neither installed v5 usability nor
live v4/v5 parity is implied.

## What is now composed

```text
Explicit trusted owner inputs:
    already held ProfileLease + capacity + effective read-only catalog projection
    (no path selection, stored-profile parser, or authority derivation here)
                        │
              opt-in CoreDiscoveryHost
   already shaped initialize/tools/list ──→ pinned envelope negotiator
                        │ only the selected typed operation
            same bounded mailbox as status, no caller strings
                        │
            existing leased runtime worker
                        ├─ Health
                        └─ Core ExposureCache → version / ordered name observation
                        │
       consuming shutdown → bounded drain → join → release lease
```

- The normal `StatusHost::start` remains status-only, with no discovery cache.
  The opt-in wrapper creates one existing worker/lease, not another service.
  Health and discovery share the existing mailbox and receipt-credit bound.
  There is no arbitrary runnable command, closure, paths, provider, socket,
  GUI, or storage operation in the worker. IDs and raw negotiation inputs
  never cross the worker channel; the caller keeps its bounded, borrowed ID.
- The catalog is fixed for the opt-in owner's lifetime. It can carry only
  the prevalidated owner's browse/read/metadata/search **projection**, not a
  grant. A client cannot supply those bits in a request. No command, write,
  Desktop or clipboard bit is representable. Metadata-only can advertise the
  name `read` **without** implying authority to read bytes, as in the legacy
  Core inventory. These are ordered names only, not schemas or runnable tools.
- The private worker owns the actual existing exposure cache. A successful
  initialize also creates the first scope build. Protocol rejection, all
  excluded methods and notification kinds do not enter the queue or change
  it. This is the selected successful v4 construction behavior only, not
  evidence about whether v4 instantiates a factory on every rejected case.
  No new wire method, response framing, permissions, or authentication is added.
- Shutdown consumes the opt-in host. Work accepted before cutoff can produce
  historical observations while draining and cannot admit anything further.
  The existing lease stays held until join. A fresh owner creates a fresh
  cache even using the same profile lease identity. A production listener
  whose lifetime is shorter than the owner must create its own fresh cache
  or explicitly bind admission and cache lifecycle to the same current
  endpoint generation; it must not carry this cache through reconnect or
  revocation just because the owner lease stayed held.

## Reference and exact proof

Reference source: v4.1.7
[`server.ts` listener-scoped cache and factory](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/server.ts#L297-L351)
and [Core-only default registration](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/tools.ts#L24-L51).
The existing [envelope vectors](../comgu-mcp-envelope/README.md) attest the
selected legacy fallback/modern headers and error classes. Existing
[discovery/cache notes](../comgu-mcp-discovery/README.md) and frozen
[wire capture](../../tests/reference/mcp/readonly-composition/pinned-wire.json)
attest the selected Core ordered names `read`, `view_image`, `find`.
The capture is comparison evidence, not a runtime input. The implementation
reuses both in-tree crates without copying response JSON or issuing
network requests. The two crate edges are local/zero-transitive; no registry
package or checksum changed across the five affected lockfiles.

**PASS, Linux x64, Rust 1.100.1:** RED behavior check 3 narrowly targeted
failures against the unwired API while 4 preexisting lease tests passed;
then explicit private-owner test **7/7** (all three new + four old). The
three new tests exercise real existing Linux leases with synthetic effective
catalog values, legacy initialize/list and modern list projection, ordinary
header-mismatch rejection without borrowing queue capacity, no queue for
the outside method case, two-way mixed health/discovery backpressure,
drained receipts with retained lease, and fresh-owner catalog reset at
the same fixture profile. A compile-fail doctest covers submission after the
consuming cutoff. Ordinary `cargo test --locked --workspace` with no fixture
anchor: **129 PASS / 0 FAIL / 12 visibly ignored**; all 3 new real-lease
cases are opt-in. Workspace fmt and strict Clippy passed. Each of the four
standalone lock consumers passed locked all-targets **cargo check**, not
runtime tests. No new CI or release gate.

To run the real lease cases from `native/`, use an explicitly supplied
fresh, empty, canonical, owner-only directory, used exclusively for this
test command. The fixture retains lock pathnames; remove the enclosing
disposable fixture only after the command exits and everything joins.

~~~sh
COMGU_RUNTIME_OWNER_FIXTURE_ROOT=/absolute/fresh/private-fixture \
  cargo test --offline --locked -p comgu-runtime-owner -- --ignored
cargo test --offline --locked --workspace
cargo fmt --all -- --check
cargo clippy --offline --locked --workspace --all-targets -- -D warnings
~~~

**NOT_RUN / unavailable here:** Windows/macOS actual leases, current
product-held config and route admission, generation-bound liveness with
a running endpoint, dynamic capability reload/revocation, actual raw
HTTP, server descriptors, Desktop/Gemini discovery, any tool dispatch,
real user profiles, clients/providers, install or release. The earliest
production step is to prove exact locally owned config/placement and
lifecycle binding after admission, then use real Rust tool schemas and
the wire layer. Do not expose this interface to the network or treat its
health/catalog responses as authorization.
