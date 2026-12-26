# ComGu v5 tunnel and connection provider adapters

**Status:** native workspace crate (`comgu-tunnel`), pure provider models and
connection planner (master plan Phase 10). It is not wired to the Core MCP
server, authenticated IPC, CLI or Desktop yet. It does not bind a listener,
launch a process, open a file, read a credential, contact a provider, adopt or
rotate a secret, or grant access.

## Scope

- **Issuer grammar** (`issuer`): canonical v4.1.7 issuer classification for
  Tailscale (`:8443`, `:10000`, shared `/comgu` 443, legacy bare 443) and zrok2
  reserved `https://<label>.shares.zrok.io`. Uses `url = "=2.5.9"` for the
  same canonical host/IDNA rules as v4; exact original-string comparison
  rejects aliases and parser rewrites.
- **Tailscale Serve** (`tailscale`, `serve`): typed mapping classification
  (private vs published Funnel, dedicated vs shared mounts, foreground
  conflicts, root reservation, unrelated local-port claims, listener state)
  and the bounded Serve JSON observer (1 MiB input, 256 map entries, strict
  objects, duplicate-key rejection, no array shorthand). Exact matching maps
  yield only `NeedsVerification`, never ownership or reachability.
- **zrok2** (`zrok`): reserved route validation, strict saved resume schema
  parsing, resume diagnostics (explicit Stop wins; stale route/scope/capability
  incarnations; interstitial vs owner-observed proof; retained pair required),
  the one-time admission gate (no OAuth/MCP authority before proof; challenge
  endpoint closes after use; unknown paths never forwarded), and the explicit
  Stop plan.
- **OpenAI Secure MCP Tunnel** (`openai`): `tunnel_<32 hex>` validation, launch
  plan with the API key and secret loopback URL only in the child environment,
  log-line classification (auth failure, unreachable network errors, JSON
  events, harpoon loopback warning), Prometheus `/metrics` and `/api/status`
  parsing, outage confirmation/recovery, and the pure health/proof state
  machine (connected requires a fresh completed control-plane poll; `/readyz`
  alone is not proof).
- **Cloudflared** (`cloudflared`): fixed quick-tunnel argument list,
  trycloudflare origin extraction, public URL with the surface's secret path,
  and the sibling URL rule.
- **Connection planner** (`connection`): Core/Desktop publication across the
  three modes, separate OpenAI Core/Desktop tunnel IDs, Linux
  `linuxDesktopOnCore`, contained Desktop failures, fail-closed refusals,
  settings-change decisions and surface-state projection.

Dotmai has no separately shipped v4 provider/path; this crate does not invent a
Dotmai surface or silently change the existing endpoint.

## Ownership and fail-closed rules

- Core is always published; Desktop is optional and its failure never fails
  Core.
- OpenAI keeps separate Core and optional Desktop tunnel IDs; an equal pair is
  refused for Desktop (`SharedTunnelId`), never merged. The API key is shared
  for the control plane but never appears in argv or Debug output.
- Cloudflared/manual publish one whole origin; Desktop uses its own path on
  the same public URL (sibling rule). Manual never invents a public URL.
- Linux `linuxDesktopOnCore` applies only on Linux with the OpenAI kind; the
  Desktop surface is not listed separately and Desktop tools ride Core.
- Tailscale private mappings (`AllowFunnel` false) are conflicts, not
  readiness; shared 443 requires all three exact mounts and the Funnel policy;
  generic root reservation is never promoted.
- zrok2 explicit Stop wins over stale in-memory evidence; a missing/legacy
  intent is not Start; a copied/stale route or scope incarnation is stale; the
  admission gate starts closed.
- Missing/invalid route credentials, API key, tunnel IDs, binaries, discovery
  headers or health file path refuse the connection; no credential is adopted,
  generated or rotated.
- No adapter binds a listener; `LocalServerPlan` always has
  `bind_new_listener: false`.

## Secrets and logs

Debug output redacts API keys, tunnel IDs, loopback/public route paths, issuer
hosts, executable paths, discovery header values and health file paths. The
OpenAI launch plan exposes secrets only through `env()` for the spawner;
`args()` never contains the API key or the secret local path. Network error
descriptions are a fixed vocabulary with no hostnames, addresses or ports.

## Loopback transport seam and mock providers

The adapters remain pure models by default; no production code binds a
listener, launches a process or contacts a provider. `transport` adds the
smallest explicit seam needed to exercise the real adapters over real
sockets, HTTP and a supervised child process:

- `LocalApiEndpoint` / `LocalApiClient`: read-only `/localapi/v0/status?peers=false`,
  `/serve-config` and `/prefs` GETs. Unix uses the stock Unix socket
  (`/var/run/tailscale/tailscaled.sock`); Windows uses the fixed
  Administrators-protected stock service pipe. A loopback TCP fixture proves
  the protocol, not a real Tailscale login. Neither observing an existing map
  nor preparing a conditional edit creates a public endpoint.
- `LoopbackHttpBase`, `ZrokApiClient`, `ZrokProof` and
  `verify_zrok_proof_loopback`: loopback-only plain-HTTP zrok2 API and public
  proof seam. The hosted HTTPS transport is not implemented in this slice.
- `OpenAiHealthClient` and `OpenAiProcess`: loopback `/readyz`, `/metrics`,
  `/api/status` reads and a supervisor that spawns only the launch plan's
  program, argv and environment (`spawn_with_env` is the test-only extra-env
  seam).

Every TCP endpoint is restricted to numeric loopback addresses; there is no
DNS resolution, redirect following or TLS in `transport`. The test-only
`comgu-provider-mocks` workspace crate (`publish = false`, never wired into
Core) provides loopback Tailscale LocalAPI, zrok2 API and OpenAI control
mocks plus a `mock-tunnel-client` child binary.

## Verification

Local Windows x64, Rust 1.97.1 `x86_64-pc-windows-gnu`, mingw64 gcc on PATH,
`CARGO_TARGET_DIR` on `D:`:

- `cargo +1.97.1-x86_64-pc-windows-gnu test --manifest-path native/Cargo.toml
  --locked --workspace` — exit 0; `comgu-tunnel` **28/28** (15
  connection/OpenAI/cloudflared tests + 13 issuer/Tailscale/zrok tests), all
  other workspace crates green.
- `cargo +1.97.1-x86_64-pc-windows-gnu clippy --manifest-path native/Cargo.toml
  --locked --workspace --all-targets -- -D warnings` — exit 0.
- `cargo +1.97.1-x86_64-pc-windows-gnu fmt --manifest-path native/Cargo.toml
  --all -- --check` — exit 0.
- `node scripts/rewrite/refresh-source-pins.mjs --check` — 147 pins across 22
  sites match after the deterministic refresh (only pin values changed).

All tests are synthetic: no network, no provider contact, no process launch,
no filesystem or credential access. The hosted `v5-native-probe` run is
recorded in the lane report.

## NOT_RUN

- Wiring the planner/adapters into the live Core MCP server, CLI, Desktop or
  authenticated IPC.
- Any live provider contact: OpenAI tunnel-client, Cloudflare, Tailscale
  LocalAPI/Serve/Funnel, zrok2 reservation/proof, Dotmai or Gemini OAuth.
- Real credential reading, generation, rotation or migration; real profile
  files; installed app behavior.
- Platform-specific process launch/termination, binary discovery, health HTTP
  reads and real public reachability.
- Windows/Linux/macOS runtime behavior beyond the hosted unit-test probe.
