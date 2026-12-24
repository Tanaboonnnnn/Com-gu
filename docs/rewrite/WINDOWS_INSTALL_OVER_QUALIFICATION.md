# Windows x64 v4.1.7 install-over qualification plan

**Scope:** build-only design and a host-independent synthetic receipt contract.
No executable NSIS candidate, release workflow, installer, Win32 command, migration, registry writer or runtime smoke is added here. No new release gate. Existing release and security policy apply.

## Verified inputs and boundaries

- Dev baseline: `0861185bb6db507b0c00d734e721ed714c65b70b`. CI
  [50826934759](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50826934759)
  built a 1,810,432-byte x64 side-by-side MSI and verified its embedded PE
  against the same job's 5,492,224-byte link. Zero retained artifacts. Its
  separate MSI identity, lack of actual execution and disabled ICE check do
  not qualify NSIS, install-over, launch or migration.
- v4.1.7 [source pin](https://github.com/Tanaboonnnnn/Com-gu/tree/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6)
  uses Electron NSIS same-user scope and app GUID
  `9015b47f-b2d6-5ad6-97a3-d1b4a5e93850`. The ready
  [stable release](https://github.com/Tanaboonnnnn/Com-gu/releases/tag/v4.1.7)
  reports Windows x64 `ComGu-Setup-x64.exe`, 158,675,697 bytes, SHA-256
  `7e0f1bf95ea6b35314cc9c2cbebe9af7c5b9d88e23d37a029065545c26454188`.
  This is published metadata in this audit, not a new byte download.
- The [old smoke](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/scripts/smoke-windows-update.mjs#L253-L279)
  forced `/D` on each installer. Its PASS cannot establish discovery of the
  v4 custom destination; its named baselines also predate v4.1.7.
- GitHub [Windows hosted jobs](https://docs.github.com/en/actions/reference/runners/github-hosted-runners#administrative-privileges)
  are administrators with UAC off. Keep build/provenance/MSI and pure fixture
  tests there; do not substitute that machine or a lowered policy for Windows
  interactive/upgrade proof. No eligible separate Windows x64 guest was
  found in the authorized environment inventory. Do not send work to the
  owner's personal desktop, purchase compute, or use real accounts.

## Development sequence, no installer execution

1. Pin Tauri CLI/bundler and selected NSIS distribution, all plugins and
   rendered inputs, not only app crate `tauri=2.13.1`. Confirm no updater
   or WebView2 bootstrapper for the offline-only fixture. Adopt a minimal
   per-user Windows x64 fixture using `ComGu.exe` and platform app identity
   only after independent source review. Do not wire or compile the inactive
   sketch as currently written; both its JSON and script intentionally block it.
2. The acceptable seam in the upstream
   [Tauri template](https://github.com/tauri-apps/tauri/blob/tauri-v2.13.1/crates/tauri-bundler/src/bundle/windows/nsis/installer.nsi#L290-L354)
   is inside `.onInit` before previous-directory selection or UI pages.
   Stock lookup uses product-name metadata and the PREINSTALL hook is too
   late; copying/remapping registry metadata does not establish ownership.
   Use the known independent two-record v4 HKCU 64-bit contract and a separately
   reviewed held path/identity guard. Absent pair may mean a clean-install
   scenario; partial, foreign, competing, unsafe, or unreadable pair must
   not authorize automatic installation somewhere else. Do not execute
   `UninstallString` or try a destructive forced-path fallback.
3. The guard and coordinator are still unimplemented: bound and verify
   ordinary local, owned path/volume/generation and v4 identity; prove v4
   quiescent; stage only manifest-owned files; reject unknown occupant;
   persist non-secret pending state for interrupted program swap and two
   registration/shortcut updates. A program rollback and old profile
   snapshot remain independent, and failure must leave original profile
   untouched. Never delete arbitrary content or re-run an ambiguous write.
   Report actual rollback or a precise interruption; filesystem+registry
   changes are not one Windows transaction. No executable candidate that
   can replace v4 until this review and proof are available.
4. When permitted, a separate clean build-only job uses exact reviewed source
   and pinning to create and statically inspect an offline rehearsal candidate.
   No launch, no install, no changes to a user's files, no publish; the job
   must not change stable/release or the existing MSI lane. Record build and
   static artifact checks independently of runtime. A private artifact must
   have separately approved transfer to the qualified host.

## Future standard-user fixture, independent from build

- Qualify an isolated disposable Windows x64 OS, real interactive desktop
  session, UAC enabled, non-elevated standard user token, usable system
  WebView2, correct actual account, immutable tool/installer digests,
  no personal path or live connector. Use separate transactions for clean
  Home launch/cache lifecycle and old-profile migration; do not share a
  WebView2 user data directory.
- Install genuine v4.1.7 once in the fixture's custom path with spaces, using
  the explicit destination only to establish the baseline. Save a bounded,
  private synthetic pre-upgrade snapshot as the same user. Derive valid
  config/credential encoding from pinned v4.1.7 writer/API, including static
  test account ID, opaque test credentials, dormant routes, distinct
  Gemini/Core grants, read-only ceiling, stopped intents, terminal/history
  sentinel, and job marked interrupted. Keep all verification local; no
  activation of public Tailscale/zrok2, live OAuth, or secrets in logs. Same-user
  native-protected synthetic data, if applicable, is created by that OS account;
  never infer real secret-store compatibility from Linux fixtures, remote copy
  of encrypted bytes, or `mcp-credentials.json` presence alone.
- Invoke candidate and exact repeat **without** destination override (`/D`,
  `/R`, wrapper env or prewritten replacement metadata). Validate the separate
  GUID registration and known competitor records, exact version/hash of
  owned x64 `ComGu.exe`, same custom destination, exact two per-user local
  shortcut targets, original snapshot unchanged and stable normalized imported
  projection (ignore only reviewed incidental counters). No repeated route,
  grant, token replay or background job. Separate clean install, unknown
  metadata, corrupt credential, unavailable secure store, interruption and
  retry/not-run cases; a corrupted existing pair does not become a fresh
  route with a new credential. Use the previously reviewed read-only observer
  for selected registration/payload/link checks only.
- Roll back program using the pinned v4 package and its independent pre-upgrade
  snapshot, never on migrated/copy-unknown data. Check original binary,
  one expected registration and both links, exact dormant settings/IDs and
  old app opens snapshot only on the test user. Publish scoped
  PASS/FAIL/NOT_RUN only. Native host and shipping candidate remain NOT_RUN.

## Synthetic evidence contract

`python3 -B -m unittest discover -s scripts/rewrite/windows-install-over-synthetic -v`

The pure canary has no production callsite. It catches incomplete/out-of-order
receipts, forced candidacy destinations, duplicates, stale shortcuts, changed
original snapshot, non-idempotent imported snapshot, and wrong rollback.
Snapshot hashes are fabricated token inputs in these tests; production proof
needs independent held native observations and bounded normalized projection.
An asserted window/shortcut proof is not a WebView, shell or OS test.
