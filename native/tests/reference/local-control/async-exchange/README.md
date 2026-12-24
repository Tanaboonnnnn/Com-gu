# In-memory local-control status exchange

Standalone Rust test/reference crate, excluded from the production workspace
and app packaging. It uses the reviewed native local-control framing and Tokio
1.55.0 from the locked official registry. The library and its duplex tests
open no socket. Only the opt-in Linux development test uses the Tokio net feature.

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


The additional `linux_owned_socket` tests are **ignored in normal suites**
and use only an owned disposable directory and private, fixed synthetic
challenge. A standard native Linux test runner that permits Unix sockets may
explicitly run `cargo test --locked --test linux_owned_socket -- --ignored`.
They check one actual local status reply and same-UID refusal without the
fixture key. The fixture runs no provider, CUA, commands, or real ComGu
profile. Dot Cloud denies AF_UNIX, so this file is compiled there but the
ignored tests are NOT_RUN locally. It is not an app listener.
