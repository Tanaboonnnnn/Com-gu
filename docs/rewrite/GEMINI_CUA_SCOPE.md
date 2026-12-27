# Gemini Computer Use scope decision and native proof

> **Superseded (2026-12-27):** Gemini now shares the ChatGPT Core + Desktop
> tools and permission grants in one connector. The separate Gemini Desktop
> opt-in described below was removed; see `native/crates/comgu-core-runtime/README.md`
> and `docs/rewrite/GEMINI_PARITY.md`. This document remains as the historical
> record of the earlier decision.


## Owner decision (2026-12-25)

The product owner explicitly chose **Full Desktop** for Gemini, equivalent to the
existing GPT foreground/global desktop behavior, with optional window targeting
for convenience. The prior exact-window-only proposal below is superseded for
this feature. Selecting a window does not create a security isolation boundary
and does not mean background input is supported.

The default remains OFF. Enablement must be a distinct persisted local owner
opt-in through native confirmation explaining whole-screen, global foreground
input and clipboard access (subject to existing local permission bits). The
grant is separate from ChatGPT, bound to the current Gemini pairing, effective
backend capabilities and owner epoch. Existing paired clients cannot silently
gain the new scope; permission transitions require fresh pairing. Local owner
revocation, OAuth retirement and backend unavailability fail closed. Files and
terminal scope remain unchanged. No new raw Desktop endpoint for Gemini.

Implementation is staged for development CI following independent review.
Targeted synthetic native Rust tests cover the actual shared CUA dispatcher,
window selection, default-off/raw Gemini refusal, exact host ceiling, separate
OAuth and owner retirement, withholding sensitive results after revocation,
and hosted publication withdrawal while its listener is still active. UI
projection reflects real owner capability bits, not a live account check.
These are synthetic local tests, not real external or target-OS qualification.
Google account/live
remote provider tests, ordinary-user installed GUI, and the exact release package
are NOT_RUN.

## Historical exact-window-only proposal (superseded by the decision above)

**Status:** staged authenticated request identity and disabled-tool boundary, not v4.1.7 GUI parity. The local, separately authorized ChatGPT Desktop endpoint and existing Gemini file grants are unchanged. No new Gemini GUI tool is listed or callable; installed GUI/provider tests are NOT_RUN. Do not announce this as Computer Use support for Gemini.

## OAuth is not local window consent

The v4 contract separately obtains local owner approval for one eligible foreground window for five minutes. The stable OAuth issuer/client principal alone cannot represent a session: refresh or disconnect/re-pair can change the access grant while the principal remains the same. The gateway now issues an opaque in-process `AuthenticatedProxyAuthority` only after authenticating the bearer. It carries the private access digest, principal and live-listener instance, never the bearer itself. Its identity is valid only for the same listener/access session; `is_current()` rechecks the existing pairing grant/token from bounded owner state. Expiry, rotation, owner revoke, listener shutdown and restart retire the authority. Public header/body principal claims cannot construct it.

The normal Gemini workspace proxy remains unchanged for workspace operations. Exact `observe` and `computer` calls are refused **in-process** using the same strict JSON-RPC/tool envelope validator as the raw server: no raw forwarding, no Desktop-token reuse, no new authorization header, no backend launch. A genuine OAuth request still cannot create a five-minute local window lease; owner confirmation and exact native proof are separate prerequisites.

## Verified source blocker at a2daaf9 / wave15

- `native/crates/comgu-cua-driver/src/platform/windows.rs`, `resolve_window_target` (around line 734): checks `IsWindow` and optional PID only. Neither HWND/PID nor title proves a native window incarnation over a five-minute consent lifetime.
- The Windows `get_window_state` (around 1680) derives the HWND/PID and uses `capture_rect`/MSAA. `capture_rect` (around 417) calls `PrintWindow(hwnd, ...)`; it is not bound to a held per-window lifetime object or an atomic foreground-only capture contract. Existing response fields cannot qualify as exact native lifetime evidence.
- `click` (around 1966–2057) maps the window-relative point to desktop coordinates, moves the global pointer, then calls `send_inputs`; at around 517 `SendInput` receives no target HWND. `GetForegroundWindow` is reported only afterward in the click result. A pre-check cannot prove the target remains foreground at global input delivery. An overlapping window or transition can receive global input. The general ChatGPT Desktop operation cannot simply become a Gemini scoped action. `focus_window_impl` also performs `SetForegroundWindow`, `AttachThreadInput`, and an Alt fallback; owner-scoped Gemini must not use that to acquire a different window. Background `PostMessageW` is not a remedy for a foreground-only contract.
- The existing semantic element-token path is not a target-bound invocation: `ops.rs` (around 858–867) resolves a token to HWND/PID and a point, then sets foreground delivery and invokes the same platform click. Windows MSAA walking does not retain an exact element invocation identity or invoke it independently of global input.
- Linux X11 has global coordinate input and recyclable XIDs. Existing pure Wayland capabilities explicitly lack per-window targeting; a portal whole-screen authorization is not an exact-window Gemini consent.

## Remaining implementation (not waived)

1. Add a native target-lifetime object/epoch which cannot be reconstructed from an MCP argument and can prove the exact local eligible foreground target at capture/input boundaries. A process handle alone is insufficient because windows can change within one process. Do not claim that checking and then globally injecting input is atomic. Prefer a genuinely target-bound backend with the same foreground restriction; a new native/OS mechanism requires its own verification.
2. Native owner-only UI must show the exact selected local window and request an explicit short-lived grant; only local confirmation creates it. Bind to the opaque OAuth session, immutable pairing grant, live owner Desktop permission epoch and exact native window incarnation/generation. No raw token route or app-controlled model argument can confirm it; revoke on settings changes, identity retirement, session lock, disconnect, expiry or unconfirmed side effect. The future live lease also needs its own sticky revocation epoch: never renew an already retired authority if old pairing state is restored byte-for-byte or an expired clock is rolled back. The current opaque session proof checks current token/store and listener identity; it is not itself a persisted or revocable GUI lease.
3. At each capture/action admission and native delivery, recheck the exact target/foreground and fresh permission/lease. Only validated target-window images may issue frame coordinates. Do not expand to arbitrary keys, clipboard, background focus changes, or full desktop capture under this grant. Intentional repeated user-requested actions are supported with distinct dispatch tickets; uncertain execution is never automatically replayed.
4. Once a genuinely target-bound native backend and owner UI exist, register only the authorized scope on authenticated Gemini requests, test exact lifetime/recycle/foreground transition and live owner revocation, and add representative platform tests in hosted CI. Actual personal-PC/Google/provider tests remain NOT_RUN without appropriate authorization.

The current patch deliberately stops before any unsupported native action or consent claim. The verified OAuth session proof and in-process protocol refusal are prerequisite security work, not a completed CUA implementation.
