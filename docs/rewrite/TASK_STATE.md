# Rewrite task state

- RUNNING: Phase 0 environment/pinned Git baseline completed. Phase 1 initial
  inventories captured by independent Core, connection and Desktop lanes.
- Phase 2: Verified Linux x64 DEB archive, hashed Windows setup reference,
  and recorded a static file/size baseline; native measurements remain NOT_RUN.
- Initial native slice: pure app Durable Run transition logic. RED showed four
  expected failures; GREEN now has five passing tests on Debian 13 x64.
  No storage, IPC, CLI, OS calls, or active replacement runtime yet.
- Latest verified starting source: v4.1.7 `11bcbf23d30b2332483e78bbcd29b3be6cebdbb6`.
- Dependencies/blockers: Linux GTK/WebKit dev packages not present locally;
  actual Windows/macOS install, Linux desktop sessions and provider tests not
  executed. Native headless implementation can continue independently.
- Next: review the projection; verify Cargo formatting/lints; add fixture-backed
  storage transaction tests and commit-before-publication, then build the first
  headless harness. Develop migration via synthetic profiles in parallel without
  attaching the user's live credentials.
