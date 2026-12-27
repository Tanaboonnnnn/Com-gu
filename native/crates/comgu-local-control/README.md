# Local-control framing, token and transport

This crate is the authenticated local control boundary between the native v5
Core owner and local clients such as the native CLI. It has no profile
selection, no operation authority and no provider integration. Treatment of the
64 hex characters, case-sensitive exact challenge, and intended method names
follows the pinned [v4 local control source](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/runtime/control.ts).

## Modules

- `read_once` / `Challenge` / `Method` / `FRAME_LIMIT`: one bounded
  newline-delimited request frame authenticated with the exact 64-hex token.
  Duplicate known fields and non-objects fail closed. Byte limits apply to the
  first frame including LF, independent of the transport's chunk sizes. The
  admitted methods are `status`, `connect`, `disconnect`, `shutdown`, `reload`,
  `activity.list`, `activity.detail`, `tools.state`, `connections.state` and
  `settings.summary`; only `activity.detail` carries a bounded job id.
- `status_client`: writes one authenticated request frame for an admitted
  method (`write_request`, `write_status_request`), reads one bounded reply
  (`read_reply`) and performs one request/reply exchange (`exchange`). The
  reply decoder accepts the exact native health reply, the exact refusal and
  the additive versioned health reply
  (`{"ok":true,"data":{"lease":"held","storage":"not_opened","version":"..."}}`);
  `decode_status_reply` still returns the existing `StatusReply` values and
  `decode_status_report` additionally exposes the Core version. Unknown shapes,
  truncation, trailing data and over-limit replies are invalid, never
  downgraded to health. A failed write is never replayed.
- `state`: bounded read-only wire codec for `tools.state`,
  `connections.state` and `settings.summary` (16 KiB reply limit, one trailing
  LF, strict envelopes with `deny_unknown_fields`). `tools.state` reports the
  three surfaces in Core/Desktop/Gemini order with `serverInfo.name`, exposed
  tool names, live/disabled state and capability grants; `connections.state`
  reports the six channels (`chatgpt_core`, `chatgpt_desktop`,
  `gemini_gateway`, `oai_tunnel`, `tailscale`, `zrok2`) with a fixed state
  vocabulary (`listening`, `running`, `stopped`, `refused`, `not_configured`)
  and a bounded detail (older seven-channel payloads carrying the legacy
  `dotmai` row still decode);
  `settings.summary` reports the profile path, admission, lease, approved
  roots and bounded runtime limits. Unknown surfaces/channels/states, duplicate
  tools, control characters and out-of-range values are refused. None of these
  replies carries a secret, token, internal address or credential.
- `host`: `ControlHost` owns the authenticated host loop: it reads one
  bounded frame, checks the token via `Challenge`, parses `Method`, refuses
  invalid frames without dispatching, dispatches one `Request` to a
  host-supplied `Dispatch` and writes the exact reply bytes. `HostReply`
  carries the reply body and whether the loop must stop after writing it;
  `HEALTH_TIMEOUT` is the bounded status probe deadline. `comgu-core-runtime`
  implements `Dispatch` (`RuntimeDispatch`: status, shutdown, activity and
  later runtime methods); `comgu-cli` owner start and `comgu-linux-core-entry`
  supply their bound endpoint and serve through the runtime; the Unix socket
  accept loop, the Windows named-pipe loop, peer check, timeouts and reply
  writing live here.
- `token`: reads the private `control.token` file (64 ASCII hex characters
  plus an optional LF). On Unix the file must be a regular, single-link,
  effective-user-owned file with mode 0600 opened without following symlinks,
  and the descriptor identity is rechecked after reading. On Windows it must
  be a regular non-reparse file. `ensure_token` creates a missing token only
  after the caller has acquired the profile lease (from `/dev/urandom` on
  Unix, from `getrandom` on Windows) with create-new semantics and verifies
  the written file; an existing invalid token is refused, never overwritten.
- `transport`: carries frames over the local endpoint. Unix uses
  `<profile>/control.sock` bound at mode 0600 in the private profile directory
  with socket type, owner, mode and link-count checks; a leftover socket with
  exactly that identity is replaced only after the owner holds the profile
  lease, and any other existing path is refused. Windows uses a deterministic
  local named pipe `\\.\pipe\comgu5-<24 hex>` derived from the canonical
  profile path, with `first_pipe_instance`, remote-client rejection and
  bounded read/write deadlines. Every exchange is bounded by a two-second I/O
  deadline. `request_status_report`, `request_tools_state`,
  `request_connections_state` and `request_settings_summary` read the bounded
  replies for the CLI and dashboard; `request_activity_list` /
  `request_activity_detail` keep the Activity codec. The transport's
  `serve`/`serve_requests` helpers are thin adapters over `host::ControlHost`
  kept for existing method-only callers; the host loop, peer ownership check
  (`SO_PEERCRED` on Linux) and its framing live in `host`.

A future local listener must supply a challenge from a verified private v5
profile and current owner generation, never a value chosen by the requester.
Challenge and method types are not permissions. Validate current OS peer,
allowed operation and applicable scopes; explicitly bound concurrent sockets,
read/write absolute deadlines and shutdown drain. Return at most one reply
and close, even if the buffered input contains another line. Do not handle
retries of effects with an unknown outcome by replaying the call.

Uses patched serde_json and the established constant-time helper subtle. See
[subtle's third-party notice](../comgu-mcp-admission/THIRD_PARTY_NOTICES.txt).
Unix builds use rustix; Windows builds use the already pinned tokio named-pipe
transport and the already pinned `getrandom` crate (also used by
`comgu-core-runtime`). No new third-party package enters the workspace
lockfile.

## Verification

Local Windows x64 (Rust 1.97.1 `x86_64-pc-windows-gnu`, `CARGO_TARGET_DIR` and
`TMP`/`TEMP` on `D:`, every cargo command wrapped with
`node D:/comgu_v5/.capy-build/build-slot.mjs --`):

```sh
cargo +1.97.1-x86_64-pc-windows-gnu test --manifest-path native/Cargo.toml --locked -p comgu-local-control
cargo +1.97.1-x86_64-pc-windows-gnu clippy --manifest-path native/Cargo.toml --locked -p comgu-local-control --all-targets -- -D warnings
```

The Windows suite exercises the real named-pipe round trip (status, refusal,
shutdown), deterministic pipe naming, and token file admission. The Unix suite
exercises the real private socket round trip, stale-socket replacement,
non-socket and symlink refusal, and token creation/permission checks; it runs
in the hosted `v5_native_probe` on Linux x64 and macOS arm64. Non-Linux Unix
peer credential verification is NOT_RUN (`SO_PEERCRED` is Linux-only in this
workspace's safe API; the private directory/socket modes and token remain the
boundary). Windows ACL ownership proof for the token file and an explicit
private DACL on the named pipe are NOT_RUN (the fixture uses the process
default DACL; the token still authenticates every frame).
