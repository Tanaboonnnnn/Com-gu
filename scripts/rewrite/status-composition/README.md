# Linux native socket-birth revision (synthetic fixture only)

Hosted Ubuntu run 50756745284, job 156626090189 reached named AF_UNIX bind, but the
previous fixture's directory-relative no-follow socket chmod failed with errno 95.
This revision changes **only how the test fixture creates the socket node**. It
does not relax the expected 0600 mode, trust a symlink, run a production listener,
load any credential, or touch known profiles.

A dedicated Linux test executable accepts only fixed synthetic scenarios,
creates and verifies a fresh private 0700 fixture beneath its build-time test
directory, then calls `umask(0177)` before creating a Tokio runtime or status
worker. The parent test harness never mutates its process-global mask.
[Linux unix(7)](https://man7.org/linux/man-pages/man7/unix.7.html) documents
the pathname socket creation permissions and [umask(2)](https://man7.org/linux/man-pages/man2/umask.2.html)
documents the process-local mask and relevant ACL behavior. On standard Linux
permissions the socket is born `0777 & ~0177 = 0600`. The test does not assume
that calculation overrides an inherited ACL or arbitrary filesystem: it
requires **actual** 0600 mode, same owner UID, socket type, single link and
recorded inode, before any accept. Unexpected mode/identity fails closed;
no chmod is called and no fallback touches a symlink. The guard refuses an
occupied pathname. It only removes its observed, same-identity fixture node.

The child gets no profile path, command, secret, or credentials from its caller.
The approved status host and authenticated parser are byte-for-byte copied
within the sibling fixture; only the test adapter/entrypoint changed. Correct
synthetic challenge and same kernel UID are still required. Only status is
admitted; owner shutdown is local and joined after the exchange, no signals
to unowned processes. The parent watchdog handles only its dedicated test child.

## Verify

On Linux with a qualified private filesystem and OS pathname socket support:

```sh
cargo fmt --check -p comgu-status-composition
cargo test --locked --offline -p comgu-status-composition --test status
cargo test --locked --offline -p comgu-status-composition --test status -- --ignored --test-threads=1
cargo clippy --locked --offline -p comgu-status-composition --all-targets -- -D warnings
```

The explicit ignored suite includes two **raw pathname** cases, correct and
wrong challenge. They cannot pass without actual bind, mode+owner+inode
verification, accept, and the expected reply and cleanup. Native errors fail
the cases, never convert to pass. The occupied-path control and socketpair
case are separate and do not qualify pathname support. The default child
`mode-check` creates an ordinary fixture file using mode 0777 to prove the
dedicated process's mask has the expected 0600 effect; not a socket substitute.

Dot Cloud: original four composition tests plus dedicated-mask control PASS
5/5, occupied-path nonreplacement and unnamed kernel socketpair PASS 2/2.
Both raw pathname cases remain **NOT_RUN past setup** on Dot Cloud due to
AF_UNIX pathname bind EPERM, which precedes any accept or mode verification.
A hosted Ubuntu rerun is needed. No product IPC, live account, permission
expansion, or other-OS correctness is claimed. No new release gate.

For pathname cases use a short trusted checkout and the existing fixture scope. The hosted probe checks that only the tracked marker remains afterward; the helper's directory cleanup alone is best-effort.
