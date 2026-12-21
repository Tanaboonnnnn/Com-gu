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

## Latest checkpoint

- RUNNING. The local-control fixture passed on hosted Ubuntu: an authorized
  local client received status and a same-user client with the wrong key did
  not. This fixture is not an installed daemon or remote MCP endpoint.
- Added an independently reviewed Core/Desktop discovery cache covering 13
  captured reference rows. Discovery is not authorization and does not expose
  remote transport. Gemini has a separate contract.
- Added independently reviewed Gemini receipt rules with 25 deterministic
  cases. An interrupted receipt cannot release its runner slot before verified
  settlement; a retransmit cannot start another run. This is a pure model:
  no production database, native worker, consent handler, or network is wired.
- Linux local verification: 117 workspace tests and doc tests passed, with
  two hosted-only socket cases excluded from the local count. Formatting,
  strict Clippy, the pinned RustSec audit and existing privacy and security
  checks passed. Windows and macOS for these latest slices: NOT_RUN.
- NOT_RUN: real v4.1.7 installation upgrade, credential migration, live
  provider/connector parity, GUI driver, v5 installer, and performance budget.
- Next: integrate a bounded headless status host on a disposable profile,
  keeping the profile lease and storage tied to the same proven authority.
  Native provider state, UI contracts and packaging can proceed independently.

- Three hosted native diagnostic lanes at `143f51411e586c7f90d7d81446a07fd00f6ac43e`
  passed (Ubuntu x64, Windows x64, macOS arm64). This does not execute the
  TypeScript UI reference. Its 11 synthetic tests and pinned v4 type check
  passed independently on Linux; real Tauri install, IPC and renderer remain
  NOT_RUN.
- The passive provider reference has nine passing Rust cases covering 12
  frozen projection rows. It separates legacy OpenAI/cloudflared/manual from
  Tailscale and zrok, and preserves explicit Stop as context. This is outside
  the product workspace; the classifier and its URL dependency do not enter
  the Core dependency graph. Retaining real URLs, profiles and credentials
  after upgrade remains NOT_RUN.
