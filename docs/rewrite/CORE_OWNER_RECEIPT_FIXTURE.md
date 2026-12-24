# Linux owner with a synthetic job-log page

This is an internal proof of composition, not a public method, authorization
adapter, profile importer, daemon, startup change, or live Gemini connection.

The existing owner worker holds the real synthetic `ProfileLease` until its
drainer is joined. A Linux `cfg(test)`-only mailbox variant asks the existing
Gemini receipt planner for one page of **synthetic range metadata**;
both the receipt and the range are fabricated in memory. It goes through the
existing shared credits and eligible worker. Regular builds and other OS
builds have no such request or registry input. The receipt dependency is a
Linux dev dependency and is absent from the normal owner dependency graph.
No real profile selection, data storage, status wire change, process
execution, log bytes, OS credential access, Tailscale/zrok, user files, or
network path is exercised. Health still reports storage `NotOpened`.

The fixture checks that health and synthetic receipt work use the same
bounded mailbox, admitted work drains, and an exited worker's returned lease
continues to block a competing owner until the actual join. It also checks
operation and receipt scope before an invalid cursor can reveal its error,
and that the regular successor fixture cannot obtain the previous in-memory
receipt after reacquisition. It proves neither live grant enforcement nor
any product transport/persistence contract, and treats parser-level
`INVALID_ARGUMENTS` as separate from this registry's `JOB_BAD_CURSOR`.

Use a fresh **disposable Linux test workspace** and a current-user-private
empty directory; never point the fixture at an application profile. The
existing test helper deliberately does not unlink lease locks. Dispose of
only the test workspace at the end of the test run. From `native`:

```sh
fixture="$(mktemp -d -t comgu-owner-test.XXXXXXXX)"
COMGU_RUNTIME_OWNER_FIXTURE_ROOT="$fixture" cargo test --locked --offline \
  -p comgu-runtime-owner --lib -- --ignored --test-threads=1
```

Normal tests leave all real lease exercises ignored. On Debian x64, pinned
Rust 1.100.1, the explicit synthetic lease run passed **9/9** (including both
new cases); default invocation separately passed two compile-fail doctests
and did not execute those nine cases. Formatting, locked offline Clippy,
non-test compilation, and normal dependency graph check passed. No platform
or release gate change. Native runtime on Windows/macOS, public MCP,
ownership of an actual user's install, and reading real log content remain
**NOT_RUN**.
