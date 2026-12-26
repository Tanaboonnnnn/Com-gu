# Rewrite task state

## 5.0.4 Classic UI candidate (2026-12-26)

**RUNNING** from 5.0.3 `4e761d7c0603f982e0e09cdae8ddf90974b45a56`. Preserve Rust/Core/CUA. See [current per-page evidence](UI_PARITY_5_0_4.md), which supersedes older UI parity assumptions. Five implementation lanes cover the renderer, protected OpenAI setup, Gemini pairing, native diagnostics/Activity, and native brand/tray/package; independent review covers source and hosted visual evidence.

Next: publish the exact candidate tree to the development branch, exercise existing hosted CI in a draft review, inspect the native PNGs and fix verified failures. No Stable release or merge authorized from this checkpoint. User-PC and live external account tests are NOT_RUN.


## 5.0.3 recovery integration (2026-12-26, source checkpoint)

**RUNNING**: based on the released 5.0.2 tree `4613d6cd0d416c8e005baef2646ceef3b89897eb`. The six recovery workstreams are integrated locally at code checkpoint `49ef462e21900cfcbf0b9e40deb0a9ac8442e659` before final source formatting and package-pin regeneration. This is not a release, CI result or claim of full v4 parity.

- Integrated: earlier navigation patterns and expandable real [Activity receipts](ACTIVITY_503.md); [secure provider storage](PROVIDER_CREDENTIAL_STORAGE.md); [hosted zrok proof/restart](ZROK_HOSTED_OWNER.md); [managed Tailscale](TAILSCALE_OWNER_RECOVERY.md); platform-matched [OpenAI provider package](OPENAI_BUNDLED_PROVIDER.md); [fixed Gemini task scope](GEMINI_FIXED_TASK_COMPATIBILITY.md). The last source remains deliberately unavailable on unsupported paths rather than broadening command authority. Old profiles are not deleted, and separate workspace/CUA grants remain in force.
- Next: final independent review on the exact combined commit, then existing GitHub-hosted CI and Windows/Ubuntu fresh/upgrade probes when authorized. Include evidence for the exact reviewed SHA and report actual package sizes/hashes, installed footprints and failing/skipped cases separately. No new release gate, stable publication or change to main.
- Tests at this checkpoint: **NOT_RUN** for the integrated tree. No local product builds/tests, live Google/Tailscale/zrok/OpenAI accounts or personal-PC test. Synthetic and installed CI results must not be re-described as live coverage. Historical records below do not supersede this entry.

## PR #31 round-three review checkpoint (2026-12-25)

**IN_PROGRESS — exact round-two head already green; round-three review.**
Two manual reviews of `11b667d1e0c4415b49817ab92689d700b961d1fc` confirm
the earlier fixes and report no blocker: one low-severity should-fix and
five nits.
[Desktop review](https://github.com/Tanaboonnnnn/Com-gu/pull/31#pullrequestreview-6507756011);
[Core and gateway review](https://github.com/Tanaboonnnnn/Com-gu/pull/31#pullrequestreview-6507801465).
The owner authorized independently verified review remediation and existing CI.

- Verify temporary root unavailability versus genuine persisted owner-grant
  or physical identity retirement without reauthorizing a retired grant.
- Make Core pre-dispatch refusals consistent and cover command/terminal
  result withholding at the server boundary.
- Verify residual one-time zrok proof owner callbacks under mutex and
  preserve proof/owner generation and fail-closed semantics.
- Keep Desktop settings mutation busy until fresh Core status is available.
- Record the exact green round-two commit and hosted run evidence below.

All six fixes are implemented in the combined development candidate:
temporary unavailability of an unchanged root refuses owner operations until
its original physical identity can be re-established, while observed grant,
profile, or root replacement remains sticky retirement; the Core refusal
constant is shared and unchanged pre-dispatch refusal is preserved; actual
delayed command/terminal error and MCP modern/SSE withholding tests cover
the result boundary. zrok begin/complete now take exact attempt/generation
receipts and validate owner predicates outside the admission lock; cancellation
retires only its own attempt. Desktop settings saves share the forced fresh
Core-status reconciliation path, keeping power busy until verified.
Independent source review of Desktop and zrok changes GO, and independent
DOM rerun 36/36 passed. Native command success on this local cloud is not
qualified because OS confinement is unavailable; the actual success fixture
remains in the existing hosted full native matrix, never bypassing confinement.
Combined local validation: selected native suites 199/199, UI DOM 36/36,
platform source 22/22, release static 17/17 and GUI helper 3/3 passed; native
workspace format/check (all targets) and 414 source pins across 23 sites
passed. Independent Core, Desktop and zrok source review GO for development
CI. Exact candidate hosted CI is pending. Existing release scope, previously
disclosed platform limitations, and main remain unchanged.

---

## PR #31 round-two review checkpoint (2026-12-25)

**IN_PROGRESS — eight new review findings.** Owner authorized all three
should-fix items and five nits on the exact previously green development head
`daee52a6cef09fb55661a1edcb952212978870e0`. The two round-two review sets
confirm the original sixteen findings were fixed; two Capy auto-review items
are repeated in the round-two Desktop review and counted once.

- Core: fail closed immediately when material persisted owner permission or
  approved-root settings retire an old Core authority, including queued
  mutations after acquisition of the mutation claim. Do not rely on a restart
  race or silently restore a retired grant.
- Desktop: permit revocation of still-live screen/clipboard read grants under
  read-only without enabling or restoring mutation rights. Keep power action
  busy until coherent Core status has refreshed.
- Gateway/tunnel: move disk-backed authority checks off async runtime workers,
  eliminate genuinely redundant checks while preserving dispatch/result
  revocation, keep owner callbacks outside admission-lock critical sections,
  and cover modern JSON response withholding as well as legacy SSE.
- Documentation: qualify the exact corrected fixture head and hosted evidence.

[Round-two Core/gateway review](https://github.com/Tanaboonnnnn/Com-gu/pull/31#pullrequestreview-6507335991)
and [Desktop review](https://github.com/Tanaboonnnnn/Com-gu/pull/31#pullrequestreview-6507340951).
All eight remedies are implemented. Additional independent review identified
a concurrency race between in-flight OAuth exchange/refresh and owner revoke;
this was addressed with one PairingStore mutation transaction lock and exact
admission epoch. Revoke announces retirement before waiting on an old writer,
withholds obsolete token responses, and clears the durable record under the
same lock; unsuccessful durable clear fails closed within the running instance
until explicit revoke retry succeeds. Re-arm advances the pairing generation,
so an old delayed registration cannot attach to a new window. Actual loopback
tests exercise paused exchange/refresh vs owner revoke, refusal of old tokens,
and fresh intentional re-pair. Independent source review GO for development
CI after the additional correction. Disk and OS I/O cannot be arbitrarily
cancelled; a genuinely stuck callback may delay join, but live authority is
retired before shutdown, with no detached mutation worker.

Combined local validation: native workspace fmt/check passed, selected Rust
suites (251 executed tests across tunnel, gateway, MCP, native Core backend and
Core runtime) all passed; UI DOM 32/32, platform source checks 22/22, release
static 17/17 and GUI helper 3/3 passed. The exact round-two head
`11b667d1e0c4415b49817ab92689d700b961d1fc` passed all five applicable hosted
checks ([CI](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51783922566),
[Security](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51783922666)).
Windows and Ubuntu native jobs include owner-revocation coverage and a
native Desktop window check. This is qualification of the round-two head,
not the subsequent round-three candidate or an installed release. Main and
release remain unchanged; previously disclosed untested live accounts/
installation and platform gaps are unchanged.

---

## PR #31 review remediation checkpoint (2026-12-25)

**IN_PROGRESS — final combined development candidate, not release approval.**
The prior exact `5a61b5ed383bc11aedba6ad924086f16bc59e29b` passed all five
applicable hosted checks ([CI](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51769291608),
[Security](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51769291622)).
The owner's reviewer returned three review sets with six should-fix findings
and ten nits. The owner explicitly authorized all sixteen fixes and the
existing CI. The development branch and main policy are unchanged.

| Review finding | Remediation in combined candidate |
| --- | --- |
| Gemini read/find data after revocation | Raw and OAuth gateway result delivery recheck current grant/session; redact file content and preserve only safe mutation outcome, no replay. |
| Hosted zrok mutex contention | Immutable forwarding-generation receipt, live predicates outside admission locks; real owner/publication retirement remains sticky. |
| Expensive mutable connections.state polling | Cheap shared snapshot getter; one bounded observer while hosted route active; authorization remains live. |
| Windows settings failed rename stage cleanup | Distinguish definite synchronous refusal from unknown receipt; verified held-stage cleanup only. |
| Unused delete-sharing argument | Removed; existing sharing protection retained. |
| Hosted DNS first-address failure | Validate every resolved answer; bounded unique ordered public candidate fallback under existing absolute deadline, no re-resolution or after-HTTP retry. |
| Legacy proof can never complete hosted pending | Direct regression ensures refusal leaves pending owner proof intact. |
| Nonqualified Gemini Edit promotion | One native owner preflight gate; no legacy promotion through unqualified API. |
| Invalid OpenAI Desktop ID | Single validation; explicit Desktop refusal, valid Core lane remains independent. |
| Close coordination vs stop/start | Bounded 15s coordination and truthful owner shutdown. |
| Synchronous picker/setup UI stall | Native picker on main thread; blocking post-picker and setup work off UI thread, original owner/profile recheck. |
| Transient settings poll errors | Retain labelled stale display; disable mutation, discard late epoch, coalesce refresh. |
| SID string bound comment | Explicit maximum length calculation. |
| Duplicate completed-step description | Single description. |
| Repeated root edit-eligibility opens | Bounded candidate hint cache keyed to owner/root; actual edit commit requalifies held root. |
| Stop attempt before send | Distinguish known-unsent from possibly sent; no automatic replay of ambiguous stop. |

Original external review links:
[Core and gateway](https://github.com/Tanaboonnnnn/Com-gu/pull/31#pullrequestreview-6506827677),
[tunnel/MCP/owner FS](https://github.com/Tanaboonnnnn/Com-gu/pull/31#pullrequestreview-6506827430),
[Desktop](https://github.com/Tanaboonnnnn/Com-gu/pull/31#pullrequestreview-6506832943).
Combined independent source review: GO for development CI. The exact combined
local workspace format/check and targeted tunnel, Gemini gateway, MCP server,
Core lib, CUA bridge, gateway flow, settings and ChatGPT Desktop route suites
passed. DOM 27/27, platform source checks 22/22, release static 17/17 and GUI
helper 3/3 passed. Windows owner-settings MSVC cross-check passed on the
isolated change; actual native Windows failure-cleanup tests await hosted CI.
Local Unix control socket restrictions reproduced on the old base for three
settings-loopback tests; hosted CI must qualify them. Local Clippy unavailable.
Hosted CI on exact `29311e3d079035cd4c9963b765fd32441234002d`: 4/5
applicable jobs passed; Native Windows failed in the new TCP fallback fixture
because the accepted Winsock stream inherited nonblocking mode (OS 10035).
The Windows Desktop build/window step passed. A subsequent fixture-only fix
explicitly restores blocking mode to the accepted stream, bounds each read/write
by the existing fixture deadline, and leaves the nonblocking listener, fallback,
DNS/TLS security, and assertions intact. Linux tunnel suite 38/38 and an
additional five independent targeted fixture runs passed. The corrected exact
head `daee52a6cef09fb55661a1edcb952212978870e0` passed all five applicable
hosted checks ([CI](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51778899056),
[Security](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51778899069)).
Windows native logs confirm the previously failing fallback fixture, Windows
private settings receipt/cleanup fixtures, held-editor fixtures, Desktop 37/37,
and captured native Desktop window. This checkpoint qualifies that exact head
for review, not subsequent commits or an installed release. Live accounts,
ordinary-user installed package tests, and remaining parity limitations
listed below are unchanged.

---

## PR #31 current qualification checkpoint (2026-12-25, 17:17 ICT)

**IN_PROGRESS — new owner-approved scope, pending consolidated review.**
The exact development head `62ff47c3f7b84cef19de838f57476171f07850af` passed
all five applicable hosted checks: [Native Windows, Native Ubuntu, Verify Windows,
Verify Linux](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51765987083)
and [repository invariants](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51765987103).
This is the pre-Full-Desktop checkpoint, not evidence for the new change.

The product owner explicitly selected Gemini Full Desktop with optional window
selection, equivalent to GPT's foreground/global desktop interaction. This
supersedes the proposed v4-style five-minute exact-window restriction for this
new feature. It does not authorize silent expansion of existing pairings,
background input, extra workspace permissions, or removal of local owner control.
Three lanes implement persisted default-off owner authorization and fresh grant
binding, authenticated in-process GUI dispatch, and native owner confirmation UI.
The combined development candidate passed native workspace fmt/check, targeted
Core settings (1), hosted local synthetic lifecycle (3), full desktop shared CUA
dispatch including result withholding (1), no-backend/exact ceiling (1), and
gateway OAuth (8) checks. Owner UI DOM (24) and platform source checks (22)
passed; independent review found and resolved two issues: actual live capability
projection and already-admitted hosted publication withdrawal. Independent
review is GO for development CI, not release. Hosted Windows/Ubuntu CI remains
pending for this candidate. No personal computer, live provider account,
or paid service is used. Existing project scope gaps and release-package tests
listed below remain outstanding; main and stable release are unchanged.

---

## PR #31 current qualification checkpoint (2026-12-25, 16:51 ICT)

**IN_PROGRESS — pending consolidated review.** The development branch head
`c4cd331e4a8e5a1123c01002caf40c4bb5782f5a` passed both hosted Native PR jobs
([CI](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51765253190)) and
Security/Verify Linux. Verify Windows was still running at this checkpoint.
The earlier exact `a2daaf9` revision passed all five applicable checks.

- Windows hosted native tests explicitly passed the production-composition
  scoped edit grant/receipt/revocation and v2/read-only ceiling fixtures; Desktop
  unit tests 31/31, build and real window capture also passed. This establishes
  the Windows native contract with synthetic approved workspace and OAuth, not
  actual installed ordinary-user setup or a live Google account.
- Following candidate adds the owner-driven hosted zrok workflow on **Linux**:
  a user-owned preconfigured Reserved Name and exact one approved Gemini root,
  explicit native owner confirmation, proof before durable active intent,
  independent local Stop and explicit reproof after restart. No automatic public
  route creation or provider credential submission. Windows hosted route remains
  unavailable because its entire private OAuth-state store has not been qualified.
  The local synthetic lifecycle/UI are tested; hosted account/TLS and native
  installed dialogs are **NOT_RUN**. See [ZROK_HOSTED_OWNER.md](ZROK_HOSTED_OWNER.md).
- The current drivers do not prove lifetime-bound, foreground-targeted Gemini
  input; GUI calls remain refused. Linux edits, scoped Gemini project execution,
  separate Dotmai transport, Windows stock Tailscale pipe and hosted/live provider
  parity are not complete. See [GEMINI_CUA_SCOPE.md](GEMINI_CUA_SCOPE.md). Do not
  interpret passing CI as full parity or a release approval.

Next: run hosted CI on the combined owner workflow; verify actual results and
specific remaining limits before handing the existing draft PR to the owner for
one consolidated review. Do not publish a stable release or merge main.

---

## PR #31 current qualification checkpoint (2026-12-25, 16:45 ICT)

**IN_PROGRESS — not a release-ready claim.** The last completely green hosted
revision was `a2daaf907e7361213b94aec686624b9065e822e3`: [native CI](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51762991094)
and [repository invariants](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51762991022).
All five applicable checks passed: Windows and Ubuntu native/Verify, and Security.
Ubuntu actual GUI first-run, authenticated Core, Stop/Start, and close passed.
Windows native tests included scoped synthetic Gemini editing, reconnect, private
settings create/replace and inherited-private-file fixtures; Windows Desktop
31/31, compile and real window capture passed. The elevated runner window did
not qualify ordinary-user installed Core setup.

Following candidate changes require new hosted CI: Windows-only production
`files_patch_v1` composition using the actual held native root and identical
current grant for editor/OAuth/raw admission; an owner-only qualification
helper and `ShareQualified` promotion gate; UI reports exact live
`files_patch_v1` rather than generic ChatGPT `apply_patch`. Linux remains
read/find only. Additional staged zrok HTTPS proof does not itself enable a
hosted route. Gemini GUI stays unavailable because the existing drivers cannot
prove window-incarnation and target-bound foreground input; the new authenticated
principal/refusal boundary prevents accidental raw Desktop dispatch. See
[GEMINI_CUA_SCOPE.md](GEMINI_CUA_SCOPE.md) and [ZROK_HOSTED_PROOF.md](ZROK_HOSTED_PROOF.md).

Real provider accounts, ordinary-user Windows install/start, and exact final
release installation remain **NOT_RUN**. Gemini project commands, Linux edits,
Gemini GUI, real hosted zrok owner workflow, Windows Tailscale stock transport and
separate Dotmai transport are not full parity; no approval is implied by the
green previous checkpoint. Keep the same draft PR and require a consolidated
review before release; no merge to main.

---

## PR #31 current qualification checkpoint (2026-12-25, 16:26 ICT)

**IN_PROGRESS — not a release or final-review handoff.** Development branch
`fix/5.0.1-parity`, reference v4.1.7. Latest hosted candidate checked is
`e235bf2a191c5c98b7fe1ab2ae26f56e24fcfc20` ([CI](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51761365802)). Main has not been merged.

- **PASS on e235bf2:** Ubuntu native workspace, real Xvfb desktop launch,
  authenticated fresh Core readiness, three nonblank captures, real GUI Stop/Start,
  and close releasing Core ownership. Verify Linux, Verify Windows and repository
  invariants also passed. Windows Desktop unit 31/31, build and real window
  capture passed; the elevated CI window was offline without an admitted ordinary
  user profile. That screenshot does not qualify Windows first-run or installer
  ownership.
- **FAIL on e235bf2:** native Windows reconnect fixture (health-file observation
  after a blocking socket check during the backoff) and inherited-private-settings
  fixture (actual DACL refused). Fresh protected settings create/replace passed.
  Both have narrow fixture fixes in the following candidate, reviewed and still
  **NOT_RUN** on Windows. No permission checks or production retry criteria were
  removed to pass them.
- Candidate changes: owner-private first-use OpenAI setup saves disabled, optional
  independently supervised Desktop tunnel with a user-supplied distinct ID,
  authenticated separate local Desktop endpoint with a live owner grant check,
  Unix Tailscale observer setup (no Serve/Funnel modification), truthful loopback-only
  zrok status, and dormant Windows-only Gemini edit endpoint qualification tests.
  These are not evidence of real account/provider access. Production Gemini still
  exposes scoped text read/find only; edit, project commands and GUI permission
  consent are incomplete, and the Linux editor remains withheld.
- **NOT_RUN:** actual ordinary-user Windows installed fresh setup, exact release
  MSI/DEB installation, hosted live account/provider interoperability and v4
  credential-vault migration. Current v5 OpenAI settings are owner-private but
  plaintext; no encrypted migration claim. The actual public zrok proof, Windows
  stock Tailscale pipe, Dotmai transport and remaining Gemini parity gaps are not
  claimed complete.

Next: run hosted CI on the exact combined revision. Resolve any real FAIL;
confirm the Windows-only editor fixture before considering exposure, and keep
unverified capabilities disabled. Review exact source and real artifacts before
handing off PR #31 for the requested consolidated review. Follow the existing
release policy; do not publish or merge main from this checkpoint.

---

## PR #31 parity-qualification checkpoint (2026-12-25)

**IN_PROGRESS — not release-ready.** The existing draft PR #31 is based on
main `964605d0` with pre-takeover head `553066a7b70fe6e241d6bbbddf37796cb0be64fb`.
The published release remains `comgu5-5.0.0`. The reference implementation for
parity is v4.1.7 (`11bcbf23`). The candidate targets hosted Windows x64 and
Ubuntu 24.04 amd64; never use real personal profiles or live provider credentials
for qualification.

### Verified baseline and candidate work

- Baseline [CI 51750645376](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51750645376): Ubuntu `control_cli` 16/17 (stale command-capability expectation); Windows Desktop unit tests 25/25 and build, but process exited before capture. Neither result qualifies installation. The candidate checks actual Gemini grant projection and adds bounded startup diagnostics and nonblank screenshot verification.
- Gemini text `read`/`find` scopes one approved workspace, admits relative paths/globs, returns raw SHA-256, supports strict BOM-marked UTF-16 and enforces 48 KiB aggregate text and 512 KiB file limits. Larger v4 ranged reads, image, edit/project approval and Computer Use are not yet parity. Unscoped prior gateway pairings require re-pair; preserve unchanged grant restart and revoke on changed/replaced grant. Raw route grant checks remain a release blocker until independently reproduced on the final candidate.
- Shared Desktop renderer retains pending edits/focus on refresh and failed rename, counts Gemini-only grants, uses truthful connection/read-only status, and displays job IDs/truncated history. Native installed GUI proof is separate from mock renderer tests.
- Native CLI `doctor`/`roots list` use the existing authenticated Core summary, not arbitrary settings/log reads; unsupported health facts remain NOT_RUN. Standalone packaging validates x64 format and executes archive readback in a fresh directory; actual Windows MSI and Linux DEB install/upgrade must still be checked on the final revision.
- OpenAI Tunnel readiness is not inferred from a local health socket alone; recent successful remote-poll evidence is required. Actual live providers remain NOT_RUN.

### Next concrete steps

1. Finish raw-route revocation, remaining provider/GUI/CLI/CUA work; independently verify exact combined diff (no secret logging or relaxed containment).
2. Refresh all source pins, validate staged Windows source closure, run fmt/Clippy/unit+integration/packaging/renderer suites. Cloud AF_UNIX/Landlock restrictions are not proof of a GitHub runner outcome. Preserve FAIL and NOT_RUN separately.
3. Push reviewed changes to the existing development PR; use its hosted native Windows/Ubuntu checks and review actual startup diagnostics. Required parity is not satisfied by a green compile or mock alone. Keep the PR draft until the approved acceptance criteria are met.
4. Only after verified parity, use the prescribed native probe and draft release workflow on the exact reviewed commit, verify each asset, then follow the approved publication policy. No release is implied by this checkpoint.

---

## Current handoff, 2026-12-25 01:25 ICT (UTC+7)

**PUBLISHED: ComGu 5.0.0; ComGu 5.0.1 in progress.** [ComGu 5.0.0](https://github.com/Tanaboonnnnn/Com-gu/releases/tag/comgu5-5.0.0) is the published v5 release (Latest) at [e8fd9b15](https://github.com/Tanaboonnnnn/Com-gu/commit/e8fd9b15b2e40dc7b7cf73c2e7260704fb08b521): Windows x64 per-user MSI (`ComGu5.msi`, 4,845,568 bytes) and Ubuntu 24.04 amd64 `.deb` (`comgu5_5.0.0_amd64.deb`, 3,833,438 bytes), with `SHA256SUMS.txt`, the `.deb` build receipt, both SBOMs and `NOT_RUN-macos-arm64.txt`. macOS is Core-only in V1 (no installer). Artifacts are unsigned; there is no v4→v5 install-over, no v4→v5 migration and no auto-update in 5.0.0. [v4.1.7](https://github.com/Tanaboonnnnn/Com-gu/releases/tag/v4.1.7) remains available as the previous stable release.

### ComGu 5.0.1 (in progress)

5.0.1 adds the v4-style desktop UI (five tabs: Home, Connections, Activity, Tools, Status; the app opens on Connections, which leads through setup; dark theme by default with a light toggle; English/Thai; responsive; Updates card in Status), merges Core and Desktop into one app (`ComGu5Desktop.exe` / `comgu5-desktop` host Core in-process; the Windows hosted Core runs headless so only the Tauri window is shown), ships the CUA driver sidecar (`comgu-cua-driver.exe` / `/usr/bin/comgu-cua-driver`) beside the app, enables OS confinement by default for `exec_command` (unsupported or failed enforcement refuses execution; no unconfined retry), wires the CUA desktop backend (`observe`/`computer` live when the sidecar is present, `TOOL_UNAVAILABLE` when absent), allows channel configuration and secrets in `settings.json` (owner-only on Unix when channel configuration is stored; redacted from Debug and never in `core.log`/`settings.summary`), adds v5→v5 auto-update from GitHub Releases (`comgu5-x.y.z` only, SHA-256 verified, `msiexec /qn` / `pkexec dpkg -i`, never v4), and adds Linux first setup (default `$XDG_DATA_HOME/comgu5` or `$HOME/.local/share/comgu5` when `COMGU_V5_DATA_HOME` is unset, fresh `native-state-v5` + `settings.json` bootstrap). The Windows MSI installs `ComGu5Desktop.exe` and `comgu-cua-driver.exe` (two payloads, `role_count=2`, `<MajorUpgrade>`); the Linux `.deb` installs `/usr/bin/comgu5-desktop` and `/usr/bin/comgu-cua-driver`. The release tag will be `comgu5-5.0.1`.

Work on `main` (`a9488d45`):
- `v5/desktop-ui` — desktop UI assets and source tests.
- `v5/single-app` — desktop hosts Core in-process; single-app MSI/deb; Linux first setup.
- `v5/single-app-window` — Windows hosted Core runs headless (one Tauri window).
- `v5/cua-wired` — wire the CUA desktop backend into the shipped Core.
- `v5/cua-packaging` — package the CUA driver sidecar with the app; two-payload MSI/deb.
- `v5/tunnels-wired` — channel configuration and secrets in `settings.json`.
- `v5/exec-confinement` — OS confinement default-on.
- `v5/updater` — v5→v5 auto-update and MSI major upgrade.
- `v5/version-5.0.1` — version 5.0.0 → 5.0.1 in code, config, packaging, tests and scripts.
- `v5/docs-5.0.1` — README, CHANGELOG, RELEASE_NOTES_V5, RELEASE_READINESS, WINDOWS_MSI_FINAL, SECURITY_MODEL and this handoff.

Branch heads at this handoff: `v5/desktop-ui` `6d509eeb`, `v5/single-app` `f5db4d8c`, `v5/single-app-window` `f173eadd`, `v5/cua-wired` `40bb3fc3`, `v5/cua-packaging` `217651e4`, `v5/tunnels-wired` `db248fd3`, `v5/exec-confinement` `32fc561f`, `v5/updater` `0411d2b1`, `v5/version-5.0.1` `32aa9a71`, `v5/cli-parity` `471cef8e`, `v5/linux-first-setup` `c0d3c400`, `v5/read-find-parity` `97928b68`.

### Verified checkpoints

- **PASS, hosted v5 native probe:** [51599286443](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51599286443) at `e8fd9b15b2e40dc7b7cf73c2e7260704fb08b521` — Windows x64, Linux x64 and macOS arm64 all green (format, locked workspace tests, Clippy, Linux Xvfb X11 CUA tests, fixture crates `--locked`).
- **PASS, v5 release build:** [51600369939](https://github.com/Tanaboonnnnn/Com-gu/actions/runs/51600369939) at `e8fd9b15` — Windows MSI, Ubuntu 24.04 amd64 `.deb` (receipt + SBOM), macOS NOT_RUN record and the draft bundle all succeeded; release `comgu5-5.0.0` was then published manually with the owner's approval.
- **NOT_RUN (5.0.1):** hosted probe at the 5.0.1 head, release build at tag `comgu5-5.0.1`, install/launch checks, macOS packaging (Core-only V1), live providers/tunnels with real accounts, live GUI sessions, code signing, real installed-app checks.

### Resume here

1. Merge the 5.0.1 branches into `main` (resolve version/packaging conflicts), run the hosted v5 native probe, then dispatch `.github/workflows/v5-release.yml` with tag `comgu5-5.0.1`; publishing stays a manual owner step.
2. Keep `docs/rewrite/RELEASE_NOTES_V5.md`, `README.md`, `RELEASE_READINESS.md`, `WINDOWS_MSI_FINAL.md` and `SECURITY_MODEL.md` in sync with the shipped 5.0.1 artifacts.
3. Never reuse `comgu5-5.0.0`; macOS desktop/packaging remains out of V1 scope unless the owner asks for it.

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
