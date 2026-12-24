# Feature parity inventory (initial)

All runtime rows below are unqualified in v5. Views or fixture results never imply a live provider passed. Local test counts are from the Windows x64 gnu host (`cargo test --locked --workspace`); Unix-only tests are compiled by the Linux/macOS cross-target `check` and run in hosted probes only; macOS `clippy` currently fails on `comgu-exec/tests/confinement.rs:103` (see RELEASE_READINESS).

| ID | v4.1.7 anchor | Contract to preserve | v5 and evidence |
|---|---|---|---|
| OWNER | src/main/index.ts, src/main/runtime/control.ts | Profile lease, authorized IPC, ordered shutdown | Unix owner lease (`comgu-profile`, `comgu-runtime-owner`) and Windows owner fs; authenticated local-control dispatch (`status` with additive Core version, `shutdown`, `tools.state`, `connections.state`, `settings.summary`, `activity.list`/`activity.detail`; other methods refused) over a private Unix 0600 socket and Windows named pipe. Local Windows gnu tests pass (named-pipe round trips, state methods, wrong-token and malformed-frame refusals); Unix loopback/shutdown/control_cli tests are Unix-only (cross-target check passes; hosted probe pending at head). Real desktop app live run, installed app and Windows Core entry wiring NOT_RUN |
| CORE-MCP | src/main/mcp/server.ts, surfaces.ts, tools-core.ts | Before/after discovery freeze, live reauthorization, exact schemas and route tokens | Pure Core envelope matches 38 pinned projections; loopback MCP server tests cover legacy/modern initialize/list/call, three independent route tokens (`mcp-routes.json`), host/origin checks, bounded bodies, keep-alive, monotonic exposure and the Gemini combined surface; `comgu-e2e` and `comgu-core-backend` invoke all six Core tools over loopback with real files/processes. Descriptors are the pinned v4.1.7 descriptors; live connector auth (ChatGPT/Dotmai/Gemini accounts) and real client sessions NOT_RUN |
| OPENAI | src/main/connection.ts, tunnel providers | Existing provider and Core/Desktop URLs and tokens; no forced rotation | Launch plan, health/status/metrics parsing and `tunnel-client` supervision in `comgu-tunnel` + `comgu-core-runtime`; loopback mock provider tests (`comgu-provider-mocks`, dummy credentials) pass locally. Real OpenAI tunnel, account and credentials NOT_RUN |
| DOTMAI | src/main/mcp/server.ts, tools-core.ts | Separate client compatibility row; no distinct shipped transport verified | No distinct Dotmai transport is shipped in v5; `connections.state` reports `dotmai` as `not_configured` with a fixed reason. Live Dotmai/ChatGPT account NOT_RUN; do not assume a live account |
| GEMINI | src/main/gemini-connection.ts, extras/gemini-preview | Exact issuer and folder authority, file schemas, discrete extensions and local approvals | `comgu-gemini-gateway` implements the OAuth 2.1 loopback gateway (metadata, register, authorize PIN, token code+refresh, `/mcp` bearer, pairing digests+expiries, restore, zrok2 resume/Stop, bounded handshake log); `comgu-core-runtime` wires it with `CoreMcpProxy` to the Core Gemini combined surface; `gateway_flow` tests cover the full loopback flow, refresh rotation, restore without re-pairing and wrong-PIN logging. Live Google OAuth/account and real issuer NOT_RUN |
| TAILSCALE | Gemini setup and connection routing | Preserve existing private and approved published mappings, discovery and exact callback | `comgu-tunnel` classifies Serve/Funnel/LocalAPI status; `comgu-core-runtime` runs a read-only Tailscale observer; loopback mock tests (`TailscaleMock`) pass locally. Real Tailscale node, Serve/Funnel and account NOT_RUN |
| ZROK2 | Gemini setup/zrok shared routing | Retain owner reservation, token proof and persisted Stop/resume intent | `comgu-tunnel` zrok API client + `comgu-core-runtime` ZrokProvider reserve → share → one-time route proof → Running, with stop/release on failure and shutdown; loopback mock tests (`ZrokMock`) pass locally. Real zrok2 account, reservation and public route NOT_RUN |
| FILES | src/main/sandbox.ts, src/main/codex/* | Virtual/native path parity, confinement and write-time recheck | `comgu-files` implements virtual/native path parity, confinement, write-time recheck and bounded read/list/search/metadata/write/create/rename/delete; `comgu-approved-read` bounded raw reads; `comgu-core-backend` read/find/view_image/apply_patch over loopback; `comgu-e2e` real files. The bounded v5 `<profile>/settings.json` supplies strictly validated, canonical non-overlapping approved roots to the File engine (local Windows tests pass; Unix loopback read-on-root/refuse-outside and read-only tests run in hosted probes). Local Windows gnu tests pass; Linux/macOS cross-target check pass; Unix runtime tests are hosted-probe only. Live profile scope and installed-app file authority NOT_RUN |
| PTY+SCOPE | src/main/run/command-sandbox.ts, src/main/codex/unified-exec.ts | Owner-bound streams, cancellation and fail-closed OS confinement | Native `comgu-terminal` crate: Windows ConPTY and Unix PTY sessions bound to a live profile lease and registered principal, bounded output ring with omission accounting, bounded stdin, exit codes, cancellation and process-tree cleanup (Job Object / process group), structured scoped-command validation. `comgu-confinement` adds validated policies and fail-closed OS enforcement (Linux Landlock+seccomp+rlimits, Windows restricted token+Job Object+write-root ACL, macOS `UnsupportedPlatform`); `comgu-terminal`/`comgu-exec` expose it as an opt-in seam and `comgu-core-runtime` wires `ExecManager` (confinement opt-in via `ExecConfig::with_confinement`, not enabled by default). Local Windows gnu tests pass (incl. `comgu-confinement` Windows and `comgu-exec` confinement/loopback); Linux/macOS cross-target check pass (macOS clippy fails on the confinement test lint, see RELEASE_READINESS). Linux Landlock/seccomp and macOS fail-closed runtime tests are hosted-probe only; Windows read-root/network confinement is not implemented (documented best-effort); live Core default confinement and Unix/macOS runtime tests NOT_RUN; PTY alone is not confinement |
| LOGICAL-RUN | src/main/run/durable-run.ts | Exact state/owner/reconciliation and publish-after-commit | `comgu-core` durable run transitions, `comgu-storage` transactional SQLite, `comgu-jobs` durable job store/runtime with recovery; `comgu-core-runtime` opens `v5-jobs.sqlite3` (`OpenExisting`/`CreateNew`) with startup recovery; `comgu-e2e` crash recovery tests (killed exec child → job Failed; killed Core mid-exec → Interrupted on reopen, no replay). Local Windows gnu tests pass; Unix runtime tests are hosted-probe only. Installed-app/power-loss durability and real profile recovery NOT_RUN |
| GEMINI-JOB | extras/gemini-preview job registry | Persistent receipt, scope, ID, dedupe, exit and recovery without replay | 53 receipt rules integration tests (59 total) pass on the pure model; durable store, actual native runner and restart recovery NOT_RUN; distinct from logical runs |
| ACTIVITY | src/main/device-activity.ts and its tests | Preserve redaction, exit evidence, retention and run ownership | Read-only Activity feed over the authenticated local control channel (`activity.list` / `activity.detail`) from the SQLite job store: bounded Running/History summaries, click-to-open detail with the agent command and output, a vanilla desktop Activity page on Windows and Linux v5, and the CLI TUI Jobs screen. Local Windows gnu Core tests pass (`comgu-activity`, `comgu-core-runtime` loopback on Unix, `comgu-e2e` jobs/activity); desktop app builds, live Core/desktop run and v4 redaction/retention parity NOT_RUN |
| DESKTOP | src/main/desktop, src/main/mcp/tools-desktop.ts | Current capability/platform ceilings, approvals, frame binding, fit for old UI | Owned `comgu-cua-driver` sidecar (six-primitive `Platform` + shared `Ops`, Windows/Linux/macOS backends, protocol v1, no network/telemetry/Node/PowerShell), `comgu-cua-adapter` (lazy lifecycle, authorization, capability grants, fail-closed frames) and `comgu-cua-lifecycle`; local Windows gnu tests pass (driver lib/integration/protocol/no_network, adapter tests); Linux/macOS cross-target check pass; Linux X11/macOS runtime tests are hosted-probe only. Core/Desktop MCP wiring (`with_desktop_backend` seam exists; default `UnavailableDesktopBackend`), live GUI sessions and app wiring NOT_RUN |
| MIGRATION | src/main/config.ts, credentials/vault.ts, Gemini setup | Same-account staged import, independent root scopes, inert route evidence, no rotation or implicit resume | Pure config dry-run and Linux disposable Rust staging writer/rollback fixture tests; actual installer, user-profile import and credential recovery NOT_RUN. Owner scope cut: install-over and automatic v4→v5 migration are deferred for the first release (clean separate install) |
| INSTALL | electron-builder.yml, scripts/smoke-windows-update.mjs | Install, preserved profile, rollback, exact artifact provenance | Static packaging sources only: Windows MSI authoring (`native/packaging/windows-v5`, 30 static evidence cases, pins match), Linux `.deb` recipe (`native/packaging/linux-v5/ubuntu24-amd64`, 16 source tests), SBOM generator (10 tests, `--check` pass). Actual MSI/.deb build, ICE validation, install/uninstall, first Setup, restart, Core/Home pairing, signing/servicing NOT_RUN; retention/publication on hold pending owner approval |
| CLI | packages/comgu-cli, scripts/smoke-cli.mjs | Preserve admin/owner semantics without Node in produced v5 CLI | Native Rust CLI (`version`, `status`, `start`, `stop`) plus the interactive TUI dashboard over the authenticated local-control channel: live `status` (with additive Core version), `activity.list`/`activity.detail`, and bounded read-only `tools.state`, `connections.state` and `settings.summary`; `start` loads the bounded v5 `<profile>/settings.json` (approved roots, connection enablement flags, read-only) and refuses invalid settings with exit 78; plain/`--json` bytes unchanged. Local Windows gnu tests pass (including named-pipe state round trips); Unix owner loopback tests are hosted-probe only (pending at head); live TTY session, installed CLI and v4 admin/owner parity NOT_RUN |

Pinned `runtime/profile.ts` disables legacy browser/session/Goal/agent features in
shipped profiles; dormant source or old AGENTS prose is not a shipped promise.

The v5 settings source is `<profile>/settings.json` (never v4 settings): a
bounded (256 KiB) strict JSON file with `version: 1`, up to 32 canonical
absolute non-overlapping `approved_roots`, four boolean connection
enablement flags (`gemini_gateway`, `tailscale`, `zrok2`, `openai_tunnel`)
and `read_only`. Unknown, missing, mistyped, oversized, symlinked or
overlapping content refuses startup; a missing file is an unconfigured
profile. `comgu-core-runtime` loads it (`Settings::load`), passes the roots
to the File engine and the mapped connection config to `ConnectionManager`,
and reports the loaded values (no secrets) through `settings.summary`.
`comgu-cli start` and `comgu-linux-core-entry` load it explicitly. Only the
Gemini gateway can restore saved profile pairing state without credentials;
enabled Tailscale, zrok2 and OpenAI tunnel components report `refused` until
their configuration and credentials are supplied by a later slice. Local
Windows tests cover parsing/refusal, root canonicalization/overlap, connection
mapping and `settings.summary`; Unix loopback tests cover read on a configured
root, refusal outside it, read-only tool disabling and invalid-settings
startup refusal. Live installed-profile settings, real provider credentials
and v4 migration remain NOT_RUN.

The v5 recovery handoff applies to an already-authorized, opened existing
SQLite projection only. It loads and, if needed, commits lease expiry to
the same connection before returning the store. As in the
[v4.1.7 recovery reference][v4-run-recovery], expired Running, Waiting and
already suspended rows persist as suspended; reconciliation and terminal
rows stay unchanged. The handoff dispatches or retries nothing. SQLite
open can itself recover a hot journal; this is not profile discovery or a
read-only database opener. The disposable tests cover committed recovery and
an ordinary write refusal, not a product startup path, installed migration,
or proof that a recorded job is alive.

[v4-run-recovery]: https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/run/durable-run.ts#L235-L256

The Gemini receipt model binds callbacks and runner claims to a committed
in-memory job incarnation, in addition to its owner epoch, exact scope,
request and job ID. Retiring a receipt does not transfer the old
incarnation to a later job with the same fixture labels. This preserves
the existing retention, grant, write confirmation and stop policies; it
does not attest a process, authorize a request, persist an incarnation,
or qualify real recovery across owner restart.
