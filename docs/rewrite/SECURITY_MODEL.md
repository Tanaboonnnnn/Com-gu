# Security invariants

- Keep ComGu's auth and constrained IPC authoritative; no raw CUA or per-provider
  control API is forwarded. Discovery is not authorization.
- Canonical workspace roots, operation-time authorization and revocation must
  apply to every file and system-call path. A PTY, cwd, or Job Object alone is
  not workspace confinement. Never fall back to an unrestricted shell.
- An exact-window GUI grant is checked again before actions; no action is
  automatically replayed if its result is unknown. CUA is not a reason to relax
  target, identity, consent or platform checks.
- Credentials belong to the approved profile and OS account. No credentials,
  internal addresses, screenshots or real profiles in tests, logs or public history.
- Pin binaries and verify their provenance and notices before use. No automatic
  provider, telemetry, browser, or update egress from the GUI adapter.
