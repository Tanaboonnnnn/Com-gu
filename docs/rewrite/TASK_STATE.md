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
  There is no durable storage backend yet; these are unit tests, not a restart
  or migration proof.
- Latest verified starting source: v4.1.7 `11bcbf23d30b2332483e78bbcd29b3be6cebdbb6`.
- Dependencies/blockers: Linux GTK/WebKit dev packages not present locally;
  actual Windows/macOS install, Linux desktop sessions and provider tests not
  executed. Native headless implementation can continue independently.
- Next: independent review of the transaction boundary and migration policy,
  then a real durable backend and headless harness. In parallel, develop
  synthetic migration and MCP compatibility fixtures and a repeatable static
  package analyzer. No access to live user credentials.
