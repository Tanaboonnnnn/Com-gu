# Native staged profile writer checkpoint (Linux synthetic only)

An isolated Rust test executable, **not** a shipped importer. It moves an inert validated
fixture generation through a real private backup, journal, same-directory atomic promotion,
reopen/reconcile, retirement, and rollback. No service, legacy application, vault, keychain,
OAuth, credentials, real account, connector or network is invoked.

## Reproduce

On Linux with the pinned dependencies and Rust available:

```sh
cargo fmt --check
cargo build --locked --offline
COMGU_STAGING_TRUST_TEST_DRIVER=1 \
COMGU_STAGING_TEST_DRIVER="$PWD/target/debug/comgu-test-staging" \
python3 -B harness/staging-acceptance/test_acceptance.py
cargo clippy --all-targets --locked --offline -- -D warnings
```

The wrapper is a copied, narrow adaptation of the hardened staging acceptance suite. Its
default target is the Rust debug binary in this directory, not the Python oracle. Three
native-only tests extend the original 17. Expected v5 `settings.json` is the synthetic
`harness/fixtures/v5-inert-settings.json`, not the old config bytes; original bytes are
still required in legacy/backup. The suite writes all disposable cases under this
candidate's own `harness/staging-acceptance/` and deletes its own temporary cases. The Rust
binary only accepts fixture directories under that **build-time** path, with the
`.comgu-acceptance-` prefix, private ownership, and synthetic marker. Rebuild if moved.
This test binary and the Python sources do not belong in distributable app packages.

This standalone test crate uses the reviewed
`native/crates/comgu-migration` assessor directly to avoid duplicating source or
drifting its security pins. The original assessed Rust source came from branch
commit `ccff945323e1774b2289dde540de5cd1732ae081`; V4 fixture contract pin is
`11bcbf23d30b2332483e78bbcd29b3be6cebdbb6`. Both the test fixture and the
assessor are pinned to patched serde_json 1.0.157. This fixture is deliberately
not a member of the production native workspace. Its lockfile is separate.
Don't copy private cache, target, or temporary directories into a repository or package.

## Behavior verified

- Uses a nonblocking cooperative fixture-root `flock` on the open directory inode.
  Scopes legacy and v5 I/O to directory descriptors, with non-follow and same-owner private
  checks. Artifacts must be regular, single-link, 0600; profile subdirectories must be 0700.
  Input sizes are bounded, with a tighter limit for marker/route metadata. Legacy is opened
  read-only, and only four allowlisted nonsecret synthetic files are considered.
- Assesses received settings with the pinned typed assessor before creating destination.
  Raw v4 bytes, including its fabricated route, remain in the private backup only.
  Current settings contain only inert root ordinal/preferences and global read-only
  preference. Neither record contains active URL, OAuth proof, credential or writable
  authorization. The fixed synthetic interrupted event is transferred once, never executed.
- Backup is compared byte-for-byte on continuation, then staging is verified before
  `renameat2(RENAME_NOREPLACE)`. Directory/file synchronization occurs at explicit
  boundaries. Journal values are `backup-ready`, `staged`, `committed`, `rolling-back`,
  `rolled-back`. After promotion but before recording completion, a repeat observes
  the existing generation, verifies it, and finalizes the journal rather than replaying.
  An inconsistent visible generation is refused.
- It refuses an unknown fixture version, existing missing settings and malformed config,
  unreadable route artifact and competing writer. Optional absent route is labeled missing.
  A half-copied staged route cannot promote. Retired generations preserve post-import v5
  edits; repeat rollback is a no-op and repeat launch doesn't silently reimport.

## Evidence and approval boundaries

RED: before implementation, 15/17 suite cases failed with missing functionality;
the two verifier-only controls still passed. GREEN: 20/20 against the actual Rust
executable on Debian Linux x86-64, Rust/Cargo 1.100.1, Python 3.12.16; locked offline
build, fmt and strict clippy passed. The Rust crate's unit-test target currently has
no unit tests; the 20 are Python-driven Rust process/filesystem assertions and harness
controls. Fault injection exits an actual child process around committed barriers and
persists a deliberately short write; it is **not** a device power cut, ENOSPC test,
or proof against arbitrary noncooperative concurrent writers.

Do not ship the compile-path fixture gate, this test-projection schema, model journal,
or mocked activity records. Production still needs the same authorized profile/owner
identity across discovery and promotion, exclusion with the real legacy application's
lease, verified source generation/snapshot, backup/rollback policy for actual app state,
SQLite/WAL and secret-store adapters using supported APIs, packaged same-account tests,
and separate provider consent. Windows/macOS, Linux real-profile/installed v5 migration,
actual provider/OS credential behavior, and native release qualification remain NOT_RUN.
No change to release gates or claim of live migration.
