# Feature parity inventory (initial)

All runtime rows below are unqualified in v5. Views or fixture results never imply a live provider passed.

| ID | v4.1.7 anchor | Contract to preserve | v5 and evidence |
|---|---|---|---|
| OWNER | src/main/index.ts, src/main/runtime/control.ts | Profile lease, authorized IPC, ordered shutdown | Unix owner lease plus disposable Linux 0600 socket fixture exercised correct/incorrect credentials and joined shutdown; real app, other OS IPC and general dispatch NOT_RUN |
| CORE-MCP | src/main/mcp/server.ts, surfaces.ts, tools-core.ts | Before/after discovery freeze, live reauthorization, exact schemas and route tokens | Pure Core envelope matches 38 pinned projections; isolated IPv4 loopback matched six read-only initialize/list wire projections. Tool invocation, live connector auth and v5-generated descriptors NOT_RUN |
| OPENAI | src/main/connection.ts, tunnel providers | Existing provider and Core/Desktop URLs and tokens; no forced rotation | NOT_RUN |
| DOTMAI | src/main/mcp/server.ts, tools-core.ts | Separate client compatibility row; no distinct shipped transport verified | NOT_RUN; do not assume a live account |
| GEMINI | src/main/gemini-connection.ts, extras/gemini-preview | Exact issuer and folder authority, file schemas, discrete extensions and local approvals | NOT_RUN; local OAuth contract first |
| TAILSCALE | Gemini setup and connection routing | Preserve existing private and approved published mappings, discovery and exact callback | NOT_RUN |
| ZROK2 | Gemini setup/zrok shared routing | Retain owner reservation, token proof and persisted Stop/resume intent | NOT_RUN |
| FILES | src/main/sandbox.ts, src/main/codex/* | Virtual/native path parity, confinement and write-time recheck | Linux approved-FD raw read prototype with bounded buffering; v4 virtual aliases, live scope, truncation and other OS NOT_RUN |
| PTY+SCOPE | src/main/run/command-sandbox.ts, src/main/codex/unified-exec.ts | Owner-bound streams, cancellation and fail-closed OS confinement | Native `comgu-terminal` crate: Windows ConPTY and Unix PTY sessions bound to a live profile lease and registered principal, bounded output ring with omission accounting, bounded stdin, exit codes, cancellation and process-tree cleanup (Job Object / process group), structured scoped-command validation. Local Windows gnu tests pass; Linux target type-check only. OS-enforced filesystem/network confinement, live Core wiring and Unix/macOS runtime tests NOT_RUN; PTY alone is not confinement |
| LOGICAL-RUN | src/main/run/durable-run.ts | Exact state/owner/reconciliation and publish-after-commit | Projection/transaction tests, eight separate Linux snapshot interruption cases, and v5-only SQLite recovery handoff fixtures; production storage and runtime NOT_RUN |
| GEMINI-JOB | extras/gemini-preview job registry | Persistent receipt, scope, ID, dedupe, exit and recovery without replay | 25 receipt rules tests passed on the model; durable store, actual native runner and restart recovery NOT_RUN; distinct from logical runs |
| ACTIVITY | src/main/device-activity.ts and its tests | Preserve redaction, exit evidence, retention and run ownership | Read-only Activity feed over the authenticated local control channel (`activity.list` / `activity.detail`) from the SQLite job store: bounded Running/History summaries, click-to-open detail with the agent command and output, and a vanilla desktop Activity page on Windows and Linux v5. Local Windows gnu Core tests pass; desktop app builds, live Core/desktop run and v4 redaction/retention parity NOT_RUN |
| DESKTOP | src/main/desktop, src/main/mcp/tools-desktop.ts | Current capability/platform ceilings, approvals, frame binding, fit for old UI | Pure lazy CUA model and upstream source review; independent Tauri fixture lock metadata only. Driver, live GUI and app wiring NOT_RUN |
| MIGRATION | src/main/config.ts, credentials/vault.ts, Gemini setup | Same-account staged import, independent root scopes, inert route evidence, no rotation or implicit resume | Pure config dry-run and Linux disposable Rust staging writer/rollback fixture tests; actual installer, user-profile import and credential recovery NOT_RUN |
| INSTALL | electron-builder.yml, scripts/smoke-windows-update.mjs | Install, preserved profile, rollback, exact artifact provenance | NOT_RUN for v5 |
| CLI | packages/comgu-cli, scripts/smoke-cli.mjs | Preserve admin/owner semantics without Node in produced v5 CLI | Native Rust CLI (`version`, `status`, `start`, `stop`) plus the interactive TUI dashboard over the authenticated local-control channel: live `status` (with additive Core version), `activity.list`/`activity.detail`, and bounded read-only `tools.state`, `connections.state` and `settings.summary`; plain/`--json` bytes unchanged. Local Windows gnu tests pass (including named-pipe state round trips); Unix owner loopback tests run in hosted probes; live TTY session, installed CLI and v4 admin/owner parity NOT_RUN |

Pinned `runtime/profile.ts` disables legacy browser/session/Goal/agent features in
shipped profiles; dormant source or old AGENTS prose is not a shipped promise.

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
