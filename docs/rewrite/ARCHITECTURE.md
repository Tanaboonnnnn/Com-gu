# Native architecture boundaries

`native/` is the side-by-side Rust workspace; the existing app remains the
reference executable until parity is demonstrated. Start with a small domain library
rather than one crate for every noun. Core must own one per-profile lease before it
opens mutable state. The desktop and CLI discover that owner over authenticated
local IPC. No generic command or filesystem access is exposed to the webview.

Keep separate: persisted logical run leases, native terminal handles and Gemini
job receipts. Recover an unknown mutation by reconciling evidence, never by replaying.
Commit state before exposing it. Platform adapters supply identifiable process
ownership, file containment, terminal launch, capture/input and tunnel operations.
Fail closed when a required right or platform containment cannot be proven.

Connection contracts: separate OpenAI/Core and Desktop credentials, separate Gemini
issuer/workspace authorization and provider state. Preserve existing OpenAI and
cloudflared tunnel modes and manual routing, Tailscale private or published
mappings, and zrok2 reserved-route ownership and Stop intent. No new public listener.
