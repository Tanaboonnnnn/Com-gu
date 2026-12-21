# Rewrite task state

- RUNNING: Phase 0 environment/pinned Git baseline completed. Phase 1 initial
  inventories captured by independent Core, connection and Desktop lanes.
- Phase 2: Verified Linux x64 DEB archive, hashed Windows setup reference,
  and recorded a static file/size baseline; native measurements remain NOT_RUN.
- Initial native slice: pure app Durable Run transition logic. RED showed four
  expected failures; GREEN now has five passing tests on Debian 13 x64.
  No storage, IPC, CLI, OS calls, or active replacement runtime yet.
- Added the transaction boundary with an injected test sink: no publication
  before proven commit, poison on ambiguous persistence outcome, and atomic
  expiry metadata. RED: four transaction and two clock regression failures. GREEN: eleven total tests.
  An isolated SQLite adapter now has native Debian close/reopen and rollback
  tests with a disposable v5 database. It is not wired to any live profile or
  runtime. Windows/macOS, abrupt process loss and credential migration are NOT_RUN.
- Profile ownership prototype: v5-only Unix lock relative to a private owned
  directory descriptor; local contention and owned child process-loss tests
  only. Windows, macOS, live profiles, and authenticated IPC are NOT_RUN.
- Integrated preview slices: bounded pure legacy configuration assessment
  and pure Core MCP negotiation. Verified synthetic config cases and exact
  v4.1.7 fixture-backed selected protocol outcomes; not actual import, a v5
  connector, a permission check, or a running server.
- Added a pure Core/Desktop endpoint-admission predicate (no binding or
  real auth secret I/O) against the pinned scope contract, and a Linux
  synthetic SQLite abrupt-child-loss test with real pre-commit journal and
  previous committed record observed on reopen. These do not establish
  full IPC authentication, old-profile migration or power-cut durability.
- Added an approved-FD Linux bounded raw read candidate, not the public
  File/MCP adapter. Added standalone Rust synthetic migration staging and
  rollback proof outside the production workspace. Installed same-account
  migration, power-loss, real provider and other OS results are NOT_RUN.
- Latest verified starting source: v4.1.7 `11bcbf23d30b2332483e78bbcd29b3be6cebdbb6`.
- Dependencies/blockers: Linux GTK/WebKit dev packages not present locally;
  actual Windows/macOS install, Linux desktop sessions and provider tests not
  executed. Native headless implementation can continue independently.
- Next: independent review of the isolated storage backend and prepare a
  headless harness with profile ownership and supported local IPC. In parallel, develop
  synthetic migration and MCP compatibility fixtures and a repeatable static
  package analyzer. No access to live user credentials.
