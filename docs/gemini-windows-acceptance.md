# Windows Gemini acceptance: Setup to first file

This is a checklist, **not a test report**. Start every result at NOT RUN.
Test the menu fix and the guided connector as **one** candidate. Record each
architecture separately. An earlier component run does not qualify a later
installer. [User walkthrough](../extras/gemini-preview/README.md#first-read-one-folder)
· [QA workflow](../.github/workflows/gemini-native-qa.yml)

## How to read the evidence

| Lane | What it can establish | What it cannot establish |
| --- | --- | --- |
| F · fixture | Isolated folders, real loopback OAuth/MCP requests and tool calls, injected answers for native confirmation and route status. | Installed UI, a real public route, a person's consent or Gemini Web. |
| N · Windows runner | Native x64 and ARM64 installers, unpacked Core tests, installed pre-pair renderer with real IPC, upgrade and rollback on disposable Windows profiles. | Native confirmation, browser OAuth or Google delivery. The packaged workspace test starts its Gemini gateway from test code, not a click in the installer. |
| H · human Windows | A person operates the installed build, verifies the prompt, cancels and then explicitly approves only the agreed fixture. Check both architectures. | A working external client unless L is also recorded. |
| L · live | An authorized owner uses the linked custom app in Gemini Web. An unknown line reaches the correct chat and matches a successful local read. | Another user's account, other routes or platforms. |

The combined Windows workflow is a **pre-pair** check, not a substitute for
the existing native-dialog gate. Do not retry blind clicks, simulate an
Allow button, disable dialog checks or send global keystrokes. If no runner
can safely identify the native control, leave H pending for a human.
A green N result alone is **not** release approval.

## Preparation

- Use disposable Windows lab machines and separate OS profiles A and B.
  For live tests use separately authorized accounts and dedicated routes,
  not a copied profile. Never use a developer's real home folder, credentials,
  personal machine or an existing public service as a fixture.
- Create a small folder called `projects` in each profile. Give each a
  different harmless first line in `hello.txt`. Keep the line out of chat.
  Add a sibling folder `other` for GPT alone. Keep `extra` for a later test.
  Record pass/fail and labels A/B, not paths, DNS names, file contents or IDs.
- Record the source SHA, Windows version, architecture and SHA-256 of the
  **installer bytes**. Match each installer obtained via an approved artifact
  against the corresponding combined job summary, e.g.
  `Get-FileHash -Algorithm SHA256 -LiteralPath .\ComGu-Setup-x64.exe`.
  Use the ARM64 file for ARM64. A ZIP checksum or same-commit rebuild is
  insufficient. If bytes differ or cannot be obtained, leave H pending.
  By default, only two synthetic screenshots per target are retained.
  On `candidate/gemini-combined-windows-qa`, both `[gemini-combined-qa]` and
  `[gemini-installer-artifact]` in the head commit opt in to a separate
  **NOT-RELEASE** artifact per successful target for one day: only the tested
  installer and `manifest.json` (target, filename, installer SHA-256, source
  commit, run ID and attempt). Match these to the run before manual testing.
- Before upgrading, quit from the tray and securely snapshot the disposable
  profile in place on the same machine. Keep the prior verified installer.
  Treat the snapshot as private: never attach it to logs or reports.

## Acceptance matrix

| Step | Lane | Expected evidence |
| --- | --- | --- |
| 1. Fresh install | N, H | N: fresh profile on an updated installation. H: also try a clean Windows install. Open Setup before configuring GPT. Gemini is visible, Pair is disabled, the guided folder/HTTPS form opens, no client details or success claims appear. A first-time user does not edit JSON. |
| 2. Upgrade and profile | N, H | With a working GPT profile and no Gemini route, the card appears even with a completed ChatGPT wizard. Check active `ComGu` vs legacy `chat-on-steroids`. A valid file in an inactive profile is ignored. Existing GPT folders, permissions, identity and tunnel do not change. |
| 3. Existing setup | F, N, H | Recheck missing, invalid, disabled-folder and valid single-folder settings without reinstalling. Respect only the old selected folder, not all GPT folders. Cancel a malformed-file repair: no overwrite. Confirm a repair only in the disposable profile and verify a local backup. An unreadable file is not silently replaced. |
| 4. Permissions | F, H | Select one Gemini read/search folder. Both global tools off prevents pairing. Enabling only Search cannot prove a first read. Edit, shell, images and desktop controls are not granted by selecting read. |
| 5. Route errors | F, H | Missing/stopped Tailscale, wrong host, malformed origin, private or conflicting mapping and busy loopback port are distinguished from availability. No existing route changes. Edit a checked field: save requires a new check. Retry with a valid input. |
| 6. Save locally | F, H | Use a dedicated HTTPS origin with `:8443` or `:10000`, no path. Verify the active profile's settings after restart. The local port belongs only to the Gemini gateway. A free HTTPS port is not a mapping; a mapping is not remote proof. No client secret or code in route settings. |
| 7. Cancel and retry | F, H | From a stopped listener, Connect Gemini displays the expected endpoint, folders and rights. Cancel first. No client details or listener. Retry, check the scope and choose **Allow Gemini** locally. The authenticated listener binds first. Only an approved dedicated address may get an app-owned Funnel; exact persistent mappings stay read-only. Reject an existing manual foreground route. Verify before revealing credentials; no terminal or other service change. |
| 8. Browser fields | H, L | On an authorized route only, confirm the exact MCP URL ends in `/mcp`. Use Gemini Web → Connected Apps → Custom apps. Enter the Client ID and Client Secret via Advanced features → Show more. Enter the separate one-use code **only** on the matching ComGu approval page, then Continue to Gemini. |
| 9. Expiry and retry | F, H, L | Expired code cannot authorize at five minutes or after a restart. Request a fresh set, do not mix sets, approve once. Replay must fail in F. Hide details removes credential fields without revoking a completed pairing. No credentials in Activity or screenshots. |
| 10. First read | F, H, L | **Before adding another folder**, select the app with `@` and request the first line of `hello.txt` in `projects`. Check the text privately against the file, then Check again and compare Activity. A tool list, OAuth, a denied call or a server response alone is insufficient. Repeat independently in A and B. |
| 11. Restart and reuse | F, H, L | Quit normally. Verify the managed Funnel stopped; other routes are unchanged. Reopen and confirm the unchanged scope; verify the mapping and reuse a valid pair without a new secret. Change the sample line and read again. A new listener cannot count the previous session's read. |
| 12. Multiple folders | F, H, L | Opt in `extra` for Gemini only. Reconnect with fresh approval. List and select one alias per call via `workspace`; no default when multiple. Same relative filename returns the correct marker. A missing selector, `other`, a sibling or parent cannot be used for Gemini. No GPT file-tool access added to `extra`. |
| 13. Edits and withdrawal | F, H | Permit Edit on one fixture only. With Read + Edit and read-only mode off, patch a single disposable text file with its current digest. No edit in read-only folders. Remove the right; an already connected client cannot continue writing. Disable `extra`; cached calls there fail, `projects` remains usable. Re-enabling does not revive the old grant. |
| 14. Disconnect and isolation | F, H, L | Cancel Disconnect and confirm access is intact locally. Then confirm Disconnect, verify the managed child stopped and the old grant cannot be reused and unlink the matching Google app. Repeat after Quit for the same dormant scope. Only this profile and pairing are affected. Profile A still works after B revokes. |
| 15. GPT regression | F, N, H | Compare the same Core identity and permitted folders before and after. Check file read and patch on an approved fixture, harmless `exec_command` and interactive `write_stdin` through completion. Also check command-off. No extra session, agent, Gemini shell or desktop tool; no tunnel reroute. |
| 16. Rollback | N, H | Stop the connector, restore the prior verified binary and its **pre-upgrade snapshot**, then recheck Core identity, workspace and GPT shell. Never open a migrated profile with an older app or restore a revoked pairing. |

An entry with several lanes describes the **combined** evidence required;
record the exact substeps observed per lane, not a blanket pass. Preserve
failure evidence even if rollback succeeds.

### Installed baseline and proof of replacement

The separate opt-in upgrade QA branch (candidate/gemini-upgrade-windows-qa)
uses the [4.1.0 Windows installers](https://github.com/Tanaboonnnnn/Com-gu/releases/tag/v4.1.0),
pinned by SHA-256 in [the upgrade fixture](../scripts/gemini-upgrade-fixture.mjs).
It requires a higher candidate version and exact same-job installer digest.
Its disposable profile includes a resumable synthetic Windows Gemini pairing,
provider grants and Core credentials. It tests only in-place update and
snapshot rollback, not a user action, public route or live OAuth. No installer
upload or public route is part of this isolated lane.

The older combined job pins [the published 4.0.0 release](https://github.com/Tanaboonnnnn/Com-gu/releases/tag/v4.0.0)
and its [asset digests](https://github.com/Tanaboonnnnn/Com-gu/releases/expanded_assets/v4.0.0).
The original native-dialog job retains its 3.3.12 baseline.

| Source / installer | Pin |
| --- | --- |
| Git commit | `fa664f789334d4cf447a2162d49a71ea99e15dc3` |
| `src/main/updater.ts` SHA-256 | `76fca17dcfbfd9adc10317533e8dd3f18c9d1025cfdbdbd97d5116530544f56f` |
| x64 installer SHA-256 | `1f090e81b9c95d592ce1f26a5a79f4673dd6cf9b8ec3acf8a8b3f69ebaa82f01` |
| ARM64 installer SHA-256 | `9c701f6cad5cce737ddccc70c149256ac2fa18e57b7e4fb314903aced7fc030d` |

The pinned updater sees an in-memory feed. An equal version must be reported
as current; in that case only the **direct NSIS replacement and rollback**
are exercised. This is not proof that Update will offer the candidate. A
higher version must pass the updater's metadata, staging and checksum checks
before silent handoff. Neither case is an interactive Update click. Installed
`app.asar` must change to the exact candidate archive, then match the
original again on rollback. Repeat on the final installer if the version,
binary or stable baseline changes.

## Cleanup, receipts and release decision

Do not publish a route as part of F or N. Use injected fixtures for
foreground ownership and route evidence. For H or L, only the authorized
owner may approve a new public mapping for the exact lab listener. Compare
pre/post route ownership privately, including unrelated :443 named paths.
Test a foreground child exit and verify no automatic reopening or revocation.
A mismatched destination, partial startup or lost mapping must not expose
pairing details. Never reset Tailscale, remove someone else's handler or
publish Core or Desktop. Remove only disposable lab data after verification.

For a local run from a full checkout with pinned dependencies available:

```sh
node node_modules/vitest/vitest.mjs run test/gemini-flow.test.ts test/gemini-folder-policy.test.ts test/gemini-setup-lifecycle.test.ts test/gemini-route.test.ts test/gemini-funnel.test.ts test/gemini-managed-funnel.test.ts
node --test extras/gemini-preview/*.test.mjs scripts/smoke-windows-update.test.mjs
```

For each run record:

```text
UTC | commit | arch / OS | installer SHA-256 | lane | step | profile A/B
status: NOT RUN / PASS / FAIL / BLOCKED
actual outcome | CI job or sanitized evidence | blocker | next action / owner
```

Only use screenshots of the disposable Setup card: one before pairing,
one after a verified read **with all private details hidden and identifiers
redacted**. The CI “ready” screenshot is still **before** pairing. Do not
record credentials, authorization URLs, consent pages, account data, logs
with private paths or token-bearing redirects. If a safe capture is not
possible, record the missing screenshot rather than exposing it. Report
F, N, H and L independently, then obtain independent review, final verification
and explicit release authorization for the single combined version.
