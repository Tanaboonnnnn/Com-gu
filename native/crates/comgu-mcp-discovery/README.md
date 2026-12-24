# ComGu v5 candidate: MCP discovery/exposure cache

Pure Rust; the only dependency is the shared `Surface` enum from `comgu-core-mcp-admission`. Models the **ordered tool names** and coarse live-capability precondition for Core/Desktop v4.1.7. Does not host MCP, define tool descriptors, grant authorization, execute a tool, connect a provider, or access files/screens/browser at runtime. The names of existing file, command, and GUI tools below are inert strings/enum variants.

## Verified source and projection

Pinned [ComGu v4.1.7 commit 11bcbf23d30b2332483e78bbcd29b3be6cebdbb6](https://github.com/Tanaboonnnnn/Com-gu/tree/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6):
- [Surfaces](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/surfaces.ts#L82-L121) and [buildServer](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/tools.ts#L24-L51) define the inventory and build/register Core before optional Desktop: Core `read`, `view_image`, `find`, `apply_patch`, `exec_command`, `write_stdin`; Desktop `observe`, `computer`.
- [Per-surface memory and build-time snapshot](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/server.ts#L225-L262) and [factory invocation](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/server.ts#L297-L351): first Core **construction** latches whether `find` is eligible (`search && !command` at construction). An initialize can therefore latch before the first list. A Desktop request cannot latch or widen Core. A metadata request [bypasses construction](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/server.ts#L391-L408). Calling this cache on permission config updates / listener startup or before transport admission would see the wrong first snapshot.
- [Actual Core registration/guards](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/tools-core.ts) and [Desktop registration/guards](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/tools-desktop.ts) use positive single or grouped capability predicates; the memory here inserts names monotonically. This is equivalent for the supported independent booleans to remembering their cumulative union, with the special find latch treated separately. Classic find may appear alongside newly enabled exec names when find was first latched; a fresh listener with command enabled omits it. An initial no-search Core build likewise stays without find until a new listener, even if live search later becomes true. Browser/session/Goal/agent tools are not revived under either old runtime profile.
- [Prior 26-observation real v4 loopback authority capture](../../tests/reference/mcp/authority/reference-authority.json), SHA-256 `16e86e065e521bca7a2c2dbf253fadc82054756dc1ee0f3d024fa2cf78de868d`, supplies 13 selected projections for the pure cache: six exact listings (initial/cached/fresh for both surfaces) and seven coarse classifications. Baseline tool successes map only to `NeedsDispatchAuthorization`, not a v5 success guarantee; v4 wrong-surface known-good fixture input maps to `NotRegistered`; v4 cached `TOOL_DISABLED` maps to `DisabledByLiveCapability`. No clients, wire fixtures, or tool calls are run by this Rust crate. Private Linux shared mode and command/write advertisement tests are synthetic source-derived cases, not coverage of a real Linux driver or commands.

## Core feature switches

`CoreFeatures { session, agents }` and `FeatureTool { Session, Agents }` extend
the same per-listener monotonic rule to the two Core feature tools that are
not capability checkboxes. `ExposureCache::build_for_request_with_features`
latches them on Core only (a Desktop or Gemini request never widens them), and
`ExposureSnapshot::assess_feature_live` returns `NotRegistered`,
`DisabledByLiveCapability` or `NeedsDispatchAuthorization` exactly like the
capability tools. `build_for_request` keeps its existing signature and is
equivalent to passing `CoreFeatures::default()`. The owning service supplies
the effective values after runtime-profile policy; shipped v4 profiles disable
both features, so they stay off unless a caller explicitly enables them. The
v5 Core MCP surface does not register either feature tool; the model stays
here for the v4.1.7 projection contract.

## Gemini combined surface

`Surface::Gemini` is the v5 Gemini combined surface: one listener path that
exposes the Core capability tools plus the Desktop tools (`observe`,
`computer`). It has its own monotonic memory, so a Gemini request never
latches or widens the ChatGPT Core or Desktop memories and vice versa. Core
tools follow the Core rules (including the first-build `find` latch); Desktop
tools follow the Desktop placement rules (`screen` for `observe`; `control` or
a clipboard permission for `computer`) and are exposed only when the listener
placement is `SeparateSurface` or `ExplicitPrivateLinuxCore`. A
`DesktopPlacement::Disabled` listener exposes no Desktop tools on any surface.
Feature tools remain Core-only and are never latched for Gemini.

## Owner contract and gaps

Create one instance per actual listener and apply builds serially or under one short owner lock; current booleans must be the **effective** grants supplied by trusted config after platform/read-only/profile checks. Desktop placement is fixed for the listener. Default isolated Core and Desktop remain separate; no driver means no Desktop names. Only the old explicitly configured Linux/OpenAI option (`platform=linux`,
`tunnel.kind=openai`, `linuxDesktopOnCore=true`) selects shared Desktop on Core
rather than the Desktop location, subject to current effective capability and
action checks. No analogous route is inferred for Tailscale, zrok or manual
providers and this does not claim OpenAI network privacy. The owning app
determines whether the authorized GUI adapter is available; this never starts
a lazy backend. The cache exposes no choice to external requests.

Build an ephemeral snapshot whenever the admitted MCP factory actually constructs a surface. Use the snapshot for registration only. During dispatch evaluate with current effective capabilities, not any remembered or frontend flags. `NeedsDispatchAuthorization` must still pass runtime checks for caller/session, filesystem root, file operation and path, command ownership/policy, desktop subtype, confirmation, permissions, and profile epoch. For example: metadata-only readiness is not consent to read file contents; a clipboard permission can expose `computer` but is not consent to control input. An old snapshot must not be applied to another listener even if the URL survives. The positive classifier result intentionally has no `Allowed` representation.

**Not run/implemented:** Rust wire tools/list response, exact schema/descriptions/annotations or full error bodies, permission/model parity under a live server, transport admission, native GUI, command/file execution, account integration, runtime profile migration, the v4 Gemini connector and its `files_patch_v1` registry, external providers, or cross-platform verification. Actual runtime parity is not claimed and no release gate is added.

## Reproduce

~~~sh
python3 project-authority.py ../../tests/reference/mcp/authority/reference-authority.json --check
cargo fmt --all --check
cargo test --offline --locked --all-targets
cargo clippy --offline --locked --all-targets -- -D warnings
~~~

Verified locally on Linux x64, Rust 1.100.1: 8/8 synthetic Rust tests (one checks all 13 selected projections), source projection check, fmt and clippy. The API crate's stated Rust 1.85 minimum is consistent with the workspace, but actual 1.85 was not run. Use only the pinned trusted fixture path above, not a remote or user-supplied capture. Sources only are integrated into the native workspace; no product wiring.
