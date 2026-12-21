# Feature parity inventory (initial)

All runtime rows below are unqualified in v5. Views or fixture results never imply a live provider passed.

| ID | v4.1.7 anchor | Contract to preserve | v5 and evidence |
|---|---|---|---|
| OWNER | src/main/index.ts, src/main/runtime/control.ts | Profile lease, authorized IPC, ordered shutdown | Unix v5-only lease and pure bounded/authenticated intent framing tested; listener, dispatch, shutdown contract and full platform parity NOT_RUN |
| CORE-MCP | src/main/mcp/server.ts, surfaces.ts, tools-core.ts | Before/after discovery freeze, live reauthorization, exact schemas and route tokens | Pure Core envelope matches 38 selected pinned v4 projections; pure route admission separates Core/Desktop and MCP vs metadata. Authenticated HTTP transport, live tool permissions and remaining descriptors are NOT_RUN |
| OPENAI | src/main/connection.ts, tunnel providers | Existing provider and Core/Desktop URLs and tokens; no forced rotation | NOT_RUN |
| DOTMAI | src/main/mcp/server.ts, tools-core.ts | Separate client compatibility row; no distinct shipped transport verified | NOT_RUN; do not assume a live account |
| GEMINI | src/main/gemini-connection.ts, extras/gemini-preview | Exact issuer and folder authority, file schemas, discrete extensions and local approvals | NOT_RUN; local OAuth contract first |
| TAILSCALE | Gemini setup and connection routing | Preserve existing private and approved published mappings, discovery and exact callback | NOT_RUN |
| ZROK2 | Gemini setup/zrok shared routing | Retain owner reservation, token proof and persisted Stop/resume intent | NOT_RUN |
| FILES | src/main/sandbox.ts, src/main/codex/* | Virtual/native path parity, confinement and write-time recheck | Linux approved-FD raw read prototype with bounded buffering; v4 virtual aliases, live scope, truncation and other OS NOT_RUN |
| PTY+SCOPE | src/main/run/command-sandbox.ts, src/main/codex/unified-exec.ts | Owner-bound streams, cancellation and fail-closed OS confinement | NOT_RUN; PTY alone is not confinement |
| LOGICAL-RUN | src/main/run/durable-run.ts | Exact state/owner/reconciliation and publish-after-commit | Pure projection and transaction-boundary unit tests pass; real storage and runtime NOT_RUN |
| GEMINI-JOB | extras/gemini-preview job registry | Persistent receipt, scope, ID, dedupe, exit and recovery without replay | NOT_RUN; distinct from logical runs |
| ACTIVITY | src/main/device-activity.ts and its tests | Preserve redaction, exit evidence, retention and run ownership | NOT_RUN |
| DESKTOP | src/main/desktop, src/main/mcp/tools-desktop.ts | Current capability/platform ceilings, approvals, frame binding, fit for old UI | Pure lazy CUA lifecycle model only; driver and native GUI/adapter tests NOT_RUN |
| MIGRATION | src/main/config.ts, credentials/vault.ts, Gemini setup | Same-account staged import, independent root scopes, inert route evidence, no rotation or implicit resume | Pure config dry-run and Linux disposable Rust staging writer/rollback fixture tests; actual installer, user-profile import and credential recovery NOT_RUN |
| INSTALL | electron-builder.yml, scripts/smoke-windows-update.mjs | Install, preserved profile, rollback, exact artifact provenance | NOT_RUN for v5 |
| CLI | packages/comgu-cli, scripts/smoke-cli.mjs | Preserve admin/owner semantics without Node in produced v5 CLI | NOT_RUN |

Pinned `runtime/profile.ts` disables legacy browser/session/Goal/agent features in
shipped profiles; dormant source or old AGENTS prose is not a shipped promise.
