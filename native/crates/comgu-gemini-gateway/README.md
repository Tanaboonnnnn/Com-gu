# ComGu v5 native Gemini OAuth gateway

**Status:** native workspace crate (`comgu-gemini-gateway`), pure Rust (no
Node), loopback listener with a pluggable Core MCP proxy seam. Wired into the
in-process Core runtime (`comgu-core-runtime`): `GatewayProvider` starts or
restores the gateway and `CoreMcpProxy` forwards authenticated `/mcp` requests
to the Core MCP server's Gemini combined surface over loopback HTTP, started
and stopped by `ConnectionManager`. The crate's own tests use a stub proxy and
synthetic OAuth clients; `comgu-core-runtime/tests/gateway_flow.rs` covers the
loopback flow through the real Core MCP server. CLI and Desktop do not yet
configure or launch the gateway. No real Google account, Tailscale node, zrok2
reservation or v4 credential is touched.

## Why this crate exists

The v4.1.7 installed app was reported to answer Gemini's periodic
`POST /token` `grant_type=refresh_token` with `accepted:false` because the
pairing state file had no `tokens` object (no `access`, `accessUntil`,
`refresh`, `refreshUntil`), forcing a manual re-pair every 1–2 hours. v5
persists the complete `tokens` object on every authorization-code exchange
and refresh, restores it on startup together with the listener, and reports
missing/expired/invalid refresh state with explicit reason labels in
`handshake-status.ndjson`. The same state and refresh path is used for every
route (Tailscale, zrok2, manual).

## HTTP surface (loopback `127.0.0.1:<port>`)

- `GET /.well-known/oauth-protected-resource/mcp` (and mounted variants):
  `resource`, `authorization_servers`, `scopes_supported: ["mcp"]`,
  `bearer_methods_supported: ["header"]`.
- `GET /.well-known/oauth-authorization-server`: `issuer`,
  `authorization_endpoint`, `token_endpoint`, `registration_endpoint` only
  on public routes, `response_types_supported: ["code"]`,
  `grant_types_supported: ["authorization_code", "refresh_token"]`,
  `code_challenge_methods_supported: ["S256"]`,
  `token_endpoint_auth_methods_supported`, `scopes_supported: ["mcp"]`.
- `POST /register`: dynamic client registration on public routes only
  (Google callback allowlist, 1–10 unique redirects, `client_secret_post`,
  `client_secret_basic` or `none`).
- `GET /authorize`: validates the pairing window, client, callback, S256
  PKCE shape, resource and state; serves the pairing consent form with an
  HMAC-bound two-minute confirmation.
- `POST /authorize`: origin check, confirmation check, PIN verification
  (opaque or grouped), issues a 90-second authorization code.
- `POST /token`: `authorization_code` exchange and `refresh_token` grant.
  Refresh validates stored refresh digest, expiry, client and resource,
  rotates both tokens, persists the new digests before returning, and logs
  `accepted:true`. Failures return standard OAuth errors and log a fixed
  reason (`refreshInvalid`, `refreshExpired`, `clientMismatch`,
  `resourceMismatch`, `noTokens`, `stateIncomplete`, `authInvalid`, ...).
- `POST /mcp`: requires `Authorization: Bearer <token>`; missing, invalid or
  expired tokens get `401` with
  `WWW-Authenticate: Bearer resource_metadata="<metadata URL>", error="invalid_token"`.
  Valid tokens are forwarded to `McpProxy` with the raw bearer and cookies
  stripped and the stable principal supplied.

## Routes

`RouteSpec` reuses `comgu-tunnel`'s canonical issuer grammar:

- **Tailscale:** shared HTTPS `/comgu` issuer (mounted, confidential, Host
  guard, metadata paths under the stripped mount), dedicated `:8443` /
  `:10000` and legacy bare `:443` (unmounted, public methods).
- **zrok2:** reserved `https://<label>.shares.zrok.io` origin, fixed loopback
  port `43829` (`ZROK_LOOPBACK_PORT`), Host guard, one-time route proof via
  `comgu-tunnel`'s `ZrokAdmission` (no OAuth/MCP authority before proof,
  including after restart), separate `gemini-zrok-route.json` and
  `gemini-zrok-resume.json` files, explicit Stop intent.
- **Manual:** HTTPS origin or origin + `/comgu` with no port, DNS hostname,
  dynamic registration enabled.

`RunningGateway::restore` reads the saved route file (and, for zrok2, the
active resume intent bound to the exact route-file bytes) and starts the
listener with the stored pairing state. Missing, stopped, stale or ambiguous
route/resume files refuse to start. Pairing state is bound to the exact
issuer, route kind and immutable workspace grant supplied by the Core. Same
grant restarts preserve access and refresh credentials. On a changed grant or
a pre-binding v5 pairing, the saved route stays, but the PIN window, client,
codes and tokens are cleared together; the user must pair once again. No
unbound credential is upgraded. A supported settings edit rotates the grant
generation with the edit; revoking then re-granting the same folder does not
revive the old client. Requests and token issuance recheck live authority even
while an old listener is draining. A state file for another issuer, another
route kind or the v4 shape (no `routeKind`) is refused rather than adopted. The
Tailscale/manual route record carries `"schema":1`; a v4-shaped route file
without it is refused.

## State and secrecy

`pairing.json` stores only SHA-256 digests (43-char base64url) of the PIN,
client secret, authorization code, access token and refresh token, plus
expiries (`accessUntil`, `refreshUntil`) and the pairing window. Plaintext
tokens exist only in the token response over loopback. Writes are atomic
(temp file + rename) with `0600` on Unix; on Windows the state directory DACL
is replaced with a single inheriting ACE for the current user so files
created inside are user-only. `handshake-status.ndjson` is bounded to 16 KiB
and contains only timestamps, phases, booleans and fixed reason labels.

## Verification

Local Windows x64 (Rust 1.97.1 `x86_64-pc-windows-gnu`, wrapped with the
shared build-slot semaphore, `CARGO_TARGET_DIR` and test temp on `D:`):

- `cargo fmt --manifest-path native/Cargo.toml --all -- --check`
- `cargo test --manifest-path native/Cargo.toml --locked --workspace`
- `cargo clippy --manifest-path native/Cargo.toml --locked --workspace --all-targets -- -D warnings`
- `node scripts/rewrite/refresh-source-pins.mjs --check`

Integration tests (`tests/oauth_flow.rs`, `tests/route_restore.rs`) run real
loopback HTTP against the gateway with a stub proxy and synthetic clock:
metadata fetch → register/arm → authorize (PIN) → code → token → `/mcp` with
bearer → access expiry → refresh grant → new access works; restart from the
same state directory restores tokens and listener without re-pairing; expired
refresh and missing tokens log clear reasons; wrong client/resource/PIN/
confirmation refused; tokens never appear in logs or state plaintext.

## NOT_RUN

- A live Gemini/Google OAuth client, real Google callback, or real account.
- Real Tailscale Serve/Funnel or zrok2 reservation/route proof against the
  public internet; only loopback Host/Origin/proof simulation.
- Desktop extended tools through the gateway: the Core runtime proxy forwards
  to the Core MCP server's Gemini combined surface, but the Desktop tools
  (`observe`/`computer`) still use the default `UnavailableDesktopBackend`
  seam until a desktop backend is wired.
- Windows ACL verification on a second user account; macOS/Linux local runs
  (covered only by the hosted probe).
- v4 profile import or migration (cut by owner decision; v5 is a clean
  install and refuses v4-shaped state).
