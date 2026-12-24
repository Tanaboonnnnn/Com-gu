# Phase 15: native synthetic v4 settings import and first-launch read-back

**Test-only Linux fixture.** This runs actual migration and a separate native
read-only process against private disposable generations, not an assessment
mock. It extends the already independently reviewed fixture writer adopted at
`dd8ffee` (`native/tests/reference/migration/rust-driver`; original writer
SHA-256 `4cfc8cc215d52b9800c9d7a1d3ea7f2808d2f63f2dce2b445f19bf784ed8b1d8`).
The isolated working copy has no production registration or publish step.
For adoption, extend the existing repository fixture driver and reuse the
repository's already reviewed migration assessor rather than vendoring a
second product crate, Cargo cache, generated case or binary.

## Pinned source evidence

- [v4.1.7 config layout and scope](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/config.ts#L1-L7):
  `config.json` is the nonsecret settings file; the UI and roots are typed.
- [Root schema and enabled default](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/config.ts#L129-L145)
  and [independent Gemini selection](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/mcp/kernel.ts#L740-L765):
  absence of `enabled` means enabled for v4 Core; explicit disabled and Gemini
  choices are not collapsed into one bit. A legacy missing Gemini mode is an
  unverified label here, not a route.
- [UI and separate read-only field with defaults](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/config.ts#L203-L236):
  missing theme defaults dark, missing locale English, missing screenshot
  privacy false. Explicit light/Thai/privacy and required minimize-to-tray
  are kept. Saved auto-connect is inert: `providerActivation=not-activated`
  even when old preference was true. No values are wired to runtime policy.
- [v4 userData and vault coupling](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/migration.ts#L4-L36):
  old Electron assumes the userData boundary and an independent
  secrets artifact with OS/store coupling. The harness's `profileId` is
  an opaque **fixture identity** bound to the generated case name, not a v4
  UUID, login, OS principal, or proof of same-account production migration.

## Real transaction and read-back scope

1. Generated owner-private fixture + exact pinned reference + typed marker must
   agree on profile identity. In this new mode only the exact two checked-in
   synthetic inputs qualify: the already pinned `v4-settings.json` bytes and
   separately named `v4-defaults.json`, a v4-valid omitted-default control.
   Arbitrary, unknown, malformed or edited policy is recovery/refusal before
   any backup generation, not silently interpreted as fresh settings.
2. Reuse the approved nonblocking directory flock and bounded non-follow
   descriptor I/O with 0700 owned directories and regular single-link 0600
   payloads. Migrate/reconcile hold exactly one no-follow legacy directory FD
   beneath the locked fixture root for each operation. Source reads and
   rechecks use that FD, and at the stated checkpoints the anchored name must
   still identify the same owned private dev+inode. Equal bytes in a different
   source directory do not pass that in-operation check. Only
   `legacy/config.json` is opened in the new mode, never other source leaves. The backup contains just the original exact
   nonsecret fixture. Its test data contains invented identifiers, not live
   credentials. Destination contains only typed inert settings (no raw root
   path, grant ID, executable location, provider token, route URI or job).
3. Preserve source untouched, copy into private backup/staging, verify exact
   bytes, synchronize, promote with same-directory `RENAME_NOREPLACE`, then
   journal Commit. A short write cannot produce a readable generation and a
   process exit after promotion is reconciled from the existing bytes without
   replay. Configuration simply records preferences; no action is invoked.
4. A different native process runs `readback` using the same fixture flock.
   Only a committed journal and typed generation matching the exact private
   backup and its fixture identity can load. Read-back is independent of the
   legacy directory after commit. A retired or unpromoted-staging sibling makes
   committed read-back and repeat fail rather than exposing ambiguous settings.
   Repeat import observes the same generation. Rollback retires the verified
   generation with backup preserved; it stays
   unavailable to read-back and another launch does not reimport, even with
   the disposable legacy directory offline. Recovery tests also exit after
   retirement but before journal completion. The held FD does not survive a
   crash: a subsequent reconciliation freshly opens the same marked case's
   source and verifies exact bytes against its private backup; no durable
   cross-process legacy inode provenance or hostile-writer protection is claimed.
5. The accepted headless owner uses a distinct ProfileLease and purpose-built
   status transport. This uses the reviewed staging file-backed state and its
   identical lock for import and read-back instead of claiming authority across
   those two different locks. There is no production headless IPC extension.

### Earlier synthetic marker

For the original `synthetic-only` test-driver marker (not a ComGu product
contract), new/pending migration still requires the source directory and the
same held FD. A valid committed repeat, rollback of committed state and
rolled-back repeat deliberately do not require the source directory to stay
online. The old marker cannot use the new typed read-back command. An explicit
subprocess regression covers both missing-source and legacy-offline outcomes.

## Evidence and reproduction

Run on the disposable Linux checkout with Rust/Cargo and pinned cached
dependencies. The native held-source regression leaves its private generated
fixture under the ignored test anchor for checkout teardown; it does not
unlink any pathname or lock as part of Rust teardown. Verified on Dot Linux
x86-64 with Rust/Cargo 1.100.1:
```sh
cargo fmt --check
cargo build --locked --offline
python3 -B harness/staging-acceptance/test_profile_readback.py
COMGU_STAGING_TRUST_TEST_DRIVER=1 \
COMGU_STAGING_TEST_DRIVER="$PWD/target/debug/comgu-test-staging" \
python3 -B harness/staging-acceptance/test_acceptance.py
cargo test --locked --offline
cargo clippy --locked --offline --all-targets -- -D warnings
```

RED for this correction: the prior committed-with-retired fixture incorrectly
returned settings rather than exit 3. GREEN: 12 cross-process/settings tests
(the original 9 plus contradictory evidence, offline rollback and explicit
old-marker terminal behavior), 20 prior
staging tests (including harness controls), and 1 native held-source directory
identity regression with an equal-byte synthetic replacement. Formatting,
locked/offline build and strict clippy passed. Faults are synthetic process
exit and deterministic short-write injection, not
power-cut/ENOSPC. All paths used by the runner stem from its own build/worktree
fixture anchor and test names; no actual app profiles are consulted.

**NOT_RUN**: packaged app/first-install or upgrade, real profile discovery and
stable same-user identity, real-v4 application lock coordination, secrets
safeStorage/DPAPI/keychain, tunnel/URL reservation, live authentication,
unknown feature policy, actual permissions/grants, other platforms and device
power failures. No auto-reauth, rotation, endpoint wake, capability activation,
release gate, public contract or production migration claim.


## Disposable owner presentation

The independently reviewed Linux-only `owner-view` fixture goes one step
past read-back. It hands three finite display settings (theme, locale and
minimize-to-tray) to a separately leased, status-only subprocess over a
dedicated anonymous pipe. It authenticates the synthetic local status
exchange and stops and reaps only its own child before publishing. The
migration lock remains held until the verified display line is atomically
written, including under backpressure. Rollback can proceed after that
write, before the receiver reads; a later request after rollback is refused.

This adds no setting to the public wire, launches no GUI and does not enable
connectors, credentials, routes, grants or filesystem access. The launcher
must provide a dedicated result writer because the fixture configures its
open file description as nonblocking. The bounded I/O clock is cooperative,
not a guarantee against filesystem/kernel stalls.

After the locked/offline build above, run
`python3 -B harness/staging-acceptance/test_owner_presentation.py` in this
directory. Ten additional subprocess cases cover the typed payload, separate
owner lease and migration lock, rollback exclusion during backpressure,
missing backup, input EOF and readiness timeout. The generated disposable
cases stay ignored; real profile, vault, installers and providers remain
NOT_RUN.
