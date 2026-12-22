# Phase 11 isolated read-only frontend contract

Standalone TypeScript candidate for preserving the existing Home, Setup, and Device Activity display semantics. No changes to ComGu's DOM, labels, layout, styling, Tauri configuration or packaged renderer. Nothing here registers a command, installs a plugin, enables autostart, starts a runtime, reads credentials, or invokes real Tauri IPC. The browser/UI implementation, native authorization and all mutations are **NOT_RUN**.

## Reference and scope

Source pinned to ComGu v4.1.7, commit [11bcbf23d30b2332483e78bbcd29b3be6cebdbb6](https://github.com/Tanaboonnnnn/Com-gu/tree/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6). Reviewed repository AGENTS §17/19/21, CLAUDE and CONTEXT, and the Frontend Patterns guidance. In v4, `src/preload/index.ts` has explicit renderer methods for state and log snapshots and events, not a caller-selected generic channel. Source fields traced to `src/shared/types.ts`, status/Setup rendering and stream bootstrap in `src/renderer/main.ts`, structured rows in `src/renderer/device-activity.ts`, finite previews in `src/main/device-activity.ts`, and log sequence assignment in `src/main/logger.ts`.

| Display area | Included | Still NOT_RUN / outside this slice |
|---|---|---|
| Home | V4 connection state and i18n key, disconnected/offline distinction, actual handshake/request/tool clocks, compact Core/Desktop surface availability + state | Health details and URLs, connector copy actions, connect/disconnect, live IPC |
| Setup | V4 locale/theme, tunnel kind, read-only indicator and virtual root names/enabled status (absent means enabled as in V4) | Full wizard/credential readiness, binary paths, tunnel IDs, tokenized endpoints, filesystem paths, capability checkbox mutation or migrations |
| Activity | Sequenced structured device receipts and finite existing request previews, v4 running/launch-unconfirmed test and confirmed exit metadata | Arbitrary message text, raw commands, screenshots, outputs, general diagnostics feed/export, real history/recovery |

A receipt reports `exited` only for native `exec_command` evidence: a safe integer exit code (including 0) or a v4-allowed signal; other phases may not carry either. Batch counts are from exec only, 1–20, and do not claim nonprocess completion/failure or a single command preview. Changed-file counts are positive observed patch counts on completed/failed patch work (including v4's single-command, no-shell intercepted `apply_patch` path under `exec_command`); `files_patch_v1` can confirm exactly one. No observed changed-file claim is inferred for shell starts or exits. Provenance: pinned `src/main/device-activity.ts` plus `observeProcess`/intercept/patch evidence in `src/main/mcp/tools-core.ts` and `confirmWrites(1)` in `src/main/mcp/workspace-edit.ts`.

No raw `AppState` or `LogEntry` is intended to cross the new boundary. Trusted producer projection exemplars select only documented v4 safe fields and omit raw text, general log lines, absent sequence observations, foreign command previews, unknown actor/signal strings, host paths, credential-related fields and connector URLs. The checked UI-side receiver rejects unexpected keys, invalid nested types, sparse/oversized arrays, accessors and invalid metadata. These defensive checks **are not authorization**. Future Rust producer must validate and redact on the host **before** IPC; do not rely on renderer rejection to hide sensitive data. A virtual root label is still user data; this candidate does not log or transmit it elsewhere.

## Adapter and ordering

The draft composition seam follows Tauri's [invoke signature](https://v2.tauri.app/reference/javascript/api/namespacecore/#invoke) and [event envelope](https://v2.tauri.app/reference/javascript/api/namespaceevent/), but imports no Tauri package. It allows exactly one argument-free read command `comgu_read_snapshot` and one event `comgu-read-update`. A trusted application wrapper would bind those from the designated app window only. UI consumers get only `open`/`close`, not generic command names or permission APIs. Do not enable global Tauri APIs, renderer broadcasting of privileged update events, or broader ACLs to make this draft work. Sender/window scoping, command registration, Rust bounds/serializer and permission configuration remain NOT_RUN.

Within an explicit open, subscribe first, buffer up to 500 strict early events, then request **one** coherent snapshot. No startup polling, retries or scheduled work. Invalidate old client leases before detaching. Check same-generation base revisions and activity watermarks **before** replay; a newer buffered event for one action cannot conceal an old base that resurrects another. Reject stale snapshots/revisions and duplicate or older receipts; newer producer generation clears the previous view and waits for explicit reopen. Early buffer overflow is unavailable, not partial success. Device updates merge by existing receipt ID and sequence; distinct live out-of-order observations can merge when newer than the covered snapshot and bounded eviction watermark. Output is immutable. The draft caps retained Activity at 500 rows, evicting the oldest completed row first where possible. This is not a persistent-history protocol.

`generation`, `revision` and snapshot sequence watermark are internal transport/order metadata only, not new fields in v4 or the public MCP contract. A native producer would need a locally trusted monotonic owner generation within the app/window lifetime, monotonically increasing status revision within a generation, existing unique receipt sequence, and atomic snapshot inclusion/watermarks. No generation inferred from wall time/PID. Rust producer conformance and real Tauri event ordering are not verified here.

### Bootstrap ownership

A close or superseding open settles the old **local** startup as stale without pretending
to cancel native work. A late subscription result is unlistened exactly once; a late snapshot
never publishes. The port allows at most two reserved sessions, including the current
subscription and any superseded setup that has not settled. At the cap, a new open reports
unavailable without closing the current view or making another call.

A credit is only returned after that session retires, setup settles, and its subscription is
confirmed removed (or it never called listen). This includes the asynchronous unlisten
closure returned by the pinned Tauri implementation. A listen or unlisten error does not
prove removal; retain the credit for that port lifetime and do not retry cleanup. A new scoped
transport would need a trusted owner; the read port does not reopen it. There is still no
polling or timeout in this client, and no claim of native IPC cancellation.

Tests cover early local settlement, late cleanup, the two-way overlap cap, synchronous
reentry, asynchronous removal, and refusal when cleanup remains unconfirmed. These use
only inert bindings and do not run Tauri or add a release gate.

## Verification

PASS: TypeScript 7.0.2 strict build (no external modules), plus no-emit type-only assignment of the actual pinned `AppState`, `LogEntry`, and `ConnectionState` source into the candidate projections. Historical baseline PASS: 11/11 Node 24.24.0 synthetic tests (shape, redaction, display mapping, one-shot reads, stale/reordered updates, generation, overflow, late unsubscribe). Three added regressions were RED against the prior implementation: stale receipt base plus unrelated buffered event, stale revision concealed by newer buffered revision, and invented terminal evidence. All are GREEN now. No actual app/WebView launched; no live credentials, IPC, access prompts, profile edits, provider connection or packaging.

The reservation change was tested on managed read-only Linux using Node 24.24.0: the exact
original source and tests passed 11/11, and the candidate source and tests passed 15/15. The
five changed or added regressions failed against the original source as expected. An
import-only in-memory loader mapped the fixture's existing module imports to the exact
TypeScript and test bodies, with Node's built-in type stripping. This is runtime fixture
evidence, not a strict TypeScript build or a live Tauri/IPC test. Strict TypeScript is
NOT_RUN for the reservation change. The existing native-probe CI does not run this fixture.

Use an already provisioned Node/TypeScript, from this candidate directory:

```sh
node "$TSC_MODULE" -p tsconfig.json
node --test tests/read-port.test.mjs
V4_SOURCE_DIR=/path/to/trusted/Com-gu TSC_MODULE=/path/to/typescript/bin/tsc sh tests/verify-v4-types.sh
```

The last script reads git blobs from the pinned revision and copies only type source into ignored local fixture output so the compiler can check real compatibility inputs without editing ComGu. It does not emit or run v4 code.
