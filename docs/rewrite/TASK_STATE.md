# Rewrite task state

## Current handoff, 2026-12-23 12:26 ICT (UTC+7)

**RUNNING on dev; no v5 release.** Branch: `rewrite/v5-native`. This handoff
snapshots dev at [01b491e](https://github.com/Tanaboonnnnn/Com-gu/commit/01b491e010c12d6a63740080cd3034d43a24022b).
First-release scope is a clean, separate Windows x64 install and Ubuntu 24.04
amd64, tracked independently. Keep v4 and its data intact; install-over and
automatic migration are deferred. [v4.1.7](https://github.com/Tanaboonnnnn/Com-gu/releases/tag/v4.1.7)
remains the published stable release. There is no v5 download.

### Verified checkpoints

- **PASS, hosted native checks:** [51235317045](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51235317045)
  at `b75a45d25da2886d6738a6595a43b5a646783332`. Format, locked workspace
  tests and Clippy passed on Windows x64, Ubuntu x64 and macOS arm64. The
  Windows Core connector-owner cases passed **4/4**, covering only the
  local record, duplicate Prepare, Verify and teardown behavior in fixtures.
- **PASS, Windows Workspace Preview fixtures:** [51231061616](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51231061616)
  at `b4ddad7df62ec9b77940f004ca6391b2c89f634d`, **2/2** for allowed file and
  line bounds and literal text selection. This is not a native UI or live
  file test. A v4.1.7 parity fix for one leading UTF-8 byte-order mark (BOM)
  is pending independent review; not merged, compiled or tested.
- **PASS, Windows same-job static MSI readback:** [51240325051](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51240325051)
  at `5794b5f9b7fae92880267f0c05f484effaceb916` checked both Core and Home
  payloads. MSI: **2,121,728 bytes**, SHA-256
  `440f322aa6b37911672243186bede45fb4b2840945b0d0964b51d16476dfcd19`.
  Zero retained artifacts. ICE validation, ordinary-user install, first
  Setup, restart and actual Core/Home pairing remain **NOT_RUN**. See the
  [conditional first-launch guide](../../native/packaging/windows-v5/README.md).
- **Ubuntu desktop blocked; Ubuntu package work is metadata only:** the
  [draft package roles](../../native/packaging/linux-v5/ubuntu24-amd64/README.md)
  do not admit either executable. Hosted CI saw seven missing GTK/WebKit
  prerequisites in its `pkg-config` view. The
  [signed Noble input run](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51074785643/job/157704295604)
  verified 425 package payloads, then refused the bounded supplemental
  download. That is not a completed build-input closure or a runtime
  `Depends` list. Native Ubuntu GUI link, packaging and install are **NOT_RUN**.

### Resume here

1. Independently review the Preview BOM change; if it passes, update only
   affected source digests and run the existing focused GitHub native checks.
2. Continue the actual Windows fresh Setup and same-account Core/Home startup
   path. An ordinary-user hosted proof is still missing; static MSI and
   dormant connector state do not establish live MCP or provider readiness.
   Preserve the ChatGPT, Dotmai and Gemini contracts and OpenAI tunnel,
   Tailscale and zrok2 ownership without adopting old routes or credentials.
3. For Ubuntu, resolve the signed build-input blocker within the approved
   scope, then qualify real Desktop and Core roles and derive their runtime
   dependencies. Do not rerun the held APT path or package a link diagnostic.
   Before Tauri builds the base WebKit context, require an explicitly
   pre-admitted v5-only data/cache location separate from v4. If admission
   fails, refuse without falling back to a default or legacy location.
   This is a design requirement, not runtime proof or launch approval.

Use approved GitHub Actions only for builds and tests. No paid services.
Skip checks needing the owner's computer or external account and record them
as **NOT_RUN**, not **FAIL** or **PASS**. Do not add release gates. No owner
action is needed for current dev work.
Windows artifact retention, distribution and publication are on hold: notify
the owner before any Windows release and wait for their remaining release
instructions and explicit approval. Do not change stable or publish v5.

## Historical checkpoints

The entries below record earlier states; they do not supersede this handoff.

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

## Latest checkpoint, 2026-12-21

- **RUNNING** on the development branch. Latest verified native CI source:
  `37d89628c3c2bbc1697dfe1b2c0c3a77857a3ddc`.
  [Opt-in CI](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50757878069)
  passed on Ubuntu x64, Windows x64 and macOS arm64. On Ubuntu the composed
  disposable status worker passed five normal and four explicit cases,
  including correct and incorrect credentials over a real owned filesystem
  Unix socket, `0600` at creation, verified cleanup, and joined lease release.
  The earlier host error was specific to the fixture's post-bind permission
  change; the replacement does not lower socket permissions.
- Selected MCP `initialize` and `tools/list` observations matched six
  v4.1.7 projections on Linux loopback and fragmented streams (legacy SSE,
  modern JSON). No tool was invoked. Names and fixture descriptors are not
  auth or live connector parity. Discovery has 13 independently captured
  reference rows; the Gemini receipt model has 25 deterministic cases,
  but is not backed by a production runner.
- Passive provider references cover legacy Core modes, Tailscale Serve shape
  and zrok2 Stop intent (9 + 10 synthetic tests). No provider was contacted
  and no connection, grant, URL or profile was changed. The packaging and
  migration inventory separates installer identity, old settings, vault
  identity, Gemini receipts and OS-owned provider registrations.
- The Linux descriptor-bound synthetic snapshot passed eight interruption
  and format cases. Safe behavior on uncertain outcome and the same-directory
  publication were tested in an isolated fixture, not an OS-vault import,
  existing job database or real power loss.
- Tauri read-port synthetic tests: 11/11 and pinned v4 type check. The separate
  shell [lock-only probe](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50755944350)
  produced a verified public lock (368 all-target rows). No native GUI build
  or runtime. Target archive/license inventory has 12 synthetic passes;
  exact Linux target fetch and native setup are still pending. See the
  [pinned upstream Cua Driver review](CUA_UPSTREAM.md), not a backend choice.
- **NOT_RUN** for an actual v5 install/upgrade/rollback, copying real user
  settings or credentials, GUI/native Tauri, live connectors/providers,
  production file/terminal authority, full performance budgets or RC.
- Next: qualify the narrowly scoped native file read and real headless
  integration; verify the exact Linux Tauri archive closure with approved
  source and scratch restrictions before a separate no-publish shell build.
  No user intervention needed at this checkpoint.

## 16:05 ICT checkpoint

- **PASS (candidate metadata only):** [GitHub Ubuntu x64 CI 50766064263](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50766064263)
  at `19ec8414c79981faee2ee40c9091fac71ae2b420` verified 367 archives and
  selected 251 Linux dependency identities using the exact lock and preexisting
  pinned toolchain. The two-file receipt and its GitHub ZIP digest were
  independently downloaded and verified. This does not verify an app build,
  kernel isolation, canonical graph equivalence, or redistribution.
- **PASS (disposable Linux migration):** [43 tests](https://github.com/Tanaboonnnnn/Com-gu/commit/4da0a9ceb902cfa06853fbf2542a34a223957671).
  An independently leased process takes only the three display preferences;
  rollback cannot overtake the atomic output. No real installed v4 profile or
  credentials were used. No installer, real upgrade, or release.
- Next: find a supported runner with the necessary pre-provisioned desktop
  dependencies for a separately reviewed, locked shell build. Separately prove
  a disposable packaged-origin v4 capture before claiming upgrade behavior.
  Keep Windows sandbox and connector authorization unchanged.

## Earlier development checkpoint, 2026-12-22 ICT

- **Current state:** Development source verified; production MCP file authorization and release qualification remain **BLOCKED**. Latest verified dev commit: [`2615495fcf692f6b9ef9f473ea92b88a4cf8d996`](https://github.com/Tanaboonnnnn/Com-gu/commit/2615495fcf692f6b9ef9f473ea92b88a4cf8d996). No downloadable v5 release; [v4.1.7](https://github.com/Tanaboonnnnn/Com-gu/releases/tag/v4.1.7) remains the published stable release.
- **PASS (author-local synthetic):** [`b4ea3ac9e7f4dacc80096bc2cbc39f8ad93c04a0`](https://github.com/Tanaboonnnnn/Com-gu/commit/b4ea3ac9e7f4dacc80096bc2cbc39f8ad93c04a0), **5/5**, adds detached normalization of already-decoded Core `read` arguments, not a parser, route, permission grant or filesystem call. `2615495`, **7/7**, adds a Linux-only developer fixture: one in-memory legacy request reaches a bounded descriptor read of a disposable file; refusals enter no read, and revocation after reading withholds the result. It matches a selected v4 result projection, not full HTTP, auth or tool parity. Both changes received independent exact-source review and GitHub byte verification; these two counts are not hosted CI.
- **Historical PASS only:** [50881163302](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50881163302), at `f5b3bb4e7f16625bb12f81acf0e4939fd8399a82`, passed the opt-in native prototype checks on Linux x64, Windows x64 and macOS arm64. This predates both commits above and does not qualify the current product or installer.
- **FAIL (Ubuntu metadata projection):** [50899073383](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50899073383/job/157114583245) verified size and SHA-256 of all six pinned Noble index inputs before the parser rejected a record (`INDEX_LINE_INVALID`). No projection receipt or verified package closure. Isolated APT/package staging and Linux native link/launch remain **NOT_RUN**.
- **Windows:** [50826934759](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50826934759) built and statically verified a side-by-side MSI rehearsal. This was not an update installer. Actual Windows v5 install, install-over, rollback and retention of existing settings are **NOT_RUN**. Real credential/profile migration, live connector/provider integration and production Core reads are **NOT_RUN**.

**Then-next plan (historical; the initial release scope is updated below):** Establish the real local, owner-bound selected-root approval issuer and an authenticated Core peer/response boundary before wiring any file request. Review the exact Ubuntu parser rejection before any new metadata run; qualify the signed closure and a separately isolated build path before linking. For Windows, qualify a team-owned disposable UAC-on standard-user host and separately reviewed install-over candidate before testing synthetic predecessor data. No stable or release changes.

## Earlier development evidence checkpoint, 2026-12-22 ICT

- **RUNNING; release not ready.** Latest verified dev source:
  [`e35e4ed`](https://github.com/Tanaboonnnnn/Com-gu/commit/e35e4ed199c504fdd059de056079df92ef28ea9a).
  Latest hosted native probe: `7fe26d5`, on Linux x64, Windows x64 and
  macOS arm64. These are development checkpoints, not a v5 release.

### Verified evidence

- **PASS (hosted native probes):** Gemini receipt status
  [50974545267](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50974545267),
  Start commit proof
  [50978940345](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50978940345),
  Cancel commit proof
  [50980433057](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50980433057),
  SQLite batch staging
  [50981816925](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50981816925),
  snapshot decoding
  [50983321793](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50983321793)
  and log receipt generation
  [50984494609](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50984494609).
  These exercise receipt and in-memory storage behavior, not a live Gemini
  connector, profile database recovery or runner ownership.
- **PASS (hosted native probes):** detached program-byte integrity checks
  [50986730147](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50986730147)
  and pure Windows registration report decoding
  [50988693706](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50988693706).
  This is not evidence of an installed program's identity or a live registry
  observation.
- **PASS (standalone Node fixture only):** Tauri read-port reservation at
  `e35e4ed`, 15/15. Strict TypeScript checking, hosted tests for this fixture
  and real Tauri IPC are **NOT_RUN**. The existing native probe does not
  execute the standalone fixture.
- **Historical PASS (Windows x64 compile/link only):**
  [50877307651](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/50877307651/job/157039489114)
  at `e8af1cd` compiled the same checked Windows Home app inputs now on dev.
  The build staging checked the actual app inputs, while the graph witness
  still carries an older source-manifest digest. This is not current graph
  attestation, an app launch or an install-over; no artifact was retained.

### Current first-release scope and remaining work

- **RUNNING; no v5 release.** Latest verified development source for this
  checkpoint: [`76f0864`](https://github.com/Tanaboonnnnn/Com-gu/commit/76f0864697d89ceb99f735509e7c10bf219e1088).
  This verifies the source revision, not a packaged build, install or runtime.
  [v4.1.7](https://github.com/Tanaboonnnnn/Com-gu/releases/tag/v4.1.7) remains
  published stable.
- **First checkpoint: clean Windows x64 installation.** Install v5 separately,
  with its own installation, configuration, credential and runtime state. Leave
  the installed v4 and its state intact. Verify the real packaged native UI
  and native Core work together through authenticated local IPC. Complete
  explicit one-time setup, then verify v5 reuses its own approved settings and
  connections after a normal v5 restart. A static build or ownership fixture
  alone does not establish this behavior.
- **Deferred for the first release:** installing over v4, automatic settings
  or credentials migration, and qualification against a v4 predecessor.
  These are out of the initial clean-install scope, not new gates or a
  **PASS**/**FAIL** result. Actual install-over and automatic migration remain
  **NOT_RUN**. The earlier migration and installer evidence above is unchanged;
  it does not qualify the clean install. No tests on the user's computer.
- **Supported connection contracts remain in scope.** Preserve MCP schemas,
  authentication and permissions for ChatGPT, Dotmai and Gemini, and the
  supported OpenAI tunnel, Tailscale and zrok2 provider paths. Fresh setup
  establishes only v5-owned state with explicit authorization; it must not
  adopt, restart, rewrite or remove another instance's provider routes or
  reservations. In the
  [pinned v4 Tailscale shared-route implementation](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/gemini-path.ts#L19-L55),
  shared HTTPS 443 uses `/comgu`,
  `/.well-known/oauth-protected-resource/comgu/mcp`, and
  `/.well-known/oauth-authorization-server/comgu`. Serve/Funnel visibility
  applies to the HTTPS host and port, not an individual mount. Refuse conflicting
  or unproven ownership of the mount group or port mode, including a private
  Serve port that would become public. Refuse an incumbent or unproven zrok2
  reserved name without modifying or claiming it. Keep provider identity and
  existing routes unchanged on refusal. This describes expected isolation,
  not live provider evidence or a new release gate.
- **Ubuntu desktop: BLOCKED on hosted CI.**
  [51074785643](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51074785643/job/157704295604)
  verified 425 signed Noble package payloads; the separate size-limited
  stock APT download for the supplemental `base-files` witness stopped with
  `SIGXFSZ`. The failing file is not known. Complete private layout, a native
  Home link/launch and Linux packaging are **NOT_RUN**. Linux headless CI
  remains independent. Do not rerun the held host APT provisioning path.
- **Next:** Advance the real Windows x64 clean install and one-time setup
  through independently reviewed development-branch work and hosted CI.
  Keep authorization and connector compatibility intact. No stable branch or
  release publication change.
