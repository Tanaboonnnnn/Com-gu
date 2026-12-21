# In-memory local-control status exchange

Standalone Rust test/reference crate, excluded from the production workspace
and app packaging. It uses the reviewed native local-control framing and Tokio
1.55.0 from the locked official registry, with no socket/listen features.

Five duplex tests exercise a single status reply, denial of other intents,
discarding a pipelined/remainder request, a bounded first frame, and the two
separate cooperative read/write I/O budgets. Each timeout starts at its
operation's first poll; Tokio may allow an already-ready I/O result. This is
not a preemptive wall-clock guarantee, accept deadline, or peer quota.
Tokio test time is virtual. Linux tests in this development project ran on
Rust/Cargo 1.100.1; other toolchains and OS transport results are NOT_RUN.

Run from this directory with cached dependencies:

```sh
cargo test --locked --offline
cargo fmt --check
cargo clippy --locked --offline --all-targets -- -D warnings
```

No endpoint, current owner identity, credential access or product readiness is
created here. In-memory static fixture responses are not the full legacy
wire shape. A later real listener must own nonblocking local transport,
authenticated peer and current private profile/endpoint generation admission,
a bounded number of concurrent peers, and an accept deadline if required.
Dispose of the stream after any result; the generic function guarantees at
most one response **per invocation**, not safety if the caller borrows and
reuses it. The snapshot passed for readiness is not authority.
