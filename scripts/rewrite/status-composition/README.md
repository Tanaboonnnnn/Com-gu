# Disposable authenticated status composition

This isolated fixture combines the exact approved **status-only host** source,
the pinned `ProfileLease`, and the authenticated framing from
`d9d11af7b53102fc3f272144c8043a2f2fdc6edc`
(`native/crates/comgu-local-control/src/lib.rs`). Neither accepted component
nor the existing async-exchange reference is edited. No production program
depends on this crate. Only synthetic challenge values, no real credentials,
product state, DB, public listener, provider, or process signals.

## Contract

One connection, one bounded authenticated frame, one response, then transport
close. Read, status ticket and reply share a single **2-second** exchange
budget, not sequential 2-second windows. Host status uses a deliberately short
in-process synchronous wait (up to 100 ms within that budget), no detached
waiter or service thread. This is not a hard realtime guarantee or a model for
an async multi-client runtime. The socket fixture separately bounds accepting
its one peer to 2 seconds.

The pinned authenticator admits a vocabulary, but this wrapper selects only
`Status`. Known challenge + non-status (including `shutdown`) is denied and
never requests a host ticket. Correct challenge + admitted peer may get the
live owner's `Held / NotOpened` observation, not a promise of application readiness
or persistent status. The **fixture owner** closes the listener and accepted
stream, removes only its verified socket node if one exists, and then invokes
local host shutdown and joins before dropping its lease. No PID lookup/signal.

## Evidence

| Case | Dot Cloud Debian x86-64 |
|---|---|
| In-memory transport composed with real status actor + actual kernel profile lease: one response, auth and method denial without consuming the host slot, slow read and write deadline | PASS 4/4 |
| Unnamed Linux kernel Unix socketpair, kernel peer UID on both ends, one status, joined local shutdown/reacquire | PASS |
| Already occupied fixture pathname rejected by no-mutation preflight; original marker identity and bytes unchanged | PASS (preflight, not successful bind) |
| Native pathname positive status and same-UID wrong-challenge roundtrip | NOT_RUN past setup. Both explicit probes returned EPERM at AF_UNIX pathname bind before socket chmod, accept or peer/admission. The ignored hosted tests were not changed to pass or weakened. |

Rust/Cargo 1.100.1; locked offline build and strict clippy, formatting PASS.
Test-first initial RED was missing composition API. Test cases use private
disposable directories, with no products or data restored. No other OS tested.

## Hosted Linux qualification (explicit only)

From this directory with pinned deps cached:

```sh
cargo fmt --check -p comgu-status-composition
cargo test --locked --offline -p comgu-status-composition --test status
cargo test --locked --offline -p comgu-status-composition --test status -- --ignored --test-threads=1
cargo clippy --locked --offline -p comgu-status-composition --all-targets -- -D warnings
```

The last explicit test run includes the socketpair, occupied-path control,
and both pathname roundtrips. Do not run it on an existing profile or interpret
ignored cases as successful. Use a short trusted checkout path so the exact synthetic socket pathname fits
the Linux Unix socket address limit; do not bypass the guard. A suitable host needs Linux Unix pathname sockets
and anchored no-follow permission adjustment inside the short private fixture
directory. At bind, refuse any existing pathname. Verify current UID, socket
type, single link, same recorded inode, and mode 0600 after directory-relative
no-follow restriction; admit the same kernel UID before framing. Do not relax
these checks, use a public endpoint, or unlink an unexpected replacement.
After closing the accepted stream, cleanup verifies the recorded node and
profile identity before unlink; the profile guard deletes only the known
private lease file and its own empty directory, never recursively.

This standalone workspace references the checked-in status worker, lease and
authentication framing. Adoption checked source bytes against the independently
reviewed copies. No source is duplicated.
The fixture assumes a controlled private test namespace, not protection against
hostile concurrent same-account mutation or an authorization proof for real
profile path binding. Product local IPC, actual user pairing, durable state,
cross-platform behavior, and stable release parity remain NOT_RUN.
