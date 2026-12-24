# ComGu v5: CUA Driver lifecycle state machine

Independent Phase 8 implementation candidate. This is **pure Rust** and has no I/O, native code, CUA dependency, platform call, permission change, actual GUI action, provider, subprocess launch, file persistence, or external service. It emits decisions only. The containing app owns watchdogs, process and handle cleanup, authority and preferences, durable jobs, and platform drivers. The default 120-second idle duration is the trial value requested in the master plan, not a measured result or release gate.

## State and behavior

One coordinator is intended per desktop session, driven by its serialized trusted owner. Idle Core/File/Terminal use does not call this coordinator; it receives only admitted GUI jobs.
 
| Current phase | Event | Result |
| --- | --- | --- |
| STOPPED | First accepted GUI job | Queue job, emit one START for new generation, enter STARTING |
| STARTING | More accepted GUI jobs | Queue only; nothing is sent before trusted readiness |
| STARTING | Matching READY before startup deadline | READY then BUSY and dispatch one job by ID; a delayed timer cannot admit late readiness |
| BUSY | Known successful or no-effect cancellation completion | Report exact result; dispatch one pending job FIFO, or enter IDLE |
| BUSY | Running cancellation, job deadline | Emit typed cancel request once; matching completion must arrive strictly before the grace deadline |
| READY/IDLE/BUSY | Owner-observed runtime fault | Quarantine matching generation, request stop, report active interrupted and queued not started; do not resume until verified exit and backoff |
| BUSY/STARTING | Confirmed exit, readiness failure, or uncertain work | Report active interruption and never-dispatched queued work distinctly; stop owned generation if exit not yet confirmed |
| IDLE | GUI arrived before owner queued STOP | Reuse same readiness/generation; discard old idle deadline |
| IDLE | Timed idle retirement | Emit one STOP, wait for confirmed exit |
| STOPPING | GUI arrives | Accept only bounded new demand; never dispatch it until a verified exit and subsequent readiness |
| STOPPING | Exit not confirmed by deadline | Report failure; flush pending work as not started; block admission of more jobs while unresolved |
| FAILED | Matching trusted exit confirmation | Leave FAILED, enter RECOVERING unless permanently closed |
| RECOVERING | Backoff ends | STOPPED; spawn only if fresh demand has been accepted |
| Any | Explicit shutdown | Stop accepting/dispatching; report active outcome as unconfirmed, flush queued work and request stop at most once |

Pending queue is bounded separately from the single active job (default 16, configurable 1–1024). A startup failure or crash does not retry or silently requeue the prior batch. Requests first accepted after failure can proceed after owner-confirmed exit and bounded backoff. Matching late replies use both generation and job ID. Uncertain outcomes are never retried automatically and never reported as cancellation without evidence. Confirmed success that arrives strictly before the cancellation grace deadline stays a success. A matching completion at or after the deadline is not proof of timely settlement: quarantine and report interruption even if it beats the delayed Tick. The owner may separately reconcile later evidence, but this machine neither revises the original decision nor re-dispatches it. Requesting stop is **not** proof that a process has exited or that OS resources were reclaimed.

## Owner integration requirements

- Use trusted, monotonic milliseconds from an owner timer and schedule `Event::Tick` at each reported `next_deadline()`. Calls with decreasing clocks are rejected without changing jobs. Use local times of receipt, not child-supplied timestamps. Due jobs, grace, stop, recovery and idle deadlines use that timer; matching completions are also checked directly against the hard grace deadline. The event order decides races (if it sent STOP first, a new job queues instead of cancelling an already-issued STOP). There is no idle polling.
- Start/Dispatch/RequestCancel/RequestStop effects are consumed **once** by the authenticated host owner and never blindly replayed, including after restart. Driver generation must be bound to the owned instance; prove `ExitConfirmed` only when the owner knows no child/work for the generation remains or ever started. Use a generation-matched RuntimeFault for lost health after readiness. Do not synthesize exit from unreachable IPC, missing heartbeat, or a timeout. Stale replies cannot issue lifecycle decisions on behalf of a different generation.
- Before acting on a queued dispatch, recheck profile/session identity, lease, existing authorization, workspace/window consent and live privacy/security policy. This module selects only an opaque job ID. Persist outcomes and deduplicate external requests separately in ComGu's Job Engine, and use trusted acknowledgements to map actual backend behavior to `Completion` (including `Unknown` rather than guessing). No provider fallback is implemented. Neither the queue nor its generation counter survives process restart; adapters must not reuse old callbacks as authority in a fresh coordinator.
- Retire a driver gracefully via the authorized owned-process layer. No escalated/unowned termination, credentials, public services or remote endpoints are implied. A failed stop blocks another instance until the trusted owner proves its previous instance cannot still execute. Actual PID/handle cleanup, IPC/readiness handshake, platform compatibility, permission confirmation, resource measurement, restart reconciliation and unattended operation are out of this crate.

## Verified

Local Linux x64 with Rust 1.100.1, no dependencies. `cargo fmt --all --check`, `cargo test --offline --locked --all-targets` (18/18 synthetic deterministic tests) and `cargo clippy --offline --locked --all-targets -- -D warnings` passed. Tests cover lazy startup/coalescing, FIFO/bounds/exclusivity, idle and new work races, late generations and deadline, cancellation including unknown and hard deadline before delayed Tick, runtime fault quarantine and confirmed exit, failure/backoff, unresolved stop, shutdown, and input bounds. Nothing was benchmarked; live CUA/API/GUI, minimum-supported Rust and other OSs remain **NOT_RUN**. No release gate is added. This audited source is in the native workspace; no driver process or production adapter is wired. Build output is never part of the release from this crate.
